# What RoyExplorer changes on your system

Nothing unless you ask. This page lists what each choice changes and how it is undone.

## Files and shortcuts

- Settings live in `%APPDATA%\RoyExplorer`; the search index, the log and downloaded updates in
  `%LOCALAPPDATA%\RoyExplorer`.
- "Start when I sign in to Windows" is a shortcut in your Startup folder, and "Show RoyExplorer in the Start
  menu" one in your Start menu folder.
- Passwords for SFTP and WebDAV locations go to Windows Credential Manager, and only when you tick
  "Remember".

## The installer

The installer, if you use it, adds the uninstall entry Windows lists in Settings › Apps, for your
account, or for all users when you install it there. Only an all-users install asks for administrator
approval; it also writes the COM class described below.

## The search service

Settings › Search › Live updates installs a small Windows service, with administrator approval. It
reads only the file system's change journal and master file table, never file contents, and never
reports names inside other users' profile folders. Windows keeps it under
`HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\RoyExplorerIndex`. You can remove it from the same
place.

## Open folders in RoyExplorer

The optional "Open folders in RoyExplorer" setting makes RoyExplorer the folder handler for your Windows account.

**For your account**, under `HKEY_CURRENT_USER\Software\Classes`: the `open` and `explore` verbs of
`Folder`, so every folder the shell opens ("Show in folder" of browsers and editors included) starts
RoyExplorer instead of File Explorer. Whatever RoyExplorer can't show, such as Control Panel, is handed straight to
File Explorer. Only with "Win+E and the File Explorer icon open RoyExplorer too", the Win+E handler as well.

**For programs running as administrator**, such as Task Manager's "Open file location": they don't
read per-user registrations, so turning the setting on also asks once for administrator approval to
register RoyExplorer's folder-open COM class under `HKEY_LOCAL_MACHINE\Software\Classes` (`CLSID` and `AppID`
`{7CB77348-5352-44CF-847A-B4F99A6F43C9}`, with "run as the signed-in user", so RoyExplorer never runs as
administrator). Declined, only those programs keep using File Explorer.

**Undoing it.** Whatever was there before is saved to `%APPDATA%\RoyExplorer\folder-handler-backup.json` and
put back exactly when you turn the setting off or run `royexplorer --restore-explorer`. Turning it off or
removing RoyExplorer asks to remove the COM class again.

RoyExplorer also keeps watching for new File Explorer windows for the cases the registration can't reach,
such as `explorer.exe /select,...`. On PCs where Windows sends Win+E straight to File Explorer without
asking the registration (a change Windows has been rolling out since late 2026), RoyExplorer takes Win+E with
a keyboard hook while it runs in the background: it only reacts to E while a Windows key is held and
never records what you type. When File Explorer opens at Home or This PC anyway, the log gets one line
saying how long ago a key and a Windows key reached the hook, and whether Shift, Ctrl or Alt was held
with a Win+E.

## Network access

RoyExplorer goes online only to check GitHub for a new version (about once an hour, can be turned off in
Settings › About and updates), to download one, and to reach the network shares, SFTP and WebDAV
locations you open yourself.

If GitHub is slow or blocked where you are, Settings › About and updates › Download route sends update
checks and downloads through a mirror (an `https://` address put in front of GitHub's) or an HTTP
proxy (`host:port`) you choose. RoyExplorer ships none of its own and uses one only if you type it in.
Whoever runs it sees your IP address and which RoyExplorer version you check for or download; nothing else
goes through it. When it fails, RoyExplorer asks GitHub directly and says so under the setting. RoyExplorer installs
only downloads signed with its own key, so a mirror or proxy can't slip in a changed or older version.

## Removing RoyExplorer

Settings › About and updates › **Remove RoyExplorer from this PC**. It turns off "Open folders in RoyExplorer" and
puts the previous folder handler back, removes the search service if you installed it (Windows asks
for administrator approval for that part), the shortcuts, saved SFTP and WebDAV passwords, the jump
list, `%LOCALAPPDATA%\RoyExplorer`, `%APPDATA%\RoyExplorer` (unless you tick "Keep my settings") and finally the exe
itself, then shows what it removed.

From a terminal or a script: `royexplorer --uninstall`, with `--keep-settings`, `--quiet` (no dialogs, only
the administrator prompt) or `--dry-run` (only lists what it would remove). Installed with Scoop?
`royexplorer --uninstall` leaves the exe to it; remove it with `scoop uninstall royexplorer`.

Removing RoyExplorer by hand instead? Turn "Open folders in RoyExplorer" off (or run `royexplorer --restore-explorer`)
**before** deleting the exe, so folders keep opening in File Explorer. Already deleted it and folders
don't open? Run `royexplorer --restore-explorer` with any copy of RoyExplorer, a portable one too.
