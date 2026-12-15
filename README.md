# Remind

[![Rust 2021](https://img.shields.io/badge/Rust-2021-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform Windows](https://img.shields.io/badge/platform-Windows-blue)](https://www.microsoft.com/windows)
[![Version 0.1.0](https://img.shields.io/badge/version-0.1.0-green)](Cargo.toml)
[![License MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

A local-first reminder app for Windows, written entirely in Rust. One native
binary painted with `winit` + `tiny-skia`, with text shaped by `cosmic-text` —
no WebView, no HTML, no CSS.

<p align="center">
  <img src="docs/dashboard-dark.png" width="780" alt="Remind dashboard in dark mode">
</p>
<p align="center">
  <img src="docs/notification-dark.png" width="366" alt="Reminder popup with Snooze and Dismiss">
</p>

## Table of Contents

- [Features](#features)
- [Requirements](#requirements)
- [Build](#build)
- [Usage](#usage)
- [Configuration](#configuration)
- [Keyboard Shortcuts](#keyboard-shortcuts)
- [Data and Recovery](#data-and-recovery)
- [Project Structure](#project-structure)
- [Testing](#testing)
- [Contributing](#contributing)
- [License](#license)

## Features

- **Dashboard** with live counts (active, due today, overdue, repeating, next
  up), an overview bar, and Upcoming / Today / Done / All views.
- **Search, tag filters, and a compact card view** for browsing reminders.
- **Reminder dialog** with a 12-hour time stepper, calendar picker,
  description, tags, repeat days, sound choice, and snooze preset.
- **Notification popups** that stay on top with a slide-and-fade entrance and
  exit, Snooze and Dismiss actions, and reminder sounds (`chimes`, `bell`,
  `pulse`, `digital`, `silent`) plus a system-notification fallback.
- **Theme support** that follows the Windows light/dark setting live, with an
  explicit light or dark theme available in the config file.
- **System tray integration**: close-to-tray, a tray menu with Show Remind and
  Quit, launch-at-login minimized to the tray, and keyboard shortcuts.
- **Local JSON store** guarded by a file lock, with schema migration and
  corruption recovery; warnings and errors go to a log file.

## Requirements

- Windows 10 or 11 (x64).
- Rust with the MSVC toolchain (stable, 2021 edition).
- Visual Studio 2022 with the C++ x64 build tools (`VC.Tools.x86.x64`).
- The local Windows SDK header/lib payloads unpacked under
  `%LOCALAPPDATA%\sdk`:
  - `microsoft.windows.sdk.cpp\c\Include\10.0.28000.0`
  - `microsoft.windows.sdk.cpp.x64\c`

  `build.ps1` checks for these paths and prints the exact message if one is
  missing. The project expects the NuGet packages
  `microsoft.windows.sdk.cpp` and `microsoft.windows.sdk.cpp.x64` (version
  `10.0.28000.2957`) unzipped into that directory.

## Build

Run from the repository root:

```powershell
.\build.ps1          # release build
.\build.ps1 -Dev     # debug build
.\build.ps1 -Run     # release build, then launch
```

`build.ps1` locates the latest MSVC toolset via `vswhere`, wires up the local
Windows SDK paths, runs Cargo, and leaves the binary at:

- `target\release\remind-native.exe` for release builds
- `target\debug\remind-native.exe` for debug builds

## Usage

```powershell
.\target\release\remind-native.exe
```

Start hidden in the notification area instead of showing the window:

```powershell
.\target\release\remind-native.exe --minimized
```

Windows uses `--minimized` for the login item when launch-at-login is enabled.

**Options**

| Option | Description |
| --- | --- |
| `--minimized` | Start hidden in the tray; left-click the tray icon or choose Show Remind to open the window. |
| *(none)* | Launch normally with the dashboard visible. |

**Typical workflow**

1. Click **New reminder** (or press `Ctrl+N`), then fill in the message, due
   time, and any of the optional description, tags, repeat days, sound, or
   snooze settings.
2. Use the dashboard tabs, search box, tag list, and **Fold** button to find
   reminders.
3. When a reminder is due, a popup appears in the corner with **Snooze** and
   **Dismiss**. Repeating reminders advance to their next occurrence instead
   of firing in a burst.
4. Use **Test** in the dashboard header to preview the notification popup at
   any time.

## Configuration

Optional settings live in `%APPDATA%\remind\config\config.toml`. The file is
created or updated when you save the in-app Settings screen; if it is missing,
defaults are used.

```toml
poll_secs = 15
default_snooze = "10m"
default_time = "09:00"
notification_timeout_secs = 0
log_level = "warn"
theme = "system" # system | light | dark
ui_scale = 1.0
```

| Key | Default | Description |
| --- | --- | --- |
| `poll_secs` | `15` | How often (in seconds) due reminders are checked. Must be `1..=86400`. |
| `default_snooze` | `"10m"` | Default snooze duration for new reminders. Uses `s`, `m`, `h`, `d`, `w` units, for example `10m` or `1h`. |
| `default_time` | `"09:00"` | Default time of day for new reminders, in 24-hour `HH:MM` format. |
| `notification_timeout_secs` | `0` | Seconds before a popup auto-dismisses. `0` keeps it visible until dismissed. Must be `0..=3600`. |
| `log_level` | `"warn"` | Diagnostic verbosity: `off`, `error`, `warn`, `info`, `debug`, or `trace`. |
| `theme` | `"system"` | `system` follows the Windows app light/dark setting live; `light` or `dark` pins the theme. |
| `ui_scale` | `1.0` | Scales the UI; must be between `0.8` and `2.0`. |

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+N` | Open the new reminder dialog. |
| `Ctrl+F` | Focus the search box. |
| `Ctrl+,` | Open Settings. |
| `Esc` | Clear the search box if focused, otherwise clear the current selection. |

## Data and Recovery

Remind stores everything locally under `%APPDATA%\remind`:

| Path | Purpose |
| --- | --- |
| `data\reminders.json` | Reminders, versioned JSON database. |
| `data\remind.log` | Diagnostics written at the configured `log_level`. |
| `config\config.toml` | Optional settings (see [Configuration](#configuration)). |

- **Locking:** reads and writes take an exclusive lock via a lock file next to
  `reminders.json`, so concurrent updates cannot corrupt the store.
- **Migration:** older store files are upgraded automatically on load, and
  duplicate or missing reminder IDs are repaired.
- **Corruption recovery:** if `reminders.json` cannot be parsed, it is moved
  aside to `reminders.json.corrupt-<timestamp>` and the app starts with an empty
  store. The bad file is preserved so you can inspect or repair it manually.
- **Uninstall/cleanup:** closing the app and deleting `%APPDATA%\remind`
  removes all reminders, settings, and logs.

## Project Structure

Everything lives in this crate:

```text
.
├── assets/                 Fonts and logo
├── docs/                   README screenshots
├── src/
│   ├── main.rs             App lifecycle, polling, notifications, tray, autostart, input
│   ├── ui.rs               Layout, hit-testing, painting, dialog and calendar
│   ├── model.rs            Reminder model, repeats, validation, JSON schema
│   ├── store.rs            Locked JSON persistence, migration, corruption recovery
│   ├── daemon.rs           Due-reminder tick and notification dispatch
│   ├── notify.rs           Popup/system notification fallback and truncation
│   ├── sound.rs            Reminder sound playback
│   ├── toast.rs            Popup animation and placement
│   ├── tray.rs             System tray icon, menu, close-to-tray
│   ├── config.rs           config.toml loading, validation, defaults
│   ├── timeparse.rs        Duration and time-of-day parsing
│   ├── theme.rs            Light/dark palette and system theme detection
│   ├── gfx.rs              Rendering primitives
│   ├── text.rs             Text shaping and font handling
│   ├── svg.rs, icons.rs    Vector icon drawing
│   └── util.rs             Small shared helpers
├── build.ps1               MSVC + local Windows SDK build wrapper
├── Cargo.toml
└── Cargo.lock
```

## Testing

Unit tests live alongside the modules they cover (due-reminder handling,
store locking and recovery, notification truncation, and time parsing).

```powershell
cargo test
```

If Cargo cannot find the MSVC linker in your shell, run the command from a
Visual Studio developer prompt or use the same environment `build.ps1` sets up.

## Contributing

Issues and pull requests are welcome in the
[GitHub repository](https://github.com/rocco-ftw/remind). Keep the app native
(no WebView or bundled web UI), keep UI state changes consistent with the
existing modules, and run `cargo test` before opening a pull request.

## License

Licensed under the [MIT License](LICENSE) © 2026 Rocco FTW.
