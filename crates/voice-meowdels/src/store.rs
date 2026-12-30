use std::fs::TryLockError;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::{fs, io, thread, time::Duration};

use crate::content::Content;
use crate::download::{Client, Failure, Start};
use crate::list::{Entry, ListedFile, is_id};
use crate::{Cancel, Error, ModelFiles, storage_error};

mod part;

use part::Part;

/// How often an install waiting for another one looks at its lock.
const WAIT: Duration = Duration::from_millis(50);

/// The entry of a model, beside its files. It comes last: without it nothing is installed.
pub(crate) const ENTRY: &str = "entry.json";

/// A folder with installed models.
///
/// One revision lives in `<folder>/<id>/<revision>/`: every file of the entry, its licence
/// and notice files among them, and `entry.json`, the entry as the list has it. A file on
/// its way there is `<name>.part` until it is complete. Lock files
/// `<folder>/.<id>-<revision>.lock` sit beside the model folders and are never deleted.
/// [`Store::remove`] waits while an install of the same revision holds its lock.
///
/// ```no_run
/// use voice_meowdels::{Cancel, Device, Listener, ModelList, Store};
///
/// let cancel = Cancel::new();
/// let list = ModelList::fetch(&cancel)?;
/// let store = Store::new("/path/models");
/// if let Some(model) = list.listening(Some("en")).next() {
///     let files = store.install(model, &cancel, |progress| {
///         println!("{} of {} bytes", progress.done, progress.total);
///     })?;
///     let listener = Listener::load(&files, Device::Auto)?;
///     assert!(listener.languages().contains(&"en".to_owned()));
/// }
/// # Ok::<(), voice_meowdels::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    folder: PathBuf,
}

/// The operating system's lock on one revision, held until this is dropped.
struct Lock {
    _file: fs::File,
}

/// A model that is ready to use.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Installed {
    /// Its folder, `<store>/<id>/<revision>`, holding its files and `entry.json`.
    pub folder: PathBuf,
    /// The entry it was installed from.
    pub entry: Entry,
    /// Its files, for [`Listener::load`](crate::Listener::load).
    pub files: ModelFiles,
}

/// How far an install has come, in bytes of all files of the model together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Progress {
    /// Bytes that have arrived. Never falls within one install.
    pub done: u64,
    /// Bytes of the whole model.
    pub total: u64,
}

