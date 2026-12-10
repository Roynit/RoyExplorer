# Could RoyExplorer replace File Explorer completely?

Short answer: as the program you browse and manage files in, nearly; as everything `explorer.exe`
does, no, and not by design. This page sorts the difference. It was written from
[features](features.md), [system changes](system-changes.md) and what Windows is known to do; the
rows marked **check** are things nobody has tried against RoyExplorer yet, not known gaps.

## What `explorer.exe` is

It is three programs in one process: the file manager windows, the shell (desktop icons, taskbar,
Start, tray, notification centre), and the host of the shell's folders and menus that every other
program calls (Open and Save dialogs, "Show in folder", shell extensions). RoyExplorer is the first.
Replacing the shell means replacing the Windows desktop, which breaks updates, sign-in and
security features, so it is out of scope. The rest of this page is about the file manager and the
parts of the third that can be reached.

## Covered

Browsing with tabs, split panes and four views; copy, move, delete, undo and rename; preview and
Quick Look; search of the whole computer; Properties; the full Windows context menu; Home with
favorites and recent files; network shares, SFTP and WebDAV; OneDrive status; archives (zip, 7z,
tar.gz/xz/bz2/zst, RAR; zip files can also be changed from their folder); phones over USB (copy in, make folders, rename, delete); opening folders that other programs ask
File Explorer to show; Win+E; accessibility through UI Automation; scripting through the API and MCP.

## Gaps, by how much it costs to close them

### Feasible, worth doing

| Gap | Why it matters | Notes |
| --- | --- | --- |
| ~~Open a zip or 7z as a folder~~ Done: browsing, previews, opening and copying out; zip also takes files, deletes, renames and new folders (the zip is written again). 7z, tar and RAR stay read-only | File Explorer treats a zip as a folder | `ArchiveFs` (core) serves archives as folders; `archive_edit` rewrites a zip; copy out needs the files extracted first (`Fs::materialize`) |
| ~~Write to phones~~ Done: copy in, make folders, rename in place, delete for good | | Written to the WPD API, not yet tried on a real phone |
| ~~Elevation when a copy, move or delete into a protected folder is refused~~ Already there ("Continue as administrator", `explorer/elevate.rs`): it asks on the operation's own card, never by itself | | Not tried against the real permission prompt in this review |
| ~~`.search-ms` saved searches~~ Done: opens the folder searched, with the words of the query (dates and kinds are dropped); `search-ms:` links still go to Windows | Programs and old shortcuts use them | |
| Folder views File Explorer has that RoyExplorer may lack: List, Tiles, Content | Habit | **check** against Details and icons |
| "New" menu templates (`ShellNew`), Send to, Open with | Daily use | **check**; the Windows menu covers them under "More options" |
| ~~BitLocker, Share, Print, Burn and "Map network drive"~~ Done: buttons on the selection bar (drawn only for what they fit) and on Home | | They call Windows' own verbs and dialogs |

### Hard

| Gap | Why it is hard |
| --- | --- |
| Open and Save dialogs of other programs | Windows draws them. Launchers reach them only by watching the dialog and typing a path into it (the `open` API already serves that); replacing them means hooking every program |
| Control Panel, Libraries and other virtual shell folders | They are not folders on disk; each needs the shell's own item objects. RoyExplorer can open them through Windows, not list them itself |
| Drag and drop of shell items that are not files (printers, network places) | Needs the shell data objects, not paths |
| Windows' Security, Previous versions and Sharing tabs of Properties | Windows' own window is one click away from RoyExplorer's; rebuilding the ACL editor is a lot of work for little gain |

### Out of scope

The desktop and its icons, the taskbar, Start, the tray and the notification centre, and anything
that needs RoyExplorer to be the registered shell. RoyExplorer will keep running beside `explorer.exe`,
not instead of it: turning "Open folders in RoyExplorer" on takes over folder windows only, and
uninstalling it puts everything back ([what it changes](system-changes.md)).

## Suggested order

1. Check the **check** rows against a real machine, so the table above becomes facts.
2. Try archive writes, phone writes and saved searches on a real machine (they are done, but only tested against fakes).

Nothing here needs the shell replaced.
