//! HTTP handling for whisper-style multipart transcription requests.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::Json;
use axum::Router;
use axum::body::{Body, Bytes, HttpBody};
use axum::extract::multipart::MultipartError;
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use http_body::Frame;
use serde::Serialize;
use tokio::sync::{Mutex, OwnedSemaphorePermit, Semaphore};
use voice_meowdels::{Cancel, Error, Heard, Listener, RemoveUh, Settings, Sound};

use crate::audio;
use crate::config::WordLists;
use crate::log;

pub(crate) const MAX_BODY: usize = 200_000_000;
pub(crate) const HELD_BODY: usize = 3 * MAX_BODY;
const ROUTES: [&str; 2] = ["/inference", "/v1/audio/transcriptions"];

const ORIGIN_ERROR: &str = "web pages cannot use this server";
const ROUTES_ERROR: &str = "only POST /inference and POST /v1/audio/transcriptions are supported";
const SIZE_ERROR: &str = "the request is over 200 MB";
const BUSY_ERROR: &str = "too many recordings at once; try again";
const FORM_ERROR: &str = "body must be a multipart/form-data form with a file field";
const FILE_ERROR: &str = "the form has no file field; send the WAV as \"file\"";
const AUDIO_ERROR: &str =
    "file must be a WAV with 16, 24 or 32 bit integer or 32 bit float samples";
const SOUND_ERROR: &str = "the WAV needs a rate of 8000 to 192000 Hz and complete, finite samples";
const LANGUAGE_ERROR: &str = "language must be a language code such as en or auto";
const REMOVE_UH_ERROR: &str = "remove_uh must be true, false or short";
const FORMAT_ERROR: &str = "response_format must be json or text";
const ENGINE_ERROR: &str = "speech recognition failed";

/// The operation the server serializes: recognize one recording.
pub(crate) trait Engine: Send {
    fn transcribe(
        &mut self,
        sound: Sound<'_>,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<Heard, Error>;
}

impl Engine for Listener {
    fn transcribe(
        &mut self,
        sound: Sound<'_>,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<Heard, Error> {
        Self::listen(self, sound, settings, cancel)
    }
}

/// Build the router that serves both whisper paths with the given engine.
pub(crate) fn router<E: Engine + 'static>(
    engine: E,
    defaults: Settings,
    words: Option<WordLists>,
) -> Router {
    router_with_budget(engine, defaults, words, Arc::new(Semaphore::new(HELD_BODY)))
}

pub(crate) fn router_with_budget<E: Engine + 'static>(
    engine: E,
    defaults: Settings,
    words: Option<WordLists>,
    budget: Arc<Semaphore>,
) -> Router {
    Router::new().fallback(handle::<E>).with_state((
        Arc::new(Mutex::new(engine)),
        defaults,
        words,
        budget,
    ))
}

#[derive(Debug, Default)]
struct Held {
    permits: std::sync::Mutex<Option<OwnedSemaphorePermit>>,
    exceeded: AtomicBool,
}

impl Held {
    fn charge(&self, budget: &Arc<Semaphore>, bytes: usize) -> bool {
        let permit = u32::try_from(bytes)
            .ok()
            .and_then(|count| Arc::clone(budget).try_acquire_many_owned(count).ok());
        let Some(permit) = permit else {
            self.exceeded.store(true, Ordering::Release);
            return false;
        };
        let mut held = self.permits.lock().expect("body budget lock");
        match held.as_mut() {
            Some(current) => current.merge(permit),
            None => *held = Some(permit),
        }
        true
    }

    fn release(&self) {
        *self.permits.lock().expect("body budget lock") = None;
    }
}

struct Counted {
    inner: Body,
    budget: Arc<Semaphore>,
    held: Arc<Held>,
}

impl HttpBody for Counted {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match Pin::new(&mut self.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref()
                    && !self.held.charge(&self.budget, data.len())
                {
                    return Poll::Ready(Some(Err(axum::Error::new(std::io::Error::other(
                        BUSY_ERROR,
                    )))));
                }
                Poll::Ready(Some(Ok(frame)))
            }
            Poll::Ready(Some(Err(error))) => Poll::Ready(Some(Err(error))),
            Poll::Ready(None) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    }
}

