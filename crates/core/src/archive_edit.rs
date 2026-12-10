//! Changing a zip file: adding files and folders, deleting and renaming what is in it, making a
//! folder. A zip can't be changed in place, so a new one is written beside it (what stays is
//! copied as it is, without being unpacked and packed again) and put in the old one's place.

use std::fs::File;
use std::io::{self, BufReader, BufWriter};
use std::path::{Path, PathBuf};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// One change to the inside of a zip. Names are paths inside it, `/`-separated.
pub enum Change {
    /// `source` (a file, or a folder with everything in it) becomes `inner`.
    Add {
        /// The file or folder on the disk.
        source: PathBuf,
        /// Its name in the zip.
        inner: String,
    },
    /// `inner` goes, with what is in it when it is a folder.
    Remove(String),
    /// `from` and what is in it take the name `to`.
    Rename {
        /// The old name.
        from: String,
        /// The new name.
        to: String,
    },
    /// An empty folder `inner`.
    NewFolder(String),
    /// An empty file `inner`.
    NewFile(String),
}

fn under(name: &str, folder: &str) -> bool {
    name == folder
        || name
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The files and folders `source` is, named from `inner`: `(name, file on the disk, None for a
/// folder)`.
fn expand(source: &Path, inner: &str, out: &mut Vec<(String, Option<PathBuf>)>) -> io::Result<()> {
    if source.metadata()?.is_dir() {
        out.push((inner.to_owned(), None));
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            expand(&entry.path(), &format!("{inner}/{name}"), out)?;
        }
    } else {
        out.push((inner.to_owned(), Some(source.to_path_buf())));
    }
    Ok(())
}