impl Store {
    /// Use `folder`. The first install creates it. An empty path is the current folder.
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        let folder = folder.into();
        Self {
            // An empty path can be joined to, but not read.
            folder: if folder.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                folder
            },
        }
    }

    /// Download the model unless it is installed, and return its files.
    ///
    /// Each file is compared with the checksum in the list before it counts, so a model is
    /// installed whole or not at all, also after a crash. An installed model needs no
    /// connection, and its folder may be read-only. `progress` is called on this thread, and
    /// `done` is `total` at the end.
    ///
    /// # Errors
    /// Returns [`Error::EntryRefused`] for a model this version cannot run, [`Error::Stopped`]
    /// on cancellation, [`Error::Unreachable`] or [`Error::WrongFile`] with the file that
    /// failed, or [`Error::DiskFull`] or [`Error::Storage`] if the folder cannot be used.
    /// After any of them the call can be repeated. If the same id and revision was installed
    /// with other files, that model counts until the first of them is replaced.
    pub fn install(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: impl FnMut(Progress),
    ) -> Result<ModelFiles, Error> {
        let folder = self.folder_of(entry);
        let files = entry.model_files(&folder).ok_or(Error::EntryRefused)?;
        self.ensure(entry, cancel, progress)?;
        Ok(files)
    }

    /// Download the word files unless they are installed, and return their folder for
    /// [`Words::open`](crate::Words::open).
    ///
    /// # Errors
    /// Returns [`Error::EntryRefused`] for an entry this version cannot read, or the errors of
    /// [`Store::install`].
    pub fn install_words(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        progress: impl FnMut(Progress),
    ) -> Result<PathBuf, Error> {
        if !entry.has_words() {
            return Err(Error::EntryRefused);
        }
        let folder = self.folder_of(entry);
        self.ensure(entry, cancel, progress)?;
        Ok(folder)
    }

    /// Install `entry` into its folder and report its whole size done.
    fn ensure(
        &self,
        entry: &Entry,
        cancel: &Cancel,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), Error> {
        let folder = self.folder_of(entry);
        cancel.check()?;
        match self.write(entry, &folder, cancel, &mut progress) {
            // Nothing can be written there, not even a lock file or a new `entry.json`. An
            // installed entry needs nothing written.
            Err(
                Error::Storage(io::ErrorKind::ReadOnlyFilesystem | io::ErrorKind::PermissionDenied)
                | Error::DiskFull,
            ) if self
                .entry_in(&folder)?
                .is_some_and(|installed| installed.has_files_of(entry)) => {}
            written => written?,
        }
        let total = entry.bytes();
        progress(Progress { done: total, total });
        Ok(())
    }

    /// Bring what is missing of the model into `folder`, its `entry.json` last.
    fn write(
        &self,
        entry: &Entry,
        folder: &Path,
        cancel: &Cancel,
        mut progress: impl FnMut(Progress),
    ) -> Result<(), Error> {
        let _lock = self.lock(entry.id(), entry.revision(), Some(cancel))?;
        if let Some(installed) = self.entry_in(folder)?
            && installed.json() == entry.json()
        {
            return Ok(());
        }
        cancel.check()?;
        fs::create_dir_all(folder).map_err(storage_error)?;
        let total = entry.bytes();
        let mut states = Vec::with_capacity(entry.files().len());
        let mut done = 0;
        for file in entry.files() {
            cancel.check()?;
            if file.content.is_in(&folder.join(&file.name), cancel)? {
                done += file.content.bytes;
                states.push(None);
            } else {
                let part = folder.join(format!("{}.part", file.name));
                let length = match fs::metadata(&part) {
                    Ok(meta) if meta.is_file() && meta.len() <= file.content.bytes => meta.len(),
                    Ok(_) => 0,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
                    Err(e) => return Err(storage_error(e)),
                };
                done += length;
                states.push(Some(length));
            }
        }
        if done < total {
            progress(Progress { done, total });
        }
        let client = Client::new();
        for (file, state) in entry.files().iter().zip(states) {
            let Some(initial) = state else { continue };
            let mut part = Part::create(folder, &file.name, &file.content, cancel)?;
            let mut credited = part.written();
            if credited > initial {
                done += credited - initial;
                if done < total {
                    progress(Progress { done, total });
                }
            } else {
                credited = initial;
            }
            if part.complete() {
                part.finish(cancel)?;
                continue;
            }
            let mut credit = |written: u64| {
                if written > credited {
                    done += written - credited;
                    credited = written;
                    if done < total {
                        progress(Progress { done, total });
                    }
                }
            };
            if let Some(source) = self.copy_source(&file.content)? {
                copy(&mut part, &source, cancel, &mut credit)?;
                if part.keeps() {
                    part.finish(cancel)?;
                    continue;
                }
                if part.written() != initial {
                    part.restart()?;
                }
            }
            download(&client, &mut part, file, cancel, &mut credit)?;
            part.finish(cancel)?;
        }
        let json = entry.json().as_bytes();
        let content = Content::of(json);
        cancel.check()?;
        let mut part = Part::fresh(folder, ENTRY, &content)?;
        part.write(json)?;
        part.finish(cancel)
    }

    /// The installed models this version can run, by id and revision, without a connection.
    ///
    /// A model with a missing file or one of the wrong size is left out, and installing it
    /// again repairs it. Checksums are not computed here: each file was checked when it came.
    /// Other files and folders in the store do no harm, and what may not be read is left out.
    /// Word entries are not models and do not appear here.
    ///
    /// # Errors
    /// Returns [`Error::Storage`] if the folder of the store is there but cannot be read.
    pub fn installed(&self) -> Result<Vec<Installed>, Error> {
        Ok(self
            .stored()?
            .into_iter()
            .filter_map(|(folder, entry)| {
                let files = entry.model_files(&folder)?;
                Some(Installed {
                    folder,
                    entry,
                    files,
                })
            })
            .collect())
    }

    /// Every installed entry with all its files, of any job, by id and revision.
    fn stored(&self) -> Result<Vec<(PathBuf, Entry)>, Error> {
        let mut entries = Vec::new();
        let found = match fs::read_dir(&self.folder) {
            Ok(found) => found,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(entries),
            Err(e) => return Err(storage_error(e)),
        };
        for model in found {
            let model = model.map_err(storage_error)?.path();
            for revision in children(&model)? {
                if let Some(entry) = self.entry_in(&revision)? {
                    entries.push((revision, entry));
                }
            }
        }
        entries.sort_by(|a, b| {
            let (a, b) = (&a.1, &b.1);
            (a.id(), a.revision()).cmp(&(b.id(), b.revision()))
        });
        Ok(entries)
    }

    /// Delete one revision of a model. One that is not there is no error.
    ///
    /// Waits while another call installs that revision.
    ///
    /// # Errors
    /// Returns [`Error::EntryRefused`] for an id that is no name, or [`Error::Storage`] if its
    /// files cannot be deleted.
    pub fn remove(&self, id: &str, revision: u32) -> Result<(), Error> {
        if !is_id(id) {
            return Err(Error::EntryRefused);
        }
        match fs::metadata(&self.folder) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(storage_error(e)),
        }
        let _lock = self.lock(id, revision, None)?;
        let folder = self.folder.join(id).join(revision.to_string());
        remove_if_there(&folder.join(ENTRY))?;
        match fs::remove_dir_all(&folder) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(storage_error(e)),
        }
    }

    /// Hold the lock of one revision, waiting while another call holds it.
    fn lock(&self, id: &str, revision: u32, cancel: Option<&Cancel>) -> Result<Lock, Error> {
        fs::create_dir_all(&self.folder).map_err(storage_error)?;
        let path = self.folder.join(format!(".{id}-{revision}.lock"));
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(storage_error)?;
        loop {
            if let Some(cancel) = cancel {
                cancel.check()?;
            }
            match file.try_lock() {
                Ok(()) => return Ok(Lock { _file: file }),
                Err(TryLockError::WouldBlock) => thread::sleep(WAIT),
                Err(TryLockError::Error(e)) => return Err(storage_error(e)),
            }
        }
    }

    /// An installed file with the same content, to copy instead of downloading.
    fn copy_source(&self, content: &Content) -> Result<Option<PathBuf>, Error> {
        for (folder, entry) in self.stored()? {
            if let Some(file) = entry.files().iter().find(|file| file.content.eq(content)) {
                return Ok(Some(folder.join(&file.name)));
            }
        }
        Ok(None)
    }

    fn folder_of(&self, entry: &Entry) -> PathBuf {
        self.folder
            .join(entry.id())
            .join(entry.revision().to_string())
    }

    /// The entry installed in `folder` with all its files of the right size, if one is.
    fn entry_in(&self, folder: &Path) -> Result<Option<Entry>, Error> {
        let Some(json) = if_there(fs::read_to_string(folder.join(ENTRY)))? else {
            return Ok(None);
        };
        let Ok(entry) = Entry::read(&json) else {
            return Ok(None);
        };
        if self.folder_of(&entry) != folder {
            return Ok(None);
        }
        for file in entry.files() {
            let found = if_there(fs::metadata(folder.join(&file.name)))?;
            if found.is_none_or(|found| !found.is_file() || found.len() != file.content.bytes) {
                return Ok(None);
            }
        }
        Ok(Some(entry))
    }
}

