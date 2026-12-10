//! Archives as folders. `C:\data\photos.zip` lists like a folder, and `C:\data\photos.zip\2024\a.jpg`
//! is a file in it, for everything that reads through [`Fs`]: the file list, the path bar, the
//! preview. The archive is only read, never changed, and its entries are not files of the disk,
//! so what needs a real path (opening with another program) asks [`Fs::materialize`] first.
//!
//! zip, 7z and tar (with gz, xz, bzip2 and zstd) are browsed this way; RAR is read by Windows'
//! own reader, which can't serve single files, so it stays a file.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use parking_lot::Mutex;
use rust_i18n::t;

use crate::archive::{ArchiveKind, EntryCap, EntryRead, archive_kind};
use crate::entry::{Entry, EntryKind};
use crate::fs::{ChangeCallback, ChangeEvent, DirIter, Fs, ReadSeek, WatchCallback, WatchEvent};

/// Items of one archive listed at most; a bigger archive shows what fits.
const MAX_ITEMS: usize = 500_000;
/// Files taken out of a tar one at a time before the whole of it is taken out instead.
const TAR_SINGLE_READS: u32 = 2;
/// Archives whose listings are kept.
const KEPT: usize = 8;

/// One path inside an archive: a file, or a folder (made up by the paths below it too).
type Items = BTreeMap<String, Item>;

/// Whether it is a folder, its size and its time.
type Item = (bool, u64, Option<SystemTime>);

struct Contents {
    /// Size and time of the archive file when it was listed: another means list it again.
    stamp: (u64, Option<SystemTime>),
    items: Items,
}

impl Contents {
    /// The names directly in `dir` (`""` is the top), with whether each is a folder and its size.
    fn children(&self, dir: &str) -> Vec<(&str, Item)> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        self.items
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .filter_map(|(k, &item)| {
                let rest = &k[prefix.len()..];
                (!rest.is_empty() && !rest.contains('/')).then_some((rest, item))
            })
            .collect()
    }
}

/// Whether a file of this name is opened as a folder: it is not on a server and is one of the
/// formats this module reads (one inside another archive is taken out to the disk first).
pub fn opens_as_folder(path: &Path) -> bool {
    let named = |p: &Path| {
        p.file_name()
            .and_then(|n| archive_kind(&n.to_string_lossy()))
            .is_some()
    };
    named(path) && !crate::remote::is_remote(path)
}

/// Where a path points into an archive.
struct Inside {
    archive: PathBuf,
    kind: ArchiveKind,
    /// `/`-separated, empty for the archive itself.
    path: String,
}

/// Turns the bytes of a name that is not UTF-8 into text.
pub type Decoder = Arc<dyn Fn(&[u8]) -> String + Send + Sync>;

/// `inner` with the archives in its paths opened as folders.
pub struct ArchiveFs {
    inner: Arc<dyn Fs>,
    /// Reads names that are not UTF-8 (the system code page, by the shell).
    decode: Decoder,
    /// Passwords the user gave for protected archives, for this run only.
    passwords: Mutex<HashMap<PathBuf, String>>,
    kept: Mutex<HashMap<PathBuf, Arc<Contents>>>,
    /// How many files were taken out of each tar one by one.
    taken: Mutex<HashMap<PathBuf, u32>>,
}

impl ArchiveFs {
    /// Opens the archives of `inner`'s paths as folders.
    pub fn new(inner: Arc<dyn Fs>) -> Self {
        Self::with_decoder(
            inner,
            Arc::new(|raw| String::from_utf8_lossy(raw).into_owned()),
        )
    }

    /// [`Self::new`] reading names that are not UTF-8 with `decode`.
    pub fn with_decoder(inner: Arc<dyn Fs>, decode: Decoder) -> Self {
        Self {
            inner,
            decode,
            passwords: Mutex::new(HashMap::new()),
            kept: Mutex::new(HashMap::new()),
            taken: Mutex::new(HashMap::new()),
        }
    }

