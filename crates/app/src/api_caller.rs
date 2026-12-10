//! Who sent an integration API request, for the "programs" CLIENTS.lock().clone()ist under "Let scripts and AI tools
//! change files" (the `api_clients` setting): empty lets any program through; a list lets only
//! those programs start commands that change files.
//!
//! The program is the one Windows says is on the other end (the process owning the sending window,
//! or the one on the pipe), not a name the request claims. `royexplorer.exe --api` and `--mcp` are only
//! the messenger: for those the program is whoever started them. This tells programs apart; it
//! doesn't stop a program that means harm, which can run as another one.

use parking_lot::Mutex;
use std::cell::Cell;

static CLIENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    /// The process that sent the request this thread is answering.
    static CALLER: Cell<Option<u32>> = const { Cell::new(None) };
}

/// A program as the list spells it: lower case, no `.exe`.
fn normalize(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

/// The programs in the setting's text (separated by commas, semicolons or spaces).
fn parse(text: &str) -> Vec<String> {
    text.split([',', ';', ' ', '\n'])
        .map(normalize)
        .filter(|name| !name.is_empty())
        .collect()
}

/// Whether `caller` may change files given the list: an empty list lets everyone; with one, an
/// unknown program doesn't pass.
fn permitted(list: &[String], caller: Option<&str>) -> bool {
    list.is_empty() || caller.is_some_and(|name| list.contains(&normalize(name)))
}

/// The setting changed (the API answers on threads that can't read it).
pub(crate) fn set_clients(text: &str) {
    *CLIENTS.lock() = parse(text);
}

/// The request this thread answers next comes from process `pid` (`None`: not known).
pub(crate) fn set_caller(pid: Option<u32>) {
    CALLER.set(pid);
}

/// `Err(program)` when the sender isn't one the user listed (`"?"` when it can't be told).
pub(crate) fn check() -> Result<(), String> {
    let list = CLIENTS.lock().clone();
    if list.is_empty() {
        return Ok(());
    }
    let name = CALLER.get().and_then(program_of);
    if permitted(&list, name.as_deref()) {
        Ok(())
    } else {
        Err(name.unwrap_or_else(|| "?".to_owned()))
    }
}

/// The program process `pid` runs, or the one that started it when that is RoyExplorer itself.
#[cfg(windows)]
fn program_of(pid: u32) -> Option<String> {
    let exe = crate::platform::sys::process_exe(pid)?;
    let own = std::env::current_exe().ok();
    let exe = if own.is_some_and(|own| crate::instance::same_file(&own, &exe)) {
        crate::platform::sys::process_exe(crate::platform::sys::parent_pid(pid)?)?
    } else {
        exe
    };
    Some(normalize(&exe.file_stem()?.to_string_lossy()))
}

#[cfg(not(windows))]
fn program_of(_pid: u32) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_lets_everyone_and_a_list_only_its_programs() {
        assert!(permitted(&[], None));
        let list = parse("Claude.exe, python;  Code");
        assert_eq!(list, ["claude", "python", "code"]);
        assert!(permitted(&list, Some("claude")));
        assert!(permitted(&list, Some("CLAUDE.EXE")));
        assert!(!permitted(&list, Some("powershell")));
        assert!(!permitted(&list, None));
    }
}
