//! Server configuration file reading and validation.

use std::env;
use std::fmt;
use std::path::{Path, PathBuf};

use voice_meowdels::{ModelFiles, Settings};

/// Parsed configuration values shared by the running server.
pub(crate) struct Config {
    pub(crate) files: ModelFiles,
    pub(crate) port: u16,
    pub(crate) settings: Settings,
    /// How the configuration path is shown in startup errors.
    pub(crate) source: String,
}

impl Config {
    pub(crate) fn fail(&self, message: impl Into<String>) -> StartError {
        StartError::at(&self.source, message)
    }
}

/// One startup sentence: a configuration or argument problem.
#[derive(Debug)]
pub(crate) struct StartError {
    file: Option<String>,
    message: String,
}

impl StartError {
    fn plain(message: impl Into<String>) -> Self {
        Self {
            file: None,
            message: message.into(),
        }
    }

    fn at(file: &str, message: impl Into<String>) -> Self {
        Self {
            file: Some(file.to_owned()),
            message: message.into(),
        }
    }
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.file {
            Some(file) => write!(f, "{file}: {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// The values a valid configuration file provides.
pub(crate) struct Values {
    pub(crate) files: ModelFiles,
    pub(crate) port: u16,
    pub(crate) settings: Settings,
}

pub(crate) fn read() -> Result<Config, StartError> {
    let path = path_from_args()?;
    let source = shown(&path);
    let text = std::fs::read_to_string(&path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            StartError::plain(format!(
                "{source} not found. Create it or pass --config <file>."
            ))
        } else {
            StartError::at(&source, format!("cannot read file: {error}"))
        }
    })?;
    let values = parse(&text).map_err(|message| StartError::at(&source, message))?;
    Ok(Config {
        files: values.files,
        port: values.port,
        settings: values.settings,
        source,
    })
}

fn path_from_args() -> Result<PathBuf, StartError> {
    let mut args = env::args_os().skip(1);
    match (args.next(), args.next(), args.next()) {
        (None, _, _) => default_path(),
        (Some(flag), Some(path), None) if flag == "--config" => Ok(PathBuf::from(path)),
        _ => Err(StartError::plain(
            "usage: voice-meowdels-server [--config <file>]",
        )),
    }
}

fn default_path() -> Result<PathBuf, StartError> {
    let name = Path::new("voice-meowdels").join("server.toml");
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
        && Path::new(&xdg).is_absolute()
    {
        return Ok(PathBuf::from(xdg).join(name));
    }
    let home = env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            StartError::plain(
                "cannot find the configuration directory; set HOME or XDG_CONFIG_HOME, or pass --config <file>",
            )
        })?;
    Ok(PathBuf::from(home).join(".config").join(name))
}

fn shown(path: &Path) -> String {
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        if let Ok(rest) = path.strip_prefix(&home) {
            return if rest.as_os_str().is_empty() {
                "~".to_owned()
            } else {
                format!("~/{}", rest.display())
            };
        }
    }
    path.display().to_string()
}

const PORT_ERROR: &str = "key \"port\": expected a whole number from 1 to 65535";

pub(crate) fn parse(text: &str) -> Result<Values, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|error: toml::de::Error| match error.span() {
            Some(span) => {
                let line = text.as_bytes()[..span.start.min(text.len())]
                    .iter()
                    .filter(|&&byte| byte == b'\n')
                    .count()
                    + 1;
                format!("invalid TOML at line {line}")
            }
            None => "invalid TOML".to_owned(),
        })?;
    for key in table.keys() {
        if !matches!(
            key.as_str(),
            "model" | "speech_finder" | "port" | "language" | "settings"
        ) {
            return Err(format!("unknown key {key:?}"));
        }
    }
    let string = |key: &str| match table.get(key) {
        None => Err(format!("missing key {key:?}")),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| format!("key {key:?}: expected a string")),
    };
    let files = ModelFiles::new(string("model")?, string("speech_finder")?);
    let port = match table.get("port") {
        None => 18_200,
        Some(value) => value
            .as_integer()
            .and_then(|number| u16::try_from(number).ok())
            .filter(|port| *port != 0)
            .ok_or_else(|| PORT_ERROR.to_owned())?,
    };
    let language = match table.get("language").map(toml::Value::as_str) {
        None | Some(Some("auto")) => None,
        Some(Some(code)) => Some(code.to_owned()),
        Some(None) => {
            return Err(
                "key \"language\": expected a string such as \"en\" or \"auto\"".to_owned(),
            );
        }
    };
    let mut settings = Settings::default();
    if let Some(value) = table.get("settings") {
        let Some(section) = value.as_table() else {
            return Err("key \"settings\": expected a table".to_owned());
        };
        for key in section.keys() {
            if !matches!(
                key.as_str(),
                "punctuation" | "spoken_quotes" | "remove_uh" | "remove_stutters"
            ) {
                let path = format!("settings.{key}");
                return Err(format!("unknown key {path:?}"));
            }
        }
        for (key, slot) in [
            ("punctuation", &mut settings.punctuation),
            ("spoken_quotes", &mut settings.spoken_quotes),
            ("remove_uh", &mut settings.remove_uh),
            ("remove_stutters", &mut settings.remove_stutters),
        ] {
            if let Some(value) = section.get(key) {
                *slot = value.as_bool().ok_or_else(|| {
                    let path = format!("settings.{key}");
                    format!("key {path:?}: expected true or false")
                })?;
            }
        }
    }
    settings.language = language;
    Ok(Values {
        files,
        port,
        settings,
    })
}