    /// The whole of `at.archive` taken out to a folder of its own (once), returning that folder.
    fn take_all(
        &self,
        at: &Inside,
        key: u64,
        cancel: &std::sync::atomic::AtomicBool,
        report: &(dyn Fn(u64, u64) + Sync),
    ) -> io::Result<PathBuf> {
        let base = temp_base();
        let all = base.join(format!("{key:016x}-all"));
        if !all.is_dir() {
            // Room first: old extractions go before a new whole archive does.
            clean_dir(
                &base,
                std::time::Duration::from_hours(7 * 24),
                TEMP_LIMIT / 2,
            );
            let part = base.join(format!("{key:016x}-part"));
            let _ = std::fs::remove_dir_all(&part);
            let progress = |p: crate::archive::ExtractProgress| report(p.done, p.total);
            let decode = |raw: &[u8]| (self.decode)(raw);
            crate::archive::extract(
                &at.archive,
                &part,
                at.kind,
                &crate::archive::ExtractOptions {
                    cancel,
                    progress: &progress,
                    decode_legacy: &decode,
                    password: self.password(&at.archive).as_deref(),
                    workers: 1,
                },
            )
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&part);
                failure(&at.archive, e)
            })?;
            std::fs::rename(&part, &all)?;
        }
        Ok(all)
    }

    /// `path` with an archive inside an archive taken out to the disk: `a.zip/b.zip/f` becomes
    /// `f` in a copy of `b.zip`. With `whole`, the inner archive itself is taken out too (to list
    /// it). A path of the disk, or in one archive only, is as it was.
    fn lift<'p>(&self, path: &'p Path, whole: bool) -> io::Result<std::borrow::Cow<'p, Path>> {
        let Some(at) = self.split(path) else {
            return Ok(path.into());
        };
        let parts: Vec<&str> = at.path.split('/').filter(|p| !p.is_empty()).collect();
        for (i, name) in parts.iter().enumerate() {
            if i + 1 == parts.len() && !whole {
                break;
            }
            if archive_kind(name).is_none() {
                continue;
            }
            let prefix = parts[..=i].join("/");
            if self
                .contents(&at)?
                .items
                .get(&prefix)
                .is_none_or(|&(dir, ..)| dir)
            {
                continue;
            }
            let inner = parts[..=i]
                .iter()
                .fold(at.archive.clone(), |p, s| p.join(s));
            let real = self
                .materialize(&inner)?
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let next = parts[i + 1..].iter().fold(real, |p, s| p.join(s));
            return Ok(self.lift(&next, whole)?.into_owned().into());
        }
        Ok(path.into())
    }

    /// The archive file `path` is, or is in; `None` for a path of the disk. Only a part of the
    /// path that is named like an archive and is a file costs a look at the disk.
    fn split(&self, path: &Path) -> Option<Inside> {
        if crate::remote::is_remote(path) {
            return None;
        }
        let comps: Vec<Component<'_>> = path.components().collect();
        let mut seen = PathBuf::new();
        for (i, comp) in comps.iter().enumerate() {
            seen.push(comp);
            let Component::Normal(name) = comp else {
                continue;
            };
            let Some(kind) = archive_kind(&name.to_string_lossy()) else {
                continue;
            };
            if self
                .inner
                .stat(&seen)
                .is_ok_and(|e| matches!(e.kind, EntryKind::File))
            {
                let inside: Vec<_> = comps[i + 1..]
                    .iter()
                    .map(|c| c.as_os_str().to_string_lossy())
                    .collect();
                return Some(Inside {
                    archive: seen,
                    kind,
                    path: inside.join("/"),
                });
            }
        }
        None
    }

    fn contents(&self, at: &Inside) -> io::Result<Arc<Contents>> {
        let meta = std::fs::metadata(&at.archive)?;
        let stamp = (meta.len(), meta.modified().ok());
        let cached = self.kept.lock().get(&at.archive).cloned();
        if let Some(kept) = cached.filter(|k| k.stamp == stamp) {
            return Ok(kept);
        }
        let listing =
            crate::archive::list_path(at.kind, &at.archive, MAX_ITEMS, &|raw| (self.decode)(raw))
                .map_err(|e| io::Error::other(e.to_string()))?;
        let mut items = Items::new();
        for item in listing.items {
            let safe = !item.path.is_empty()
                && !item.path.starts_with('/')
                && item.path.split('/').all(|p| !matches!(p, "" | "." | ".."));
            if !safe {
                continue;
            }
            let mut folder = String::new();
            for part in item.path.split('/').take(item.path.matches('/').count()) {
                if !folder.is_empty() {
                    folder.push('/');
                }
                folder.push_str(part);
                items.entry(folder.clone()).or_insert((true, 0, None));
            }
            items.insert(item.path, (item.is_dir, item.size, item.modified));
        }
        let contents = Arc::new(Contents { stamp, items });
        {
            let mut kept = self.kept.lock();
            if kept.len() >= KEPT {
                kept.clear();
            }
            kept.insert(at.archive.clone(), Arc::clone(&contents));
        }
        Ok(contents)
    }

    fn entry_of(name: &str, (is_dir, size, modified): Item) -> Entry {
        let kind = if is_dir {
            EntryKind::Dir
        } else {
            EntryKind::File
        };
        Entry::new(name, kind, size, modified, 0)
    }

    /// A zip item's archive and its name inside it (empty for the zip itself); `None` when it
    /// isn't in a zip, or is in an archive inside an archive.
    fn zip_place(&self, path: &Path) -> Option<(PathBuf, String)> {
        let at = self.split(path).filter(|at| at.kind == ArchiveKind::Zip)?;
        let parts: Vec<&str> = at.path.split('/').filter(|p| !p.is_empty()).collect();
        let contents = self.contents(&at).ok()?;
        for i in 0..parts.len().saturating_sub(1) {
            let prefix = parts[..=i].join("/");
            if archive_kind(parts[i]).is_some()
                && contents.items.get(&prefix).is_some_and(|&(dir, ..)| !dir)
            {
                return None;
            }
        }
        Some((at.archive, parts.join("/")))
    }

    fn password(&self, archive: &Path) -> Option<String> {
        self.passwords.lock().get(archive).cloned()
    }

    /// Names the taken-out copies of `at.archive` (its size and time are part of it, so a changed
    /// archive is taken out again).
    fn key_of(at: &Inside) -> io::Result<u64> {
        let stamp = std::fs::metadata(&at.archive)?;
        Ok(crate::hash::fnv1a(
            format!(
                "{}|{}|{:?}",
                at.archive.display(),
                stamp.len(),
                stamp.modified().ok()
            )
            .as_bytes(),
        ))
    }

    /// Writes the file at `at` to `sink`.
    fn read_into(&self, at: &Inside, sink: &mut Vec<u8>, cap: EntryCap) -> io::Result<()> {
        // A RAR is read by Windows' libarchive from the file, a whole archive at a time: the file is
        // found in the archive taken out to the disk.
        if at.kind.needs_path() {
            let none = std::sync::atomic::AtomicBool::new(false);
            let all = self.take_all(at, Self::key_of(at)?, &none, &|_, _| {})?;
            let mut file =
                std::fs::File::open(at.path.split('/').fold(all, |p, part| p.join(part)))?;
            match cap {
                EntryCap::Head(n) => io::copy(&mut io::Read::take(&mut file, n), sink)?,
                EntryCap::Whole(n) => {
                    if file.metadata()?.len() > n {
                        return Err(io::Error::other(t!("io.too_large").into_owned()));
                    }
                    io::copy(&mut file, sink)?
                }
                EntryCap::All => io::copy(&mut file, sink)?,
            };
            return Ok(());
        }
        let read = crate::archive::read_entry(
            at.kind,
            &at.archive,
            &at.path,
            self.password(&at.archive).as_deref(),
            &|raw| (self.decode)(raw),
            sink,
            cap,
        )
        .map_err(|e| failure(&at.archive, e))?;
        match read {
            EntryRead::Done => Ok(()),
            EntryRead::TooLarge => Err(io::Error::other(t!("io.too_large").into_owned())),
            EntryRead::Missing => Err(io::Error::from(io::ErrorKind::NotFound)),
        }
    }
}

