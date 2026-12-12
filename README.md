# Remind

A local-first reminder app for Windows, written entirely in Rust. One native
binary painted with `winit` + `tiny-skia`, with text shaped by `cosmic-text` —
no WebView, no HTML, no CSS.

<p align="center">
  <img src="docs/dashboard-dark.png" width="780" alt="Remind dashboard in dark mode">
</p>
<p align="center">
  <img src="docs/notification-dark.png" width="366" alt="Reminder popup with Snooze and Dismiss">
</p>

## Features

- Dashboard with live counts, overview, and Upcoming / Today / Done / All
  views; search, tag filters, and a compact card view.
- Reminder dialog with 12-hour time stepper, custom calendar picker,
  description, tags, repeat days, sound choice, and snooze preset.
- Always-on-top notification popups with a slide-and-fade entrance and exit,
  Snooze and Dismiss, plus reminder sounds and a system-notification fallback.
- Follows the Windows light/dark setting live; an explicit light or dark theme
  can be pinned in the config file.
- System tray icon, close-to-tray, launch at login, and keyboard shortcuts
  (`Ctrl+N`, `Ctrl+F`, `Ctrl+,`, `Esc`).
- JSON store guarded by a file lock, with corruption recovery; warnings and
  errors are written to a log file.

## Layout

Everything lives in this crate:

- `src/main.rs` — app lifecycle, polling, notifications, tray, autostart, input
- `src/ui.rs` — layout, hit-testing, painting, dialog and calendar
- `src/{model,store,timeparse,config,notify,sound,daemon,util}.rs` — reminder
  engine, persistence, time parsing, settings, and notifications
- `src/{gfx,text,svg,icons,theme}.rs` — rendering primitives, fonts, and theme
- `assets/` — fonts and logo

## Build

Requires Rust with the MSVC toolchain. `build.ps1` locates Visual Studio and
the local Windows SDK payloads; see the script for the expected SDK layout.

```powershell
.\build.ps1
```

The output is `target\release\remind-native.exe`.

## Run

```powershell
.\target\release\remind-native.exe
```

Pass `--minimized` to start hidden in the tray. Windows starts it that way when
launch-at-login is enabled.

## Configuration

Optional settings live in `%APPDATA%\remind\config\config.toml`. The theme key
defaults to `system`, which follows the Windows app light/dark mode (including
live changes while the app is running):

```toml
theme = "system" # system | light | dark
```

## Data

Reminders live in `%APPDATA%\remind\data\reminders.json`. Diagnostics go to
`%APPDATA%\remind\data\remind.log`.
