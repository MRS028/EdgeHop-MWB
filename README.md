# EdgeHop MWB

**One mouse. One keyboard. Two PCs.**

EdgeHop is a lightweight Windows application, written in Rust, that lets you control two PCs on the same local network with a single mouse and keyboard. Move the cursor past the edge of the screen and it continues on the other PC. No cables, no external server and no internet connection required.

[**Download the latest release**](https://github.com/MRS028/EdgeHop-MWB/releases/latest)

## Features

- **Shared mouse and keyboard:** cross from one PC to the other at the screen edge.
- **Shared clipboard:** copy text, images and files on one PC, paste them on the other.
- **Drag and drop:** drag files across the screen edge into a folder or onto the desktop, in both directions.
- **Instant file search:** find files by any part of their name, on this PC or the connected one.
- **Remote files:** browse, upload, download, rename, delete and edit files on the other PC.
- **Remote terminal:** open PowerShell or Command Prompt on the other PC with administrator rights.
- **Window layout:** divide each screen into zones, hold `Shift` while dragging a window to drop it into one, and save whole arrangements to restore later.
- **Built-in updates:** an Update button appears as soon as a new release is on GitHub. One click installs it.
- **Automatic discovery and startup:** paired PCs find each other, and EdgeHop starts when you sign in.
- **One window for everything:** a home page with all features, in dark and light mode.

## Requirements

- Two PCs running Windows 11, connected to the same router
- Administrator rights for installation
- The same EdgeHop version on both PCs

## Installation

1. Download `edgehop.exe` and `edgehop-cli.exe` from the [latest release](https://github.com/MRS028/EdgeHop-MWB/releases/latest) and place both in the same folder on each PC.
2. **On the first PC,** run `edgehop.exe` and open **Settings**. Select **Create new code**, choose where the other PC is, and select **Save and start**.
3. **On the second PC,** do the same, but enter the code from the first PC and choose the opposite position.

The PCs connect within a few seconds. The status is shown on the home page and in the tray icon.

> The executables are not digitally signed, so Windows SmartScreen may show a warning. Download EdgeHop only from this repository.

**If the PCs do not find each other,** enter the other PC's IP address in Settings (run `ipconfig` to find it), and make sure that "AP isolation" is turned off in your router.

**To update,** select **Update to ...** at the bottom left of the window on each PC. The button appears only when a newer release is available; downloads are checked against the checksum published by GitHub, and the previous version is restored if the new one does not start. Your pairing code is kept. Versions before 1.2.0 have no such button: run the new `edgehop.exe` once, select **Set it up**, then **Save and start**.

**To uninstall,** go to Windows Settings > Apps > EdgeHop.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Alt+Home` | Move the mouse and keyboard to the other PC, or back |
| `Ctrl+Alt+Shift+S` | Search files |
| `Ctrl+Alt+Shift+F` | Browse files on the other PC |
| `Ctrl+Alt+Shift+T` | Open PowerShell on the other PC |
| `Ctrl+Alt+Shift+P` | Fetch large copied files into `Downloads\EdgeHop` |
| `Ctrl+Alt+Shift+L` | Lock both PCs |
| `Ctrl+Alt+Shift+Z` | Put windows back as in the first saved arrangement |
| `Shift` while dragging a window | Show the zones and drop the window into one |

Copied files of up to 200 MB transfer automatically. The limit can be changed in Settings; for larger files, EdgeHop shows a notification and waits for `Ctrl+Alt+Shift+P`.

## Window layout

Open **Window layout** in the sidebar. Each screen has its own layout, and everything is saved automatically.

- **Choose a layout** from the ready-made ones, or set the number of columns (up to 8) and rows (up to 6).
- **Shape it freely:** drag the lines to change sizes, drag from one zone to another to join them, and point at a zone to split or remove it. Every column can have its own rows.
- **Place a window:** start dragging it, hold `Shift`, and let it go over a zone.
- **Resize:** drag the edge of a window in a zone, and its neighbours resize with it.
- **Programs remember their zones:** the next time you open one, its windows go back there, each to its own zone. Windows are told apart by their titles, otherwise by the order in which they open. Drag a window out without `Shift` to end this.
- **Saved arrangements** record where all open windows are. **Restore** puts them back; programs that are not open are listed, not started.

Layouts work on the PC where you set them up, while EdgeHop is running.

## Search syntax

| Query | Finds |
|---|---|
| `report 2026` | Names containing both words |
| `*.pdf` or `ext:jpg;png` | Specific file types |
| `folder: photos` | Folders only (use `file:` for files only) |
| `projects\` | Everything inside a matching folder |

Press `Enter` to open a result, or `Ctrl+Enter` to show it in its folder.

On NTFS drives, EdgeHop reads the file table directly and then follows the Windows change journal. If a drive has no active journal, EdgeHop enables one (32 MB). Drives with other file systems, such as exFAT, are scanned folder by folder, which is slower.

## Command line

Run these commands from an administrator terminal in `C:\Program Files\EdgeHop`:

```
edgehop-cli shell cmd
edgehop-cli run ipconfig /all
edgehop-cli ls D:\
edgehop-cli get D:\Projects\a.zip C:\Temp
edgehop-cli put C:\Temp\b.zip D:\Inbox
```

## Security

- All connections are encrypted and authenticated with the Noise Protocol Framework (`NNpsk0`, ChaCha20-Poly1305). A PC without the correct pairing code cannot connect.
- **Treat the pairing code like an administrator password.** Anyone on your network who has it can control both PCs.
- Settings are stored in `C:\ProgramData\EdgeHop`, readable by administrators only.
- Clipboard sharing, file access and the terminal can each be turned off in Settings.
- EdgeHop asks GitHub for the latest release every 30 minutes while it is online. Nothing else is sent to the internet.
- Clipboard content that password managers mark as confidential is not shared.

## Known limitations

- EdgeHop connects two PCs at a time.
- UAC prompts, the lock screen and `Ctrl+Alt+Del` cannot be controlled remotely. The cursor returns to your PC when one appears; files you are dragging still arrive.
- EdgeHop starts after you sign in, so it is not available on the sign-in screen.

## Building from source

Install [Rust](https://rustup.rs) with the Visual Studio C++ Build Tools, then run:

```
cargo build --release
cargo test
```

`tests/wine.sh` and `tests/zones.sh` run end-to-end tests of the Windows build on Linux under Wine. They need a build made with `--features testhooks`; never use such a build outside of testing.

## Project structure

| Path | Purpose |
|---|---|
| `src/net.rs`, `src/proto.rs`, `src/discover.rs` | Encrypted connection, messages, discovery |
| `src/edge.rs` | Screen edge geometry |
| `src/files.rs` | File transfer |
| `src/index.rs`, `src/win/usn.rs` | Search index and NTFS reader |
| `src/win/agent.rs` | Background process and tray icon |
| `src/win/input.rs`, `src/win/drag.rs` | Mouse, keyboard and drag and drop |
| `src/zones.rs`, `src/win/zones.rs` | Window layouts |
| `src/win/clip.rs`, `src/win/shell.rs` | Clipboard and terminal |
| `src/win/app/` | Application window and its pages |
| `src/win/install.rs` | Installation and removal |
| `src/release.rs`, `src/win/update.rs` | Updates from GitHub releases |

### Adding a feature

1. Implement the `Page` trait in a new file in `src/win/app/`.
2. Add the page to `pages()` in `src/win/app/mod.rs`. It then appears in the sidebar.
3. Optionally, add its name to `PAGE_IDS` so that it can be opened directly, and add a card in `home.rs`.

## License

Copyright (C) 2026-2027 Md. Rifat Sheikh

EdgeHop is free software: you can redistribute it and/or modify it under the terms of the [GNU General Public License](LICENSE) as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. If you distribute a modified version, you must keep the copyright notices, state your changes and publish your source code under the same license.

EdgeHop comes without any warranty. Versions 1.2.0 to 1.2.2 were released under the MIT license.

## Author

Developed by [Md. Rifat Sheikh](https://github.com/MRS028).
