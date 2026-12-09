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
tar.gz/xz/bz2/zst, RAR); phones over USB (read-only); opening folders that other programs ask
File Explorer to show; Win+E; accessibility through UI Automation; scripting through the API and MCP.

## Gaps, by how much it costs to close them

### Feasible, worth doing

| Gap | Why it matters | Notes |
| --- | --- | --- |
| ~~Open a zip or 7z as a folder~~ Done for browsing, previewing and opening files; still missing: copy and drag out of it, and writing into it | File Explorer treats a zip as a folder | `ArchiveFs` (core) serves archives as read-only folders; copy out needs the files extracted first (`Fs::materialize`) |
| Write to phones (copy to a device, delete) | Today read-only | Same device API as reading; needs the confirmations of any delete |
| Elevation when a copy, move or delete into a protected folder is refused | File Explorer asks for administrator rights and carries on | **check** how RoyExplorer reports it today; a helper process is the usual route |
| `.search-ms` saved searches and `search-ms:` links | Programs and old shortcuts use them | Read the saved query, run it with RoyExplorer's own search |
| Folder views File Explorer has that RoyExplorer may lack: List, Tiles, Content | Habit | **check** against Details and icons |
| "New" menu templates (`ShellNew`), Send to, Open with | Daily use | **check**; the Windows menu covers them under "More options" |
| BitLocker, Share, Print, Burn and "Map network drive" entries | Parity of the toolbar and drive menus | Several are shell verbs RoyExplorer can call |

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
2. Zip as a folder: the largest everyday difference left.
3. Elevation for protected folders: the one that stops work instead of slowing it.
4. Phone writes and saved searches after that.

Nothing here needs the shell replaced.
