# Security

Please don't report security problems in public issues. Report them privately to the maintainer of
this repository, with the RoyExplorer version (Settings › About), your Windows version and the steps to
reproduce.

## What RoyExplorer does that matters for security

- It sends no telemetry.
- It changes the system only for what you turn on or install, and
  [What RoyExplorer changes on your system](docs/system-changes.md) lists all of it: the folder handler
  for your account ("Open folders in RoyExplorer", backed up first and put back when you turn it off or
  run `royexplorer --restore-explorer`), and with administrator approval its COM class for all users, the
  search service, and what an all-users install writes.
- Update checks run only when the build sets `ROYEXPLORER_RELEASES_REPO`; by default they are off.
- The context menu extensions of other programs run in a separate `--shell-host` process, not in
  RoyExplorer. Opening a file goes through Windows (`ShellExecuteEx`) from RoyExplorer's own process, which can
  load other programs' extensions there.
- The optional search service runs as a Windows service with administrator rights. It reads the
  file system's master file table and change journal, never file contents, and answers only the
  user who is signed in, over a local named pipe.
- Passwords for SFTP and WebDAV locations are stored in Windows Credential Manager, and only
  when you tick "Remember". SFTP host keys are checked against `%APPDATA%\RoyExplorer\known_hosts`.
- The builds aren't code-signed.