/// The error of an archive that needs a password (or that the one given did not open): see
/// [`password_needed`].
#[derive(Debug)]
struct PasswordNeeded {
    archive: PathBuf,
    wrong: bool,
}

impl std::fmt::Display for PasswordNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", t!("archive.encrypted"))
    }
}

impl std::error::Error for PasswordNeeded {}

/// The archive and whether a password was tried, when `error` is a protected archive asking for one.
pub fn password_needed(error: &io::Error) -> Option<(PathBuf, bool)> {
    let needed = error.get_ref()?.downcast_ref::<PasswordNeeded>()?;
    Some((needed.archive.clone(), needed.wrong))
}

fn failure(archive: &Path, error: crate::archive::ArchiveError) -> io::Error {
    use crate::archive::ArchiveError;
    let wrong = match error {
        ArchiveError::Encrypted => false,
        ArchiveError::WrongPassword => true,
        other => return io::Error::other(other.to_string()),
    };
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        PasswordNeeded {
            archive: archive.to_path_buf(),
            wrong,
        },
    )
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "not available inside an archive",
    )
}

impl Fs for ArchiveFs {
    fn read_dir(&self, path: &Path) -> io::Result<DirIter> {
        let path = &*self.lift(path, true)?;
        let Some(at) = self.split(path) else {
            return self.inner.read_dir(path);
        };
        let contents = self.contents(&at)?;
        if !at.path.is_empty() && !contents.items.get(&at.path).is_some_and(|&(dir, ..)| dir) {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        let entries: Vec<_> = contents
            .children(&at.path)
            .into_iter()
            .map(|(name, item)| Ok(Self::entry_of(name, item)))
            .collect();
        Ok(Box::new(entries.into_iter()))
    }

    fn stat(&self, path: &Path) -> io::Result<Entry> {
        let path = &*self.lift(path, false)?;
        match self.split(path) {
            // The archive file itself is a file where its folder lists it.
            Some(at) if !at.path.is_empty() => {
                let &item = self
                    .contents(&at)?
                    .items
                    .get(&at.path)
                    .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
                let name = at.path.rsplit('/').next().unwrap_or_default();
                Ok(Self::entry_of(name, item))
            }
            _ => self.inner.stat(path),
        }
    }

    fn listed_name(&self, path: &Path) -> Option<String> {
        match self.split(path) {
            Some(at) if !at.path.is_empty() => None,
            _ => self.inner.listed_name(path),
        }
    }

    /// An archive's folder is relisted when the archive file changes (the folder it is in is
    /// watched, and only changes to the archive count).
    fn watch(&self, path: &Path, on_event: WatchCallback) -> io::Result<Box<dyn Send>> {
        let Some(at) = self.split(path) else {
            return self.inner.watch(path, on_event);
        };
        let archive = at.archive;
        let folder = archive.parent().ok_or_else(unsupported)?.to_path_buf();
        self.inner.watch(
            &folder,
            Box::new(move |event| match event {
                WatchEvent::Rescan => on_event(WatchEvent::Rescan),
                WatchEvent::Changed(paths) => {
                    if paths
                        .iter()
                        .any(|p| p.as_os_str().eq_ignore_ascii_case(archive.as_os_str()))
                    {
                        on_event(WatchEvent::Rescan);
                    }
                }
            }),
        )
    }

    fn watch_tree(&self, path: &Path, on_event: WatchCallback) -> io::Result<Box<dyn Send>> {
        if self.split(path).is_some() {
            return Err(unsupported());
        }
        self.inner.watch_tree(path, on_event)
    }

    fn watch_changes(&self, path: &Path, on_change: ChangeCallback) -> io::Result<Box<dyn Send>> {
        self.watch(
            path,
            Box::new(move |event| on_change(ChangeEvent::from(event))),
        )
    }

    fn read(&self, path: &Path, max_len: u64) -> io::Result<Vec<u8>> {
        let path = &*self.lift(path, false)?;
        match self.split(path) {
            Some(at) if !at.path.is_empty() => {
                let mut bytes = Vec::new();
                self.read_into(&at, &mut bytes, EntryCap::Whole(max_len))?;
                Ok(bytes)
            }
            _ => self.inner.read(path, max_len),
        }
    }

    fn read_head(&self, path: &Path, len: u64) -> io::Result<Vec<u8>> {
        let path = &*self.lift(path, false)?;
        match self.split(path) {
            Some(at) if !at.path.is_empty() => {
                let mut bytes = Vec::new();
                self.read_into(&at, &mut bytes, EntryCap::Head(len))?;
                Ok(bytes)
            }
            _ => self.inner.read_head(path, len),
        }
    }

    fn read_link(&self, path: &Path) -> io::Result<PathBuf> {
        if self.split(path).is_some_and(|at| !at.path.is_empty()) {
            return Err(unsupported());
        }
        self.inner.read_link(path)
    }

    fn open(&self, path: &Path) -> io::Result<Box<dyn ReadSeek>> {
        if self.split(path).is_some_and(|at| !at.path.is_empty()) {
            // 64 MB, as the default for files that aren't read in place.
            let bytes = self.read(path, 64 * 1024 * 1024)?;
            return Ok(Box::new(io::Cursor::new(bytes)));
        }
        self.inner.open(path)
    }

    fn open_sequential(&self, path: &Path) -> io::Result<Box<dyn ReadSeek>> {
        if self.split(path).is_some_and(|at| !at.path.is_empty()) {
            return self.open(path);
        }
        self.inner.open_sequential(path)
    }

    fn scan_sizes(&self, dir: &Path, each: &mut dyn FnMut(crate::fs::SizeItem)) -> io::Result<()> {
        if self.split(dir).is_some() {
            return Err(unsupported());
        }
        self.inner.scan_sizes(dir, each)
    }

    fn set_password(&self, archive: &Path, password: &str) {
        self.passwords
            .lock()
            .insert(archive.to_path_buf(), password.to_owned());
    }

    fn edit_archive(&self, edit: &crate::archive_edit::ArchiveEdit) -> io::Result<bool> {
        use crate::archive_edit::{ArchiveEdit, Change, edit_zip};
        let join = |folder: &str, name: &str| {
            if folder.is_empty() {
                name.to_owned()
            } else {
                format!("{folder}/{name}")
            }
        };
        let plain = |name: &str| !name.is_empty() && !name.contains(['/', '\\']);
        let mut archive: Option<PathBuf> = None;
        let mut place = |path: &Path| {
            let (zip, inner) = self.zip_place(path)?;
            if archive.get_or_insert_with(|| zip.clone()) != &zip {
                return None;
            }
            Some(inner)
        };
        let changes: Vec<Change> = match edit {
            ArchiveEdit::Add { dest, sources } => {
                let Some(folder) = place(dest) else {
                    return Ok(false);
                };
                let mut changes = Vec::new();
                for source in sources {
                    let Some(name) = source.file_name().map(|n| n.to_string_lossy().into_owned())
                    else {
                        return Ok(false);
                    };
                    changes.push(Change::Add {
                        source: source.clone(),
                        inner: join(&folder, &name),
                    });
                }
                changes
            }
            ArchiveEdit::Remove(paths) => {
                let mut changes = Vec::new();
                for path in paths {
                    match place(path) {
                        Some(inner) if !inner.is_empty() => changes.push(Change::Remove(inner)),
                        _ => return Ok(false),
                    }
                }
                changes
            }
            ArchiveEdit::Rename { path, new_name } => match place(path) {
                Some(from) if !from.is_empty() && plain(new_name) => {
                    let parent = from.rsplit_once('/').map_or("", |(parent, _)| parent);
                    let to = join(parent, new_name);
                    vec![Change::Rename { from, to }]
                }
                _ => return Ok(false),
            },
            ArchiveEdit::NewFolder { parent, name } => match place(parent) {
                Some(folder) if plain(name) => vec![Change::NewFolder(join(&folder, name))],
                _ => return Ok(false),
            },
            ArchiveEdit::NewFile { parent, name } => match place(parent) {
                Some(folder) if plain(name) => vec![Change::NewFile(join(&folder, name))],
                _ => return Ok(false),
            },
            ArchiveEdit::RenameMany(items) => {
                let mut changes = Vec::new();
                for (path, new_name) in items {
                    match place(path) {
                        Some(from) if !from.is_empty() && plain(new_name) => {
                            let parent = from.rsplit_once('/').map_or("", |(parent, _)| parent);
                            let to = join(parent, new_name);
                            changes.push(Change::Rename { from, to });
                        }
                        _ => return Ok(false),
                    }
                }
                changes
            }
        };
        let Some(archive) = archive else {
            return Ok(false);
        };
        edit_zip(&archive, &changes)?;
        self.kept.lock().remove(&archive);
        self.taken.lock().remove(&archive);
        Ok(true)
    }

    fn is_read_only(&self, path: &Path, as_folder: bool) -> bool {
        self.split(path)
            .is_some_and(|at| as_folder || !at.path.is_empty())
    }

    fn materialize_with(
        &self,
        path: &Path,
        cancel: &std::sync::atomic::AtomicBool,
        report: &(dyn Fn(u64, u64) + Sync),
    ) -> io::Result<Option<PathBuf>> {
        let path = &*self.lift(path, false)?;
        let Some(at) = self.split(path).filter(|at| !at.path.is_empty()) else {
            return Ok(None);
        };
        let key = Self::key_of(&at)?;
        // A folder: the whole archive is taken out once (reading one folder out of a tar means
        // decoding it all anyway), and the folder is found in it.
        if self
            .contents(&at)?
            .items
            .get(&at.path)
            .is_some_and(|&(dir, ..)| dir)
        {
            let all = self.take_all(&at, key, cancel, report)?;
            let target = at.path.split('/').fold(all, |p, part| p.join(part));
            return if target.is_dir() {
                Ok(Some(target))
            } else {
                Err(io::Error::from(io::ErrorKind::NotFound))
            };
        }
        // A tar can only be read from its start, so a file costs the whole decoding: after a few
        // of them the archive is taken out once and the rest are just files.
        // A RAR is always taken out whole.
        if at.kind.needs_path()
            || matches!(
                at.kind,
                ArchiveKind::Tar
                    | ArchiveKind::TarGz
                    | ArchiveKind::TarXz
                    | ArchiveKind::TarBz2
                    | ArchiveKind::TarZst
            )
        {
            let reads = {
                let mut taken = self.taken.lock();
                let n = taken.entry(at.archive.clone()).or_insert(0);
                *n += 1;
                *n
            };
            if reads > TAR_SINGLE_READS || at.kind.needs_path() {
                let target = at
                    .path
                    .split('/')
                    .fold(self.take_all(&at, key, cancel, report)?, |p, part| {
                        p.join(part)
                    });
                if target.is_file() {
                    return Ok(Some(target));
                }
            }
        }
        let name = at.path.rsplit('/').next().unwrap_or("file");
        let dir = temp_base()
            .join(format!("{key:016x}"))
            .join(at.path.rsplit_once('/').map_or("", |(parent, _)| parent));
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(name);
        // Extracted before and still there (maybe open in a program): used as it is.
        if target.is_file() {
            return Ok(Some(target));
        }
        let mut file = std::fs::File::create(&target)?;
        let read = crate::archive::read_entry(
            at.kind,
            &at.archive,
            &at.path,
            self.password(&at.archive).as_deref(),
            &|raw| (self.decode)(raw),
            &mut file,
            EntryCap::All,
        )
        .map_err(|e| failure(&at.archive, e));
        drop(file);
        match read {
            Ok(EntryRead::Done) => Ok(Some(target)),
            Ok(_) => {
                let _ = std::fs::remove_file(&target);
                Err(io::Error::from(io::ErrorKind::NotFound))
            }
            Err(e) => {
                let _ = std::fs::remove_file(&target);
                Err(e)
            }
        }
    }
}

/// What taken-out files may add up to before the oldest go (at startup and before an archive is
/// taken out whole, which leaves half of it free).
pub const TEMP_LIMIT: u64 = 5 << 30;

/// Where files and folders taken out of archives are kept ([`Fs::materialize`]).
fn temp_base() -> PathBuf {
    std::env::temp_dir().join("RoyExplorer-archives")
}

/// Deletes what was taken out of archives more than `older_than` ago, then the oldest of the rest
/// until what is left fits in `max_bytes`. One still open in a program can't be deleted and stays
/// for next time. Background thread, at startup.
pub fn clean_temp(older_than: std::time::Duration, max_bytes: u64) {
    clean_dir(&temp_base(), older_than, max_bytes);
}

fn dir_bytes(path: &Path) -> u64 {
    let Ok(read) = std::fs::read_dir(path) else {
        return std::fs::metadata(path).map_or(0, |m| m.len());
    };
    read.filter_map(Result::ok)
        .map(|e| dir_bytes(&e.path()))
        .sum()
}

fn clean_dir(base: &Path, older_than: std::time::Duration, max_bytes: u64) {
    let Ok(read) = std::fs::read_dir(base) else {
        return;
    };
    let mut kept = Vec::new();
    for entry in read.filter_map(Result::ok) {
        let modified = entry.metadata().and_then(|m| m.modified()).ok();
        let old = modified
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > older_than);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        } else {
            kept.push((modified, entry.path()));
        }
    }
    let mut kept: Vec<_> = kept
        .into_iter()
        .map(|(time, path)| (time, dir_bytes(&path), path))
        .collect();
    let mut total: u64 = kept.iter().map(|k| k.1).sum();
    kept.sort_by_key(|k| k.0);
    for (_, bytes, path) in kept {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_dir_all(&path).is_ok() {
            total -= bytes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::RealFs;

    fn names(fs: &ArchiveFs, path: &Path) -> Vec<String> {
        fs.read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().name.to_string())
            .collect()
    }

    #[test]
    fn an_archive_lists_reads_and_materializes_like_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            (
                "a.tar.xz",
                &include_bytes!("archive/fixtures/hello.tar.xz")[..],
            ),
            (
                "b.tar.bz2",
                &include_bytes!("archive/fixtures/hello.tar.bz2")[..],
            ),
            (
                "c.tar.zst",
                &include_bytes!("archive/fixtures/hello.tar.zst")[..],
            ),
        ] {
            std::fs::write(dir.path().join(name), bytes).unwrap();
            let fs = ArchiveFs::new(Arc::new(RealFs));
            let archive = dir.path().join(name);
            assert_eq!(names(&fs, &archive), ["dir"], "{name}");
            let folder = archive.join("dir");
            assert_eq!(names(&fs, &folder), ["greeting.txt"], "{name}");
            assert!(fs.stat(&folder).unwrap().is_dir_like());
            let file = folder.join("greeting.txt");
            let entry = fs.stat(&file).unwrap();
            assert!(!entry.is_dir_like());
            assert_eq!(entry.size, 14);
            assert_eq!(fs.read(&file, 1000).unwrap(), b"hello from xz\n");
            assert_eq!(fs.read_head(&file, 5).unwrap(), b"hello");
            assert!(fs.read(&file, 3).is_err());
            // Nothing can be put in, renamed or deleted inside an archive; the archive file itself
            // can be deleted or renamed like any file, and a copy next to it is fine.
            assert!(fs.is_read_only(&archive, true) && fs.is_read_only(&folder, true));
            assert!(!fs.is_read_only(&archive, false) && fs.is_read_only(&file, false));
            assert!(!fs.is_read_only(dir.path(), true));
            assert!(fs.read_dir(&archive.join("nothing")).is_err());
            let real = fs.materialize(&file).unwrap().unwrap();
            assert_eq!(std::fs::read(real).unwrap(), b"hello from xz\n");
            // The archive stays a file where its folder lists it, and ordinary paths are untouched.
            assert!(!fs.stat(&archive).unwrap().is_dir_like());
            // A folder comes out with what is in it.
            let out = fs.materialize(&folder).unwrap().unwrap();
            assert_eq!(
                std::fs::read(out.join("greeting.txt")).unwrap(),
                b"hello from xz
"
            );
            assert!(fs.materialize(&archive).unwrap().is_none());
            assert!(names(&fs, dir.path()).contains(&name.to_owned()));
        }
    }

    #[test]
    fn old_extractions_are_cleaned_and_new_ones_stay() {
        let base = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(base.path().join("one/sub")).unwrap();
        std::fs::write(base.path().join("one/sub/a.txt"), b"x").unwrap();
        // Nothing is older than a day yet.
        clean_dir(base.path(), std::time::Duration::from_hours(24), u64::MAX);
        assert!(base.path().join("one/sub/a.txt").exists());
        // Everything is older than nothing.
        std::thread::sleep(std::time::Duration::from_millis(20));
        clean_dir(base.path(), std::time::Duration::ZERO, u64::MAX);
        assert!(!base.path().join("one").exists());
    }

    #[test]
    fn the_oldest_extractions_go_first_when_over_the_size_limit() {
        let base = tempfile::tempdir().unwrap();
        for name in ["old", "new"] {
            std::fs::create_dir_all(base.path().join(name)).unwrap();
            std::fs::write(base.path().join(name).join("f"), [0u8; 100]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        clean_dir(base.path(), std::time::Duration::from_hours(24), 150);
        assert!(!base.path().join("old").exists());
        assert!(base.path().join("new").exists());
    }

    #[test]
    fn an_archive_folder_is_told_when_its_archive_changes() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.tar.xz");
        std::fs::write(&archive, include_bytes!("archive/fixtures/hello.tar.xz")).unwrap();
        let fs = ArchiveFs::new(Arc::new(RealFs));
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = parking_lot::Mutex::new(tx);
        let _watch = fs
            .watch(
                &archive.join("dir"),
                Box::new(move |e| {
                    let _ = tx.lock().send(matches!(e, WatchEvent::Rescan));
                }),
            )
            .unwrap();
        std::fs::write(dir.path().join("other.txt"), b"x").unwrap();
        std::fs::write(&archive, include_bytes!("archive/fixtures/hello.tar.bz2")).unwrap();
        assert!(
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap(),
            "the archive changed"
        );
    }

    #[test]
    fn a_tar_is_taken_out_whole_after_a_few_single_files() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("many.tar.xz");
        std::fs::write(&archive, include_bytes!("archive/fixtures/hello.tar.xz")).unwrap();
        let fs = ArchiveFs::new(Arc::new(RealFs));
        let file = archive.join("dir").join("greeting.txt");
        let paths: Vec<_> = (0..=TAR_SINGLE_READS)
            .map(|_| fs.materialize(&file).unwrap().unwrap())
            .collect();
        assert!(!paths[0].to_string_lossy().contains("-all"));
        let last = paths.last().unwrap();
        assert!(last.to_string_lossy().contains("-all"), "{last:?}");
        assert_eq!(std::fs::read(last).unwrap(), b"hello from xz\n");
    }

    #[test]
    fn a_protected_entry_asks_for_a_password() {
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"secret").unwrap();
        zip.finish().unwrap();
        // Set the "encrypted" flag in the local and central headers.
        let mut bytes = std::fs::read(&path).unwrap();
        for (signature, flags_at) in [(0x0403_4b50_u32, 6), (0x0201_4b50, 8)] {
            let sig = signature.to_le_bytes();
            let at = bytes.windows(4).position(|w| w == sig).unwrap();
            bytes[at + flags_at] |= 1;
        }
        std::fs::write(&path, bytes).unwrap();
        let fs = ArchiveFs::new(Arc::new(RealFs));
        let file = path.join("a.txt");
        let error = fs.read(&file, 100).unwrap_err();
        assert_eq!(password_needed(&error), Some((path.clone(), false)));
        // A password that doesn't open it asks again, saying so.
        fs.set_password(&path, "nope");
        let error = fs.read(&file, 100).unwrap_err();
        assert_eq!(password_needed(&error), Some((path, true)));
    }

    #[test]
    fn an_archive_inside_an_archive_opens_as_a_folder() {
        use std::io::Write as _;
        let zip_of = |name: &str, bytes: &[u8]| {
            let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
            zip.finish().unwrap().into_inner()
        };
        let inner = zip_of("deep/f.txt", b"nested");
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("outer.zip");
        std::fs::write(&outer, zip_of("inner.zip", &inner)).unwrap();
        let fs = ArchiveFs::new(Arc::new(RealFs));
        let inner_path = outer.join("inner.zip");
        assert!(opens_as_folder(&inner_path));
        // Listed as a file in its archive, and as a folder once opened.
        assert!(!fs.stat(&inner_path).unwrap().is_dir_like());
        assert_eq!(names(&fs, &inner_path), ["deep"]);
        let file = inner_path.join("deep").join("f.txt");
        assert_eq!(fs.read(&file, 100).unwrap(), b"nested");
        assert!(fs.materialize(&file).unwrap().is_some_and(|p| p.is_file()));
        assert!(fs.is_read_only(&file, false));
    }

    /// A RAR5 archive holding one stored file, made by hand (there is no RAR writer to use).
    fn rar5_with(name: &str, data: &[u8]) -> Vec<u8> {
        fn vint(mut n: u64) -> Vec<u8> {
            let mut out = Vec::new();
            loop {
                let low = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(low);
                    return out;
                }
                out.push(low | 0x80);
            }
        }
        // A block: CRC32 of everything after it, then its size, then that body.
        fn block(body: &[u8]) -> Vec<u8> {
            let mut after = vint(body.len() as u64);
            after.extend_from_slice(body);
            let mut out = crc32fast::hash(&after).to_le_bytes().to_vec();
            out.extend(after);
            out
        }
        let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
        out.extend(block(&[1, 0, 0])); // main header: type 1, no flags, no archive flags
        let mut file = vec![2, 0x02]; // type 2, flags: data follows
        file.extend(vint(data.len() as u64));
        file.extend(vint(0x04)); // file flags: has a data CRC32
        file.extend(vint(data.len() as u64));
        file.extend(vint(0x20)); // attributes
        file.extend(crc32fast::hash(data).to_le_bytes());
        file.extend(vint(0)); // compression: stored
        file.extend(vint(0)); // host OS
        file.extend(vint(name.len() as u64));
        file.extend(name.as_bytes());
        out.extend(block(&file));
        out.extend_from_slice(data);
        out.extend(block(&[5, 0, 0])); // end of archive
        out
    }

    #[test]
    fn a_rar_opens_as_a_folder_and_its_files_read() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.rar");
        std::fs::write(&archive, rar5_with("note.txt", b"in a rar")).unwrap();
        assert!(opens_as_folder(&archive));
        let fs = ArchiveFs::new(Arc::new(RealFs));
        // Windows' libarchive (11 23H2+) or a tar.exe that reads RAR is needed: skipped without.
        if fs.read_dir(&archive).is_err() {
            return;
        }
        let file = archive.join("note.txt");
        assert_eq!(fs.read(&file, 100).unwrap(), b"in a rar");
        assert_eq!(fs.read_head(&file, 2).unwrap(), b"in");
        assert!(fs.materialize(&file).unwrap().is_some_and(|p| p.is_file()));
    }

    #[test]
    fn a_zip_takes_changes_and_other_archives_do_not() {
        use crate::archive_edit::ArchiveEdit;
        use std::io::Write as _;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        zip.start_file("old.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"old").unwrap();
        zip.finish().unwrap();
        let new = dir.path().join("new.txt");
        std::fs::write(&new, b"new").unwrap();
        let fs = ArchiveFs::new(Arc::new(RealFs));
        // Listed first, so a stale listing would show.
        assert_eq!(names(&fs, &archive), ["old.txt"]);
        assert!(
            fs.edit_archive(&ArchiveEdit::Add {
                dest: archive.clone(),
                sources: vec![new],
            })
            .unwrap()
        );
        assert_eq!(fs.read(&archive.join("new.txt"), 100).unwrap(), b"new");
        assert!(
            fs.edit_archive(&ArchiveEdit::Rename {
                path: archive.join("old.txt"),
                new_name: "older.txt".into(),
            })
            .unwrap()
        );
        assert!(
            fs.edit_archive(&ArchiveEdit::Remove(vec![archive.join("new.txt")]))
                .unwrap()
        );
        assert_eq!(names(&fs, &archive), ["older.txt"]);
        // Several renames in one write, even a swap; and an empty file.
        assert!(
            fs.edit_archive(&ArchiveEdit::NewFile {
                parent: archive.clone(),
                name: "b.txt".into(),
            })
            .unwrap()
        );
        assert!(
            fs.edit_archive(&ArchiveEdit::RenameMany(vec![
                (archive.join("older.txt"), "b.txt".into()),
                (archive.join("b.txt"), "older.txt".into()),
            ]))
            .unwrap()
        );
        assert_eq!(fs.read(&archive.join("b.txt"), 100).unwrap(), b"old");
        assert_eq!(fs.read(&archive.join("older.txt"), 100).unwrap(), b"");
        // A plain folder is not an archive; a tar is read-only.
        let plain = ArchiveEdit::NewFolder {
            parent: dir.path().to_path_buf(),
            name: "x".into(),
        };
        assert!(!fs.edit_archive(&plain).unwrap());
        let tar = dir.path().join("a.tar.xz");
        std::fs::write(&tar, include_bytes!("archive/fixtures/hello.tar.xz")).unwrap();
        assert!(
            !fs.edit_archive(&ArchiveEdit::Remove(vec![tar.join("dir")]))
                .unwrap()
        );
    }
}
