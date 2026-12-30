//! Server configuration file reading and validation.

use std::env;
use std::fmt;
use std::path::{Path, PathBuf};

use voice_meowdels::{Error, ModelFiles, OwnWord, RemoveUh, Settings, Software, WordList, Words};

/// Parsed configuration values shared by the running server.
pub(crate) struct Config {
    pub(crate) files: ModelFiles,
    pub(crate) port: u16,
    pub(crate) settings: Settings,
    /// Both word lists a request picks from.
    pub(crate) words: Option<WordLists>,
    /// How the configuration path is shown in startup errors.
    pub(crate) source: String,
}

/// The word lists a request picks from with `software_words` and `own_words`.
#[derive(Clone, Debug)]
pub(crate) struct WordLists {
    pub(crate) off: WordList,
    pub(crate) on: WordList,
    pub(crate) software_only: WordList,
    pub(crate) software: bool,
}

impl WordLists {
    /// The list for a request's `own_words` and `software_words` switches.
    pub(crate) fn pick(&self, own: bool, software: bool) -> Option<WordList> {
        match (own, software) {
            (true, false) => Some(self.off.clone()),
            (true, true) => Some(self.on.clone()),
            (false, true) => Some(self.software_only.clone()),
            (false, false) => None,
        }
    }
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
    pub(crate) words: Option<WordsConfig>,
}

/// The word settings before the files are opened.
pub(crate) struct WordsConfig {
    pub(crate) folder: PathBuf,
    pub(crate) own: Vec<OwnWord>,
    pub(crate) software: bool,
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
    let Values {
        files,
        port,
        mut settings,
        words,
    } = parse(&text).map_err(|message| StartError::at(&source, message))?;
    let words = match words {
        None => None,
        Some(words) => {
            let loaded = Words::open(&words.folder)
                .map_err(|error| StartError::at(&source, word_error(&error)))?;
            let list = |own: &[OwnWord], software: Software| {
                loaded
                    .list(own, software)
                    .map_err(|error| StartError::at(&source, word_error(&error)))
            };
            let off = list(&words.own, Software::Off)?;
            let on = list(&words.own, Software::On)?;
            let software_only = list(&[], Software::On)?;
            settings.repair = Some(if words.software {
                on.clone()
            } else {
                off.clone()
            });
            Some(WordLists {
                off,
                on,
                software_only,
                software: words.software,
            })
        }
    };
    Ok(Config {
        files,
        port,
        settings,
        words,
        source,
    })
}

/// One sentence for a word file or own word the configuration cannot use.
fn word_error(error: &Error) -> String {
    match error {
        Error::InvalidWords(_) => {
            format!("key \"words\": {error}")
        }
        Error::OwnWordRefused { index } => format!(
            "key \"settings.own_words[{index}]\": expected at least 3 sounds, at most 40 signs \
             and 3 parts; signs such as + need sounds_like"
        ),
        _ => error.to_string(),
    }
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
            "model" | "speech_finder" | "port" | "language" | "words" | "settings"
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
    let words = match table.get("words") {
        None => None,
        Some(value) => {
            Some(PathBuf::from(value.as_str().ok_or_else(|| {
                "key \"words\": expected a string".to_owned()
            })?))
        }
    };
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
    let mut own_words: Option<Vec<OwnWord>> = None;
    let mut software_words: Option<bool> = None;
    if let Some(value) = table.get("settings") {
        let Some(section) = value.as_table() else {
            return Err("key \"settings\": expected a table".to_owned());
        };
        for key in section.keys() {
            if !matches!(
                key.as_str(),
                "punctuation"
                    | "spoken_quotes"
                    | "remove_uh"
                    | "remove_stutters"
                    | "own_words"
                    | "software_words"
            ) {
                let path = format!("settings.{key}");
                return Err(format!("unknown key {path:?}"));
            }
        }
        for (key, slot) in [
            ("punctuation", &mut settings.punctuation),
            ("spoken_quotes", &mut settings.spoken_quotes),
            ("remove_stutters", &mut settings.remove_stutters),
        ] {
            if let Some(value) = section.get(key) {
                *slot = value.as_bool().ok_or_else(|| {
                    let path = format!("settings.{key}");
                    format!("key {path:?}: expected true or false")
                })?;
            }
        }
        settings.remove_uh = match section.get("remove_uh") {
            None | Some(toml::Value::Boolean(false)) => RemoveUh::No,
            Some(toml::Value::Boolean(true)) => RemoveUh::All,
            Some(toml::Value::String(text)) if text == "short" => RemoveUh::Short,
            Some(_) => {
                return Err(
                    "key \"settings.remove_uh\": expected true, false or \"short\"".to_owned(),
                );
            }
        };
        if let Some(value) = section.get("own_words") {
            own_words = Some(parse_own_words(value)?);
        }
        if let Some(value) = section.get("software_words") {
            software_words = Some(value.as_bool().ok_or_else(|| {
                "key \"settings.software_words\": expected true or false".to_owned()
            })?);
        }
    }
    if words.is_none() && (own_words.is_some() || software_words.is_some()) {
        let key = if own_words.is_some() {
            "settings.own_words"
        } else {
            "settings.software_words"
        };
        return Err(format!("key {key:?}: needs key \"words\""));
    }
    if (own_words.is_some() || software_words == Some(true)) && language.as_deref() != Some("en") {
        let key = if own_words.is_some() {
            "settings.own_words"
        } else {
            "settings.software_words"
        };
        return Err(format!("key {key:?}: needs language = \"en\""));
    }
    if settings.remove_uh == RemoveUh::Short && language.as_deref() != Some("en") {
        return Err("key \"settings.remove_uh\": \"short\" needs language = \"en\"".to_owned());
    }
    let words = words.map(|folder| WordsConfig {
        folder,
        own: own_words.unwrap_or_default(),
        software: software_words.unwrap_or(false),
    });
    settings.language = language;
    Ok(Values {
        files,
        port,
        settings,
        words,
    })
}

fn parse_own_words(value: &toml::Value) -> Result<Vec<OwnWord>, String> {
    let Some(list) = value.as_array() else {
        return Err("key \"settings.own_words\": expected a list of words".to_owned());
    };
    let mut own = Vec::with_capacity(list.len());
    for (index, item) in list.iter().enumerate() {
        let path = format!("settings.own_words[{index}]");
        match item {
            toml::Value::String(word) => own.push(OwnWord::new(word.as_str())),
            toml::Value::Table(table) => {
                for key in table.keys() {
                    if !matches!(key.as_str(), "word" | "sounds_like") {
                        let path = format!("{path}.{key}");
                        return Err(format!("unknown key {path:?}"));
                    }
                }
                let word = match table.get("word") {
                    None => {
                        return Err(format!("key {path:?}: missing key \"word\""));
                    }
                    Some(word) => word.as_str().ok_or_else(|| {
                        format!("key {:?}: expected a string", format!("{path}.word"))
                    })?,
                };
                match table.get("sounds_like") {
                    None => own.push(OwnWord::new(word)),
                    Some(like) => {
                        let like = like.as_str().ok_or_else(|| {
                            format!("key {:?}: expected a string", format!("{path}.sounds_like"))
                        })?;
                        own.push(OwnWord::said_like(word, like));
                    }
                }
            }
            _ => {
                return Err(format!(
                    "key {path:?}: expected a string or a table with word and sounds_like"
                ));
            }
        }
    }
    Ok(own)
}
