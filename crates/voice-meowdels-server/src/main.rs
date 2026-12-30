//! Local transcription server that answers like a whisper server on loopback.

mod audio;
mod config;
mod log;
mod server;
#[cfg(test)]
mod tests;

use std::net::Ipv4Addr;
use std::process::ExitCode;

use tokio::net::TcpListener;
use voice_meowdels::{Device, Error, Listener, ModelFiles};

use config::StartError;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    #[cfg(unix)]
    let _ = rustix::process::setrlimit(
        rustix::process::Resource::Core,
        rustix::process::Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    );
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::write(&format!("voice-meowdels-server: {error}"));
            ExitCode::from(1)
        }
    }
}

async fn run() -> Result<(), StartError> {
    let config = config::read()?;
    let listener = Listener::load(&config.files, Device::Auto)
        .map_err(|error| config.fail(model_error(error, &config.files)))?;
    if let Some(code) = &config.settings.language
        && !listener.languages().contains(code)
    {
        return Err(config.fail(format!(
            "key \"language\": unknown language {code:?}; this model knows {}",
            listener.languages().join(", ")
        )));
    }
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))
        .await
        .map_err(|error| {
            config.fail(format!(
                "key \"port\": cannot listen on 127.0.0.1:{}: {error}",
                config.port
            ))
        })?;
    log::write(&log::started(config.port));
    let app = server::router(listener, config.settings.clone(), config.words.clone());
    axum::serve(socket, app)
        .await
        .map_err(|_| config.fail("the server stopped unexpectedly"))?;
    Ok(())
}

fn model_error(error: Error, files: &ModelFiles) -> String {
    match error {
        Error::Unreadable(path) if path == files.model => {
            format!("key \"model\": cannot read {}", quoted(&path))
        }
        Error::Unreadable(path) => {
            format!("key \"speech_finder\": cannot read {}", quoted(&path))
        }
        Error::InvalidModel(path) => {
            format!("key \"model\": {} is not a listening model", quoted(&path))
        }
        Error::InvalidSpeechFinder(path) => {
            format!(
                "key \"speech_finder\": {} is not a speech finder",
                quoted(&path)
            )
        }
        Error::DumpDir => {
            "TRANSCRIBE_DUMP_DIR is set: the engine would write recordings to disk".to_owned()
        }
        Error::Engine => "the models did not start".to_owned(),
        _ => "the models did not load".to_owned(),
    }
}

fn quoted(path: &std::path::Path) -> String {
    format!("\"{}\"", path.display())
}