/// Applies `changes` to the zip at `archive`. On any error the zip is left as it was.
pub fn edit_zip(archive: &Path, changes: &[Change]) -> io::Result<()> {
    let mut added: Vec<(String, Option<PathBuf>)> = Vec::new();
    for change in changes {
        match change {
            Change::Add { source, inner } => expand(source, inner.trim_matches('/'), &mut added)?,
            Change::NewFolder(inner) => added.push((inner.trim_matches('/').to_owned(), None)),
            // shortcut: an empty path stands for an empty file; a real source is never empty.
            Change::NewFile(inner) => {
                added.push((inner.trim_matches('/').to_owned(), Some(PathBuf::new())));
            }
            _ => {}
        }
    }
    let mut old =
        ZipArchive::new(BufReader::new(File::open(archive)?)).map_err(io::Error::other)?;
    let name = archive
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let temp = archive.with_file_name(format!(".{name}.royexplorer-tmp"));
    let written = write_new(&mut old, &temp, changes, &added);
    drop(old);
    if let Err(error) = written.and_then(|()| std::fs::rename(&temp, archive)) {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

fn write_new(
    old: &mut ZipArchive<BufReader<File>>,
    temp: &Path,
    changes: &[Change],
    added: &[(String, Option<PathBuf>)],
) -> io::Result<()> {
    let mut zip = ZipWriter::new(BufWriter::new(File::create(temp)?));
    let zip_err = io::Error::other;
    for i in 0..old.len() {
        let entry = old.by_index_raw(i).map_err(zip_err)?;
        let is_dir = entry.is_dir();
        let mut name = String::from_utf8_lossy(entry.name_raw())
            .trim_end_matches('/')
            .to_owned();
        if changes
            .iter()
            .any(|c| matches!(c, Change::Remove(r) if under(&name, r.trim_matches('/'))))
        {
            continue;
        }
        let mut renamed = false;
        for change in changes {
            if let Change::Rename { from, to } = change {
                let from = from.trim_matches('/');
                if under(&name, from) {
                    name = format!("{}{}", to.trim_matches('/'), &name[from.len()..]);
                    renamed = true;
                    break;
                }
            }
        }
        // What is added takes the place of what has its name.
        if added.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let stored = if is_dir { format!("{name}/") } else { name };
        if renamed {
            zip.raw_copy_file_rename(entry, stored).map_err(zip_err)?;
        } else {
            zip.raw_copy_file(entry).map_err(zip_err)?;
        }
    }
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, file) in added {
        match file {
            None => zip
                .add_directory(format!("{name}/"), options)
                .map_err(zip_err)?,
            Some(path) => {
                zip.start_file(name, options).map_err(zip_err)?;
                if path.as_os_str().is_empty() {
                    continue;
                }
                io::copy(&mut BufReader::new(File::open(path)?), &mut zip)?;
            }
        }
    }
    zip.finish().map_err(zip_err)?;
    Ok(())
}

/// What a file operation asks of an archive, for [`crate::Fs::edit_archive`]: paths as the
/// archive's file system names them (the zip file, then what is inside it).
pub enum ArchiveEdit {
    /// Copy `sources` (files and folders of the disk) into the folder `dest`.
    Add {
        /// The folder they go into.
        dest: PathBuf,
        /// What is copied.
        sources: Vec<PathBuf>,
    },
    /// Delete these items.
    Remove(Vec<PathBuf>),
    /// Give `path` the name `new_name`.
    Rename {
        /// The item.
        path: PathBuf,
        /// Its new name (no folders).
        new_name: String,
    },
    /// Give each item its new name, all in one write.
    RenameMany(Vec<(PathBuf, String)>),
    /// Make the empty file `name` in `parent`.
    NewFile {
        /// The folder it goes in.
        parent: PathBuf,
        /// Its name.
        name: String,
    },
    /// Make the folder `name` in `parent`.
    NewFolder {
        /// The folder it goes in.
        parent: PathBuf,
        /// Its name.
        name: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    fn make(path: &Path, files: &[(&str, &[u8])]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, data) in files {
            if name.ends_with('/') {
                zip.add_directory(*name, SimpleFileOptions::default())
                    .unwrap();
            } else {
                zip.start_file(*name, SimpleFileOptions::default()).unwrap();
                zip.write_all(data).unwrap();
            }
        }
        zip.finish().unwrap();
    }

    fn names(path: &Path) -> Vec<String> {
        let mut zip = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut names: Vec<_> = (0..zip.len())
            .map(|i| String::from_utf8_lossy(zip.by_index_raw(i).unwrap().name_raw()).into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_zip_gets_files_loses_some_and_renames_others() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        make(
            &archive,
            &[
                ("keep.txt", b"k"),
                ("old/", b""),
                ("old/x.txt", b"x"),
                ("gone.txt", b"g"),
            ],
        );
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("sub/n.txt"), b"new").unwrap();
        std::fs::write(dir.path().join("keep.txt"), b"replaced").unwrap();
        edit_zip(
            &archive,
            &[
                Change::Add {
                    source: src,
                    inner: "src".into(),
                },
                Change::Add {
                    source: dir.path().join("keep.txt"),
                    inner: "keep.txt".into(),
                },
                Change::Remove("gone.txt".into()),
                Change::Rename {
                    from: "old".into(),
                    to: "older".into(),
                },
                Change::NewFolder("empty".into()),
            ],
        )
        .unwrap();
        assert_eq!(
            names(&archive),
            [
                "empty/",
                "keep.txt",
                "older/",
                "older/x.txt",
                "src/",
                "src/sub/",
                "src/sub/n.txt"
            ]
        );
        let mut zip = ZipArchive::new(File::open(&archive).unwrap()).unwrap();
        let mut text = String::new();
        zip.by_name("keep.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "replaced");
        text.clear();
        zip.by_name("older/x.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "x");
        // No temporary file is left.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    #[test]
    fn a_failed_edit_leaves_the_zip_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        make(&archive, &[("a.txt", b"a")]);
        let before = std::fs::read(&archive).unwrap();
        let missing = Change::Add {
            source: dir.path().join("nope"),
            inner: "n".into(),
        };
        assert!(edit_zip(&archive, &[missing]).is_err());
        assert_eq!(std::fs::read(&archive).unwrap(), before);
    }
}