#[derive(Serialize)]
struct Answer {
    text: String,
}

#[derive(Serialize)]
struct ErrorAnswer {
    error: String,
}

#[derive(Clone, Copy)]
enum Format {
    Json,
    Text,
}

enum Failure {
    BadRequest(String),
    Engine,
}

impl Failure {
    fn from_error(error: Error) -> Self {
        match error {
            Error::UnknownLanguage { code, known } => {
                Self::BadRequest(unknown_language(&code, &known))
            }
            Error::UnusableSound(_) => Self::BadRequest(SOUND_ERROR.to_owned()),
            _ => Self::Engine,
        }
    }
}

struct RequestLog {
    started: Instant,
    cancel: Cancel,
    done: bool,
}

impl RequestLog {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            cancel: Cancel::new(),
            done: false,
        }
    }

    fn cancel(&self) -> Cancel {
        self.cancel.clone()
    }

    fn finish(mut self, line: &str, response: Response) -> Response {
        self.done = true;
        log::write(line);
        response
    }

    fn success(self, seconds: f64, speech: bool, response: Response) -> Response {
        let line = log::success(self.started, seconds, speech);
        self.finish(&line, response)
    }

    fn fail(self, status: StatusCode, sentence: &str, kind: &str) -> Response {
        let response = error_response(status, sentence);
        let line = log::failed(kind);
        self.finish(&line, response)
    }
}

impl Drop for RequestLog {
    fn drop(&mut self) {
        if !self.done {
            self.cancel.cancel();
            log::write(&log::failed("cancelled"));
        }
    }
}

fn error_response(status: StatusCode, sentence: &str) -> Response {
    let answer = ErrorAnswer {
        error: sentence.to_owned(),
    };
    (status, Json(answer)).into_response()
}

fn unknown_language(code: &str, known: &[String]) -> String {
    format!(
        "unknown language {code:?}; this model knows {}",
        known.join(", ")
    )
}

type StateData<E> = (Arc<Mutex<E>>, Settings, Option<WordLists>, Arc<Semaphore>);

