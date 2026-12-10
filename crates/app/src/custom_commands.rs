//! Commands the user adds in `commands.json` next to the settings: a name, a program and its
//! arguments. They list in the command palette and run on the selection.
//!
//! ```json
//! [{ "name": "Open in VS Code", "program": "code", "args": ["{folder}"] }]
//! ```
//! `{files}` stands for each selected item's full path (as separate arguments, nothing when
//! none are selected); `{folder}` for the folder shown.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Prefix of a custom command's palette id, so it can't clash with a built-in one.
pub(crate) const PREFIX: &str = "custom:";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub(crate) struct Custom {
    pub(crate) name: String,
    pub(crate) program: String,
    #[serde(default)]
    pub(crate) args: Vec<String>,
    /// The palette id, set once the file is read.
    #[serde(skip)]
    pub(crate) id: &'static str,
}

/// The commands of `commands.json`, read again whenever the file changes. A missing or broken
/// file means none.
pub(crate) fn all() -> &'static [Custom] {
    type Read = (Option<std::time::SystemTime>, &'static [Custom]);
    static READ: parking_lot::Mutex<Option<Read>> = parking_lot::Mutex::new(None);
    let path = crate::paths::roaming_file("commands.json");
    let stamp = path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok()?.modified().ok());
    let mut read = READ.lock();
    if let Some((seen, list)) = *read
        && seen == stamp
    {
        return list;
    }
    let mut list = path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map_or_else(Vec::new, |text| parse(&text));
    for c in &mut list {
        // Leaked per change of the file: a handful of names.
        c.id = Box::leak(format!("{PREFIX}{}", c.name).into_boxed_str());
    }
    let list: &'static [Custom] = Box::leak(list.into_boxed_slice());
    *read = Some((stamp, list));
    list
}

/// The commands file, made empty first when it isn't there, for the user to fill in.
pub(crate) fn ensure_file() -> Option<PathBuf> {
    let path = crate::paths::roaming_file("commands.json")?;
    if !path.exists() {
        std::fs::write(&path, "[]\n").ok()?;
    }
    Some(path)
}

fn parse(text: &str) -> Vec<Custom> {
    serde_json::from_str::<Vec<Custom>>(text)
        .unwrap_or_default()
        .into_iter()
        .filter(|c| !c.name.trim().is_empty() && !c.program.trim().is_empty())
        .collect()
}

pub(crate) fn find(id: &str) -> Option<&'static Custom> {
    let name = id.strip_prefix(PREFIX)?;
    all().iter().find(|c| c.name == name)
}

/// The arguments with `{files}` and `{folder}` filled in.
pub(crate) fn expand(args: &[String], folder: &Path, files: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for arg in args {
        if arg == "{files}" {
            out.extend(files.iter().map(|f| f.display().to_string()));
        } else {
            out.push(arg.replace("{folder}", &folder.display().to_string()));
        }
    }
    out
}

/// Starts the command in `folder` without waiting for it.
pub(crate) fn run(custom: &Custom, folder: &Path, files: &[PathBuf]) {
    let mut command = std::process::Command::new(&custom.program);
    command
        .args(expand(&custom.args, folder, files))
        .current_dir(folder);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    if let Err(e) = command.spawn() {
        log::warn!("custom command {}: {e}", custom.name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_the_file_and_skips_what_is_unusable() {
        let found = parse(
            r#"[{"name":"A","program":"a.exe","args":["{files}"]},
                {"name":" ","program":"b"},{"name":"C","program":""},{"name":"D","program":"d"}]"#,
        );
        let names: Vec<_> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["A", "D"]);
        assert!(found[1].args.is_empty());
        assert!(parse("not json").is_empty());
    }

    #[test]
    fn files_become_arguments_of_their_own_and_the_folder_fills_in() {
        let args = [
            "-x".to_owned(),
            "{files}".to_owned(),
            "--in={folder}".to_owned(),
        ];
        let files = [PathBuf::from(r"C:\d\a b.txt"), PathBuf::from(r"C:\d\c.txt")];
        assert_eq!(
            expand(&args, Path::new(r"C:\d"), &files),
            ["-x", r"C:\d\a b.txt", r"C:\d\c.txt", r"--in=C:\d"]
        );
        assert_eq!(expand(&args, Path::new(r"C:\d"), &[]), ["-x", r"--in=C:\d"]);
    }
}
