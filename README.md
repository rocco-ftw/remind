# Remind

A local-first reminder app for Windows, written entirely in Rust. One native
binary painted with `winit` + `tiny-skia`, with text shaped by `cosmic-text` —
no WebView, no HTML, no CSS.

## Features

- Dashboard with live counts, overview, and Upcoming / Today / Done / All
  views; search, tag filters, and a compact card view.
- Reminder dialog with 12-hour time stepper, custom calendar picker,
  description, tags, repeat days, sound choice, and snooze preset.
- Always-on-top notification popups with Snooze and Dismiss, plus reminder
  sounds and a system-notification fallback.
- System tray icon, close-to-tray, launch at login, and keyboard shortcuts
  (`Ctrl+N`, `Ctrl+F`, `Ctrl+,`, `Esc`).
- JSON store guarded by a file lock, with corruption recovery; warnings and
  errors are written to a log file.

## Layout

Everything lives in the `app-native` crate:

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
cd app-native
.\build.ps1
```

The output is `app-native\target\release\remind-native.exe`.

## Run

```powershell
.\app-native\target\release\remind-native.exe
```

Pass `--minimized` to start hidden in the tray. Windows starts it that way when
launch-at-login is enabled.

## Data

Reminders live in `%APPDATA%\remind\data\reminders.json`. The optional config
file is loaded from the app's config directory, and diagnostics go to
`%APPDATA%\remind\data\remind.log`.
