//! A saved search (`.search-ms`) opens on the folder it searches: Windows' file is XML with the
//! folders in `<include path="…"/>`. The query isn't carried over (RoyExplorer's search box has its
//! own syntax), so the folder opens as it is.

use std::path::{Path, PathBuf};

/// Whether `path` is a saved search.
pub(crate) fn is_saved_search(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("search-ms"))
}

/// The first folder of a saved search's scope that exists on this PC.
pub(crate) fn scope_of(path: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(path).ok()?;
    folders(&text).into_iter().find(|f| f.is_dir())
}

/// The full paths in the `<include path="…"/>` elements of `xml`.
fn folders(xml: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(at) = rest.find("<include") {
        rest = &rest[at + "<include".len()..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        let Some(from) = tag.find("path=\"") else {
            continue;
        };
        let value = &tag[from + "path=\"".len()..];
        let Some(end) = value.find('"') else {
            continue;
        };
        let path = PathBuf::from(unescape(&value[..end]));
        if path.is_absolute() {
            out.push(path);
        }
    }
    out
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scope_is_the_included_folders() {
        let xml = r#"<persistedQuery><query><scope><include path="C:\Tom &amp; Jerry" attributes="x"/>
            <include path="knownfolder:{1}"/><include path="D:\data"/></scope></query></persistedQuery>"#;
        assert_eq!(
            folders(xml),
            [PathBuf::from(r"C:\Tom & Jerry"), PathBuf::from(r"D:\data")]
        );
        assert!(is_saved_search(Path::new(r"C:\x\Recent.SEARCH-MS")));
        assert!(!is_saved_search(Path::new(r"C:\x\a.txt")));
    }
}
