use std::fs;
use std::io::{self, Read};
use std::path::Path;

use aws_lc_rs::digest::{Context, SHA256, digest};
use serde::Deserialize;

use crate::{Cancel, Error, storage_error};

/// What has to be in a file, whatever its name and wherever it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Content {
    pub(crate) bytes: u64,
    pub(crate) sha256: Sha256,
}

impl Content {
    pub(crate) fn of(bytes: &[u8]) -> Self {
        let mut sum = [0; 32];
        sum.copy_from_slice(digest(&SHA256, bytes).as_ref());
        Self {
            bytes: bytes.len() as u64,
            sha256: Sha256(sum),
        }
    }

    /// Whether the file at `path` is there and holds exactly this.
    pub(crate) fn is_in(&self, path: &Path, cancel: &Cancel) -> Result<bool, Error> {
        cancel.check()?;
        let mut file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(storage_error(e)),
        };
        if file.metadata().map_err(storage_error)?.len() != self.bytes {
            return Ok(false);
        }
        let mut hasher = Hasher::new();
        let mut chunk = vec![0; 1 << 16];
        loop {
            cancel.check()?;
            let length = file.read(&mut chunk).map_err(storage_error)?;
            if length == 0 {
                return Ok(hasher.gives(self.sha256));
            }
            hasher.add(&chunk[..length]);
        }
    }
}

/// A checksum, written in a list as 64 hexadecimal digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct Sha256([u8; 32]);

impl TryFrom<String> for Sha256 {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        const EXPECTED: &str = "expected 64 hexadecimal digits";
        // `from_str_radix` alone would also read a sign.
        if text.len() != 64 || !text.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(EXPECTED);
        }
        let mut sum = [0; 32];
        for (i, byte) in sum.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(|_| EXPECTED)?;
        }
        Ok(Self(sum))
    }
}

/// The checksum of bytes that arrive piece by piece.
pub(crate) struct Hasher(Context);

impl Hasher {
    pub(crate) fn new() -> Self {
        Self(Context::new(&SHA256))
    }

    pub(crate) fn add(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub(crate) fn gives(&self, expected: Sha256) -> bool {
        self.0.clone().finish().as_ref() == expected.0
    }
}
