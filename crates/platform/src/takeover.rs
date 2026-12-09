//! "Open folders in RoyExplorer": what the system's file manager would have shown, handed to RoyExplorer
//! (Windows: `windows/takeover.rs` and the app's folder handler).

use royexplorer_core::takeover::Target;

/// A folder to show in RoyExplorer.
pub struct OpenRequest {
    /// The folder, the Recycle Bin or Home.
    pub target: Target,
    /// File names to select (items directly in the folder).
    pub select: Vec<String>,
    /// Thread of the Explorer window being replaced; it owns the foreground until it goes.
    pub explorer_thread: u32,
    /// From the early path (#285): File Explorer's launcher was ended, no window to replace. The
    /// tab it opens is marked, and a File Explorer window on the same target that comes anyway
    /// (the launcher had handed it over already) shows in that tab while it still shows it.
    pub early: bool,
    /// From the early path, on the network: nobody looked whether the folder is there. RoyExplorer checks
    /// it off the UI thread first, answers `false` when it is not a folder it can list (File
    /// Explorer then gets it back), and opens nothing once `reply` is no longer awaited (no answer
    /// in time: File Explorer has it already).
    pub unchecked: bool,
    /// Answered `true` once RoyExplorer has a window for it; Explorer's window is closed only then.
    pub reply: flume::Sender<bool>,
}
