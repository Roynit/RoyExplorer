# RoyExplorer

A file explorer for Windows 10 and 11. GPU-rendered, written in Rust with
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui).

This is a modified version of free software licensed under the [AGPL-3.0](LICENSE). If you run or
distribute it, the license requires that you offer the source code of your version to its users.

## Features

Tabs, two-pane split view, Quick Look previews, whole-computer search, a file operation queue with
undo, batch rename, network shares, SFTP and WebDAV (experimental), archives, a Photos view, themes and
a command palette. Every feature is listed in [docs/features.md](docs/features.md) and every shortcut
in [docs/keyboard.md](docs/keyboard.md).

Other programs and scripts can read what RoyExplorer shows, search the computer and open folders
through a JSON interface: [docs/integration.md](docs/integration.md).

## Building from source

You need Windows 10 or 11, the MSVC build tools and rustup (the Rust version is pinned in
`rust-toolchain.toml`).

```bash
cargo royexplorer              # run
cargo nextest run --workspace  # tests
```

[CONTRIBUTING.md](CONTRIBUTING.md) has the conventions, [docs/architecture.md](docs/architecture.md)
how the code is laid out, and [docs/system-changes.md](docs/system-changes.md) everything the program
can change on your system and how each change is undone.

## Privacy

RoyExplorer doesn't collect or send any data about you or your files. Automatic update checks are off
unless the build sets `ROYEXPLORER_RELEASES_REPO`. It reaches the network only for the locations you
open yourself ([details](docs/system-changes.md#network-access)).

## Acknowledgements

Built on [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), the UI framework of the
Zed editor. The search syntax follows [Everything](https://www.voidtools.com/) and the look owes a lot
to the [Files](https://files.community/) app. Third-party code and licenses:
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
