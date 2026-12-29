//! A small https server on this machine, with a certificate of its own.
//!
//! It is also a proxy that answers for every host itself, so that a program that asks for the
//! real address of the model list gets the answer from here.

use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rcgen::{CertifiedKey, generate_simple_self_signed};
use rustls::crypto::aws_lc_rs;
use rustls::pki_types::PrivateKeyDer;
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// What the server sends for one path.
#[derive(Clone)]
pub(crate) struct Answer {
    pub body: Arc<[u8]>,
    /// Whether a request for the rest of the file gets only the rest.
    pub ranges: bool,
    /// Where the server stops before the end, and how.
    pub stop: Option<(usize, Stop)>,
    /// Another address to go to instead.
    pub redirect: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) enum Stop {
    /// Close the connection.
    Cut,
    /// Keep the connection open and send nothing more. See [`Server::wait_for_hold`].
    Hold,
}

impl Answer {
    /// A good answer.
    pub(crate) fn file(body: impl Into<Vec<u8>>) -> Self {
        Self {
            body: body.into().into(),
            ranges: true,
            stop: None,
            redirect: None,
        }
    }
}

pub(crate) struct Server {
    pub address: SocketAddr,
    /// The certificate to trust, as text for `SSL_CERT_FILE`.
    pub certificate: String,
    state: Arc<State>,
    held: Receiver<()>,
}

#[derive(Default)]
struct State {
    answers: Mutex<HashMap<String, Answer>>,
    requests: Mutex<Vec<String>>,
    delay: Mutex<Option<Duration>>,
    refuse_ranges: Mutex<HashSet<String>>,
}

impl Server {
    /// Start on a free port. The threads end with the test program.
    pub(crate) fn start() -> Self {
        let names = ["127.0.0.1", "raw.githubusercontent.com"].map(str::to_owned);
        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed(names).expect("certificate");
        let key = PrivateKeyDer::Pkcs8(signing_key.serialize_der().into());
        let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .and_then(|config| {
                config
                    .with_no_client_auth()
                    .with_single_cert(vec![cert.der().clone()], key)
            })
            .expect("server settings");
        let config = Arc::new(config);
        let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address = listener.local_addr().expect("address");
        let state = Arc::new(State::default());
        let (hold, held) = channel();
        let shared = Arc::clone(&state);
        thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let (config, state) = (Arc::clone(&config), Arc::clone(&shared));
                let hold = hold.clone();
                // A client that goes away in the middle is what some tests are about.
                thread::spawn(move || if let Err(_e) = serve(client, config, &state, &hold) {});
            }
        });
        Self {
            address,
            certificate: cert.pem(),
            state,
            held,
        }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("https://{}{path}", self.address)
    }

    /// Set the answer for `path`. Without one it is a 404.
    pub(crate) fn answer(&self, path: &str, answer: Answer) {
        let mut answers = self.state.answers.lock().expect("answers");
        answers.insert(path.to_owned(), answer);
    }

    /// The requests since the last call: first line and headers, as they came.
    pub(crate) fn take_requests(&self) -> Vec<String> {
        std::mem::take(&mut *self.state.requests.lock().expect("requests"))
    }

    /// Wait until a client has everything up to a [`Stop::Hold`].
    pub(crate) fn wait_for_hold(&self) {
        self.held.recv().expect("server thread");
    }

    /// Hold every answer for `delay` before it is sent.
    pub(crate) fn delay(&self, delay: Duration) {
        *self.state.delay.lock().expect("delay") = Some(delay);
    }

    /// Answer the next ranged request for `path` with 416.
    pub(crate) fn refuse_range_once(&self, path: &str) {
        self.state
            .refuse_ranges
            .lock()
            .expect("refuse_ranges")
            .insert(path.to_owned());
    }
}

fn serve(
    mut client: TcpStream,
    config: Arc<ServerConfig>,
    state: &State,
    hold: &Sender<()>,
) -> io::Result<()> {
    let mut first = [0];
    client.peek(&mut first)?;
    if first == *b"C" {
        // CONNECT, the question to a proxy. Read it byte by byte: what follows is encrypted.
        let mut question = Vec::new();
        while !question.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            client.read_exact(&mut byte)?;
            question.extend(byte);
        }
        client.write_all(b"HTTP/1.1 200 OK\r\n\r\n")?;
    }
    let session = ServerConnection::new(config).map_err(io::Error::other)?;
    let mut client = BufReader::new(StreamOwned::new(session, client));
    loop {
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            if client.read_line(&mut request)? == 0 {
                return Ok(());
            }
        }
        let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
        let answer = state.answers.lock().expect("answers").get(&path).cloned();
        let start = range_start(&request);
        state.requests.lock().expect("requests").push(request);
        let stream = client.get_mut();
        let Some(answer) = answer else {
            stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        };
        let delay = *state.delay.lock().expect("delay");
        if let Some(delay) = delay {
            thread::sleep(delay);
        }
        if start.is_some()
            && state
                .refuse_ranges
                .lock()
                .expect("refuse_ranges")
                .remove(&path)
        {
            stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        }
        if let Some(target) = answer.redirect {
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\n\r\n"
            )?;
            continue;
        }
        let length = answer.body.len();
        if let Some(start) = start
            && answer.ranges
            && start >= length
        {
            stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n")?;
            continue;
        }
        let start = start.filter(|&start| answer.ranges && start < length);
        match start {
            Some(start) => write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {start}-{}/{length}\r\n",
                length - 1
            )?,
            None => stream.write_all(b"HTTP/1.1 200 OK\r\n")?,
        }
        let start = start.unwrap_or(0);
        write!(stream, "Content-Length: {}\r\n\r\n", length - start)?;
        let Some((end, stop)) = answer.stop else {
            stream.write_all(&answer.body[start..])?;
            continue;
        };
        stream.write_all(&answer.body[start..end.max(start)])?;
        stream.flush()?;
        if matches!(stop, Stop::Hold) {
            hold.send(()).map_err(io::Error::other)?;
            // Nothing more comes from the client: this returns once it is gone.
            io::copy(stream, &mut io::sink())?;
        }
        return Ok(());
    }
}

/// The first byte a request asks for with `Range: bytes=<start>-`.
fn range_start(request: &str) -> Option<usize> {
    request.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        let start = value.strip_prefix("bytes=")?.strip_suffix('-')?;
        name.eq_ignore_ascii_case("range")
            .then(|| start.parse().ok())?
    })
}