async fn handle<E: Engine + 'static>(
    State((queue, defaults, words, budget)): State<StateData<E>>,
    request: Request,
) -> Response {
    let guard = RequestLog::new();
    let (parts, body) = request.into_parts();
    if parts.headers.contains_key(header::ORIGIN) {
        return guard.fail(StatusCode::FORBIDDEN, ORIGIN_ERROR, "forbidden");
    }
    if !ROUTES.contains(&parts.uri.path()) {
        return guard.fail(StatusCode::NOT_FOUND, ROUTES_ERROR, "not_found");
    }
    if parts.method != Method::POST {
        let mut response = guard.fail(
            StatusCode::METHOD_NOT_ALLOWED,
            ROUTES_ERROR,
            "method_not_allowed",
        );
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return response;
    }
    if content_length(&parts.headers).is_some_and(|length| length > MAX_BODY as u64) {
        return guard.fail(StatusCode::PAYLOAD_TOO_LARGE, SIZE_ERROR, "too_large");
    }
    let held = Arc::new(Held::default());
    let mut request = Request::from_parts(
        parts,
        Body::new(Counted {
            inner: body,
            budget,
            held: Arc::clone(&held),
        }),
    );
    DefaultBodyLimit::max(MAX_BODY).apply(&mut request);
    let Ok(mut form) = Multipart::from_request(request, &()).await else {
        return guard.fail(StatusCode::BAD_REQUEST, FORM_ERROR, "bad_request");
    };
    let mut settings = defaults.clone();
    let mut own_words = true;
    let mut software_words = words.as_ref().is_some_and(|lists| lists.software);
    let mut output = Format::Json;
    let mut wav = None;
    loop {
        let field = match form.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(error) => return form_failure(guard, &held, &error),
        };
        let name = field.name().map(str::to_owned);
        let value = match field.bytes().await {
            Ok(value) => value,
            Err(error) => return form_failure(guard, &held, &error),
        };
        match name.as_deref() {
            Some("file") => wav = Some(value),
            Some("language") => match std::str::from_utf8(&value) {
                Ok("auto") => settings.language = None,
                Ok(code) => settings.language = Some(code.to_owned()),
                Err(_) => {
                    return guard.fail(StatusCode::BAD_REQUEST, LANGUAGE_ERROR, "bad_request");
                }
            },
            Some("response_format") => {
                output = match value.as_ref() {
                    b"json" => Format::Json,
                    b"text" => Format::Text,
                    _ => return guard.fail(StatusCode::BAD_REQUEST, FORMAT_ERROR, "bad_request"),
                };
            }
            Some("remove_uh") => {
                settings.remove_uh = match value.as_ref() {
                    b"true" => RemoveUh::All,
                    b"false" => RemoveUh::No,
                    b"short" => RemoveUh::Short,
                    _ => {
                        return guard.fail(StatusCode::BAD_REQUEST, REMOVE_UH_ERROR, "bad_request");
                    }
                };
            }
            Some(
                name @ ("punctuation" | "spoken_quotes" | "remove_stutters" | "software_words"
                | "own_words"),
            ) => {
                let flag = match value.as_ref() {
                    b"true" => true,
                    b"false" => false,
                    _ => {
                        let sentence = format!("{name} must be true or false");
                        return guard.fail(StatusCode::BAD_REQUEST, &sentence, "bad_request");
                    }
                };
                match name {
                    "punctuation" => settings.punctuation = flag,
                    "spoken_quotes" => settings.spoken_quotes = flag,
                    "remove_stutters" => settings.remove_stutters = flag,
                    "software_words" => software_words = flag,
                    _ => own_words = flag,
                }
            }
            _ => {}
        }
    }
    drop(form);
    if let Some(lists) = &words {
        settings.repair = lists.pick(own_words, software_words);
    }
    let Some(wav) = wav else {
        return guard.fail(StatusCode::BAD_REQUEST, FILE_ERROR, "bad_request");
    };
    let mut engine = Arc::clone(&queue).lock_owned().await;
    let worker_cancel = guard.cancel();
    let worker_held = Arc::clone(&held);
    let finished = tokio::task::spawn_blocking(move || {
        let result = (|| {
            let audio =
                audio::read(&wav).map_err(|_| Failure::BadRequest(AUDIO_ERROR.to_owned()))?;
            drop(wav);
            worker_held.release();
            let seconds = audio.seconds();
            let heard = engine
                .transcribe(audio.sound(), &settings, &worker_cancel)
                .map_err(Failure::from_error)?;
            Ok::<_, Failure>((seconds, heard))
        })();
        (engine, result)
    })
    .await;
    let Ok((engine, result)) = finished else {
        return guard.fail(StatusCode::INTERNAL_SERVER_ERROR, ENGINE_ERROR, "engine");
    };
    let response = match result {
        Ok((seconds, heard)) => {
            let Heard { text, speech, .. } = heard;
            let response = match output {
                Format::Json => Json(Answer { text }).into_response(),
                Format::Text => {
                    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
                }
            };
            guard.success(seconds, speech, response)
        }
        Err(Failure::BadRequest(sentence)) => {
            guard.fail(StatusCode::BAD_REQUEST, &sentence, "bad_request")
        }
        Err(Failure::Engine) => {
            guard.fail(StatusCode::INTERNAL_SERVER_ERROR, ENGINE_ERROR, "engine")
        }
    };
    drop(engine);
    response
}

fn form_failure(guard: RequestLog, held: &Held, error: &MultipartError) -> Response {
    if held.exceeded.load(Ordering::Acquire) {
        guard.fail(StatusCode::SERVICE_UNAVAILABLE, BUSY_ERROR, "busy")
    } else if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
        guard.fail(StatusCode::PAYLOAD_TOO_LARGE, SIZE_ERROR, "too_large")
    } else {
        guard.fail(StatusCode::BAD_REQUEST, FORM_ERROR, "bad_request")
    }
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(header::CONTENT_LENGTH)?.to_str().ok()?;
    value.parse().ok()
}
