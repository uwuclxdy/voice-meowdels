use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use rustls::crypto::aws_lc_rs;
use ureq::Agent;
use ureq::tls::{Certificate, RootCerts, TlsConfig};

use crate::{Cancel, Error};

/// How long a server may stay silent before the download counts as lost.
const PATIENCE: Duration = Duration::from_secs(30);
/// How often a waiting download looks at its [`Cancel`].
const GLANCE: Duration = Duration::from_millis(100);
const CHUNK: usize = 1 << 16;

/// The only place that opens connections. They are https alone, redirects included.
pub(crate) struct Client(Agent);

impl Client {
    /// Trusts the certificates of the system, or those in `SSL_CERT_FILE` if it is set.
    ///
    /// On a system without a readable certificate each download is unreachable.
    pub(crate) fn new() -> Self {
        let trusted = rustls_native_certs::load_native_certs().certs;
        let roots = trusted
            .iter()
            .map(|der| Certificate::from_der(der).to_owned());
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::from(roots))
            .unversioned_rustls_crypto_provider(Arc::new(aws_lc_rs::default_provider()))
            .build();
        let config = Agent::config_builder()
            .https_only(true)
            .tls_config(tls)
            .user_agent(env!("CARGO_PKG_NAME"))
            .timeout_resolve(Some(PATIENCE))
            .timeout_connect(Some(PATIENCE))
            .timeout_per_read(Some(PATIENCE))
            .build();
        Self(config.new_agent())
    }

    /// Ask for the file at `url`, from byte `from` on when it is not zero.
    ///
    /// Looking up a name and connecting cannot be interrupted, so the request runs on a thread
    /// of its own, and [`Download::start`] and [`Download::next`] can stop waiting at any time.
    /// A cancelled request starts no connection.
    pub(crate) fn get(&self, url: &str, from: u64, cancel: &Cancel) -> Result<Download, Failure> {
        let (sender, pieces) = sync_channel(4);
        let (agent, url, cancel) = (self.0.clone(), url.to_owned(), cancel.clone());
        thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                // On an error the sender goes away without an end: that is the message.
                if let Err(_e) = send(&agent, &url, from, &cancel, &sender) {}
            })
            .map_err(|_| Failure::Unreachable)?;
        Ok(Download(pieces))
    }
}

/// Closes the connections at once, also under a download that is still running.
impl Drop for Client {
    fn drop(&mut self) {
        self.0.clone().shutdown();
    }
}

enum Piece {
    Start(Start),
    Data(Vec<u8>),
    End,
}

/// Where the body of an answer begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    /// A 206 after a range request: at the byte asked for.
    At,
    /// A 200: at the beginning of the file.
    Whole,
    /// A 416: the range begins past what the server has.
    PastEnd,
}

fn send(
    agent: &Agent,
    url: &str,
    from: u64,
    cancel: &Cancel,
    pieces: &SyncSender<Piece>,
) -> Result<(), ureq::Error> {
    let request = agent.get(url);
    let request = if from > 0 {
        request.header("Range", format!("bytes={from}-"))
    } else {
        request
    };
    if cancel.check().is_err() {
        return Ok(());
    }
    let response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(416)) if from > 0 => {
            drop(pieces.send(Piece::Start(Start::PastEnd)));
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    let start = if from > 0 && response.status() == 206 {
        Start::At
    } else {
        Start::Whole
    };
    if pieces.send(Piece::Start(start)).is_err() {
        return Ok(());
    }
    let mut body = response.into_body().into_reader();
    loop {
        let mut chunk = vec![0; CHUNK];
        let length = body.read(&mut chunk)?;
        if length == 0 {
            drop(pieces.send(Piece::End));
            return Ok(());
        }
        chunk.truncate(length);
        if pieces.send(Piece::Data(chunk)).is_err() {
            return Ok(());
        }
    }
}

/// The answer to one request, piece by piece.
pub(crate) struct Download(Receiver<Piece>);

impl Download {
    /// Where the body begins, once the server has answered.
    pub(crate) fn start(&self, cancel: &Cancel) -> Result<Start, Failure> {
        match self.wait(cancel)? {
            Piece::Start(start) => Ok(start),
            _ => Err(Failure::Unreachable),
        }
    }

    /// The next piece, or `None` once the server has sent everything.
    pub(crate) fn next(&self, cancel: &Cancel) -> Result<Option<Vec<u8>>, Failure> {
        match self.wait(cancel)? {
            Piece::Data(chunk) => Ok(Some(chunk)),
            Piece::End => Ok(None),
            Piece::Start(_) => Err(Failure::Unreachable),
        }
    }

    fn wait(&self, cancel: &Cancel) -> Result<Piece, Failure> {
        loop {
            cancel.check().map_err(|_| Failure::Stopped)?;
            match self.0.recv_timeout(GLANCE) {
                Ok(piece) => return Ok(piece),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::Unreachable),
            }
        }
    }
}

/// Why the rest of a body does not come.
pub(crate) enum Failure {
    Stopped,
    Unreachable,
}

impl Failure {
    /// The public error, where `unreachable` names what could not be reached.
    pub(crate) fn into_error(self, unreachable: Error) -> Error {
        match self {
            Self::Stopped => Error::Stopped,
            Self::Unreachable => unreachable,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use super::Client;
    use crate::Cancel;

    #[test]
    fn a_cancelled_request_opens_no_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
        let address = listener.local_addr().expect("address");
        let cancel = Cancel::new();
        cancel.cancel();
        let client = Client::new();
        let Ok(_download) = client.get(&format!("https://{address}/file"), 0, &cancel) else {
            panic!("request starts");
        };
        thread::sleep(Duration::from_millis(200));
        listener.set_nonblocking(true).expect("nonblocking");
        assert!(
            listener.accept().is_err(),
            "a connection was opened after cancel"
        );
    }
}
