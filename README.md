# Rust Desktop Calendar

Offline calendar for Windows, written in Rust with egui.

![Architecture](architecture.svg)

## Features
- Month view with today highlighted
- Add, edit and delete events (`*` marks days with events)
- Events saved locally in `%APPDATA%\RustCalendar\events.json`
- Dark and light mode
- Weekly and yearly repeating events
- Reminders while the app is running
- Search, backup, restore and `.ics` export (in `Documents\RustCalendar`)

## Download
Get `calendar.exe` from the Releases page.

## Build
GitHub Actions: place `build.yml` at `.github/workflows/build.yml`, open the Actions tab and download the `calendar-windows` artifact.

Local: `cargo run --release`

## Limitation
Gurmukhi and other complex scripts do not display correctly; use English titles.

## License
MIT
