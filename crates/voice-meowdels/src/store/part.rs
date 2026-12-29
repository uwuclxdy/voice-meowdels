use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use super::{ENTRY, remove_if_there};
use crate::content::{Content, Hasher};
use crate::{Cancel, Error, storage_error};

const CHUNK: usize = 1 << 16;

/// A file on its way into the store. Nothing gets into the store another way.
///
/// It grows as `<name>.part` and gets its name in [`Part::finish`], once its content is right.
pub(super) struct Part<'a> {
    name: &'a str,
    expected: &'a Content,
    path: PathBuf,
    file: fs::File,
    written: u64,
    hasher: Hasher,
}

impl<'a> Part<'a> {
    /// Start `name` in `folder`, keeping what an earlier install left in `<name>.part`.
    pub(super) fn create(
        folder: &Path,
        name: &'a str,
        expected: &'a Content,
        cancel: &Cancel,
    ) -> Result<Self, Error> {
        cancel.check()?;
        let path = folder.join(format!("{name}.part"));
        let mut file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(storage_error)?;
        let length = file.metadata().map_err(storage_error)?.len();
        if length > expected.bytes {
            return Err(refuse(&path, name));
        }
        let mut written = 0;
        let mut hasher = Hasher::new();
        let mut chunk = vec![0; CHUNK];
        while written < length {
            cancel.check()?;
            let want = usize::try_from((length - written).min(CHUNK as u64)).unwrap_or(CHUNK);
            let read = file.read(&mut chunk[..want]).map_err(storage_error)?;
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > expected.bytes {
                return Err(refuse(&path, name));
            }
            hasher.add(&chunk[..read]);
        }
        cancel.check()?;
        if written > 0 {
            file.seek(SeekFrom::Start(written)).map_err(storage_error)?;
        }
        Ok(Self {
            name,
            expected,
            path,
            file,
            written,
            hasher,
        })
    }

    /// Start `name` in `folder` with an empty `<name>.part`.
    pub(super) fn fresh(
        folder: &Path,
        name: &'a str,
        expected: &'a Content,
    ) -> Result<Self, Error> {
        let path = folder.join(format!("{name}.part"));
        let file = fs::File::create(&path).map_err(storage_error)?;
        Ok(Self {
            name,
            expected,
            path,
            file,
            written: 0,
            hasher: Hasher::new(),
        })
    }

    /// How many bytes of the file are already in `<name>.part`.
    pub(super) fn written(&self) -> u64 {
        self.written
    }

    /// Whether `<name>.part` holds a whole file, ready for [`Part::finish`].
    pub(super) fn complete(&self) -> bool {
        self.written == self.expected.bytes
    }

    /// Whether `<name>.part` holds a whole file with the right checksum.
    pub(super) fn keeps(&self) -> bool {
        self.written == self.expected.bytes && self.hasher.gives(self.expected.sha256)
    }

    /// Empty `<name>.part` again, to write it from its first byte.
    pub(super) fn restart(&mut self) -> Result<(), Error> {
        self.file.set_len(0).map_err(storage_error)?;
        self.file.seek(SeekFrom::Start(0)).map_err(storage_error)?;
        self.written = 0;
        self.hasher = Hasher::new();
        Ok(())
    }

    /// Add the next bytes. A file that gets longer than expected is deleted and refused.
    pub(super) fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let Some(written) = self.written.checked_add(bytes.len() as u64) else {
            return Err(self.refuse());
        };
        if written > self.expected.bytes {
            return Err(self.refuse());
        }
        self.file.write_all(bytes).map_err(storage_error)?;
        self.written = written;
        self.hasher.add(bytes);
        Ok(())
    }

    /// Give the file its name, if its content is what was expected.
    ///
    /// A file that is too short stays as `<name>.part`, a wrong one is deleted.
    pub(super) fn finish(self, cancel: &Cancel) -> Result<(), Error> {
        cancel.check()?;
        if self.written < self.expected.bytes {
            return Err(Error::Unreachable {
                file: self.name.to_owned(),
            });
        }
        if !self.hasher.gives(self.expected.sha256) {
            return Err(self.refuse());
        }
        // Without this a power cut can leave a file with the right name and size, but no content.
        self.file.sync_all().map_err(storage_error)?;
        cancel.check()?;
        let Part {
            name, path, file, ..
        } = self;
        drop(file);
        if name != ENTRY {
            // An `entry.json` that is already there may list another file of this name and
            // size. The folder is no model from here until the new one comes.
            remove_if_there(&path.with_file_name(ENTRY))?;
        }
        fs::rename(&path, path.with_file_name(name)).map_err(storage_error)
    }

    pub(super) fn refuse(&self) -> Error {
        refuse(&self.path, self.name)
    }
}

fn refuse(path: &Path, name: &str) -> Error {
    match fs::remove_file(path) {
        Ok(()) => Error::WrongFile {
            file: name.to_owned(),
        },
        Err(e) => storage_error(e),
    }
}
