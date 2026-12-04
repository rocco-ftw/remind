# Remind

A local-first reminder app for Windows: a Rust reminder engine and CLI, plus a
native desktop UI painted directly with `winit` + `tiny-skia` — no WebView, no
HTML, no CSS runtime.

## Layout

- `src/` — the `remind_core` library and the `remind` CLI/daemon: reminder
  model, JSON store with locking, natural time parsing (`30m`,
  `tomorrow 08:15`, `friday`, `2026-10-05 14:30`), repeats, snooze,
  notifications, export/import, and Windows service helpers.
- `app-native/` — the native GUI: dashboard with stats and search, tag
  filters, reminder dialog with a custom calendar picker, always-on-top
  notification popups, tray icon with close-to-tray, autostart, and keyboard
  shortcuts. Text is shaped with `cosmic-text`, icons are drawn from SVG
  paths, and the notification popup is a separate layered Win32 window.

## Build

Requires Rust with the MSVC toolchain. `app-native/build.ps1` locates Visual
Studio and the local Windows SDK payloads; see the script for the expected
SDK layout.

```powershell
# CLI
cargo build --release

# Native GUI
cd app-native
.\build.ps1
```

## Run

```powershell
cargo run -- add "Stretch" --at "tomorrow 08:15" --tag health
cargo run -- list
.\app-native\target\release\remind-native.exe
```

## Data

Reminders live in `%APPDATA%\remind\data\reminders.json`. The CLI accepts
`--data-file` to use another store. Both the CLI and the native GUI read and
write the same file, guarded by a lock. The native GUI writes warnings and
errors to `%APPDATA%\remind\data\remind.log`.

`remind gui` looks for a `remind-gui` executable next to the CLI; that was the
original Tauri shell and is not part of this repository. The native GUI ships
as `remind-native.exe` instead and shares the same store.
