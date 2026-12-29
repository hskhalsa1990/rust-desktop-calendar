# Rust Desktop Calendar

Offline calendar for Windows, written in Rust with egui.

![Architecture](architecture.svg)

## Features
- Month view with today highlighted
- Add, edit and delete events (`*` marks days with events)
- Events saved locally in `%APPDATA%\RustCalendar\events.json`
- Dark and light mode
- Weekly, monthly and yearly repeating events
- Early reminders; system tray icon and optional start with Windows
- Colour categories, delete confirmation and simple `.ics` import
- Search, backup, restore and `.ics` export (in `Documents\RustCalendar`)

## Download
Get `calendar.exe` from the Releases page.

## Build
GitHub Actions: place `build.yml` at `.github/workflows/build.yml`, open the Actions tab and download the `calendar-windows` artifact.

Local: `cargo run --release`

## Notes
- Gurmukhi text uses the Windows Nirmala UI or Raavi font when present, so Punjabi titles should display.
- Not yet included: live calendar sync (Google, Exchange, iCloud), and Apple Intelligence (macOS only). Invites and shared calendars work through `.ics` files.

## License
MIT