fn download(
    client: &Client,
    part: &mut Part<'_>,
    file: &ListedFile,
    cancel: &Cancel,
    mut credit: impl FnMut(u64),
) -> Result<(), Error> {
    let lost = |failure: Failure| {
        failure.into_error(Error::Unreachable {
            file: file.name.clone(),
        })
    };
    let mut from = part.written();
    let mut retried = false;
    loop {
        cancel.check()?;
        let body = client.get(&file.url, from, cancel).map_err(lost)?;
        match body.start(cancel).map_err(lost)? {
            Start::At => {}
            Start::Whole => {
                if from > 0 {
                    part.restart()?;
                }
            }
            Start::PastEnd => {
                if retried || from == 0 {
                    return Err(lost(Failure::Unreachable));
                }
                part.restart()?;
                from = 0;
                retried = true;
                continue;
            }
        }
        while let Some(chunk) = body.next(cancel).map_err(lost)? {
            part.write(&chunk)?;
            credit(part.written());
        }
        if retried && !part.complete() {
            return Err(part.refuse());
        }
        return Ok(());
    }
}

fn copy(
    part: &mut Part<'_>,
    source: &Path,
    cancel: &Cancel,
    mut credit: impl FnMut(u64),
) -> Result<(), Error> {
    let Ok(mut file) = fs::File::open(source) else {
        return Ok(());
    };
    file.seek(SeekFrom::Start(part.written()))
        .map_err(storage_error)?;
    let mut chunk = vec![0; 1 << 16];
    loop {
        cancel.check()?;
        let length = match file.read(&mut chunk) {
            Ok(length) => length,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(storage_error(e)),
        };
        if length == 0 {
            return Ok(());
        }
        part.write(&chunk[..length])?;
        credit(part.written());
    }
}

fn children(folder: &Path) -> Result<Vec<PathBuf>, Error> {
    let Some(entries) = if_there(fs::read_dir(folder))? else {
        return Ok(Vec::new());
    };
    entries
        .map(|entry| Ok(entry.map_err(storage_error)?.path()))
        .collect()
}

/// `None` for what is missing, and for what the store would not have put there, such as the
/// `lost+found` of a disk, which may not be read.
fn if_there<T>(found: io::Result<T>) -> Result<Option<T>, Error> {
    use io::ErrorKind::{InvalidData, IsADirectory, NotADirectory, NotFound, PermissionDenied};
    match found {
        Ok(found) => Ok(Some(found)),
        Err(e)
            if matches!(
                e.kind(),
                InvalidData | IsADirectory | NotADirectory | NotFound | PermissionDenied
            ) =>
        {
            Ok(None)
        }
        Err(e) => Err(storage_error(e)),
    }
}

fn remove_if_there(file: &Path) -> Result<(), Error> {
    match fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(storage_error(e)),
    }
}
