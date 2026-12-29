#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::{Datelike, Duration, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use chrono_tz::Tz;
use eframe::egui::{self, FontFamily};
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetForegroundWindow, ShowWindow, SW_HIDE, SW_RESTORE, SW_SHOW,
};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
enum Repeat {
    #[default]
    Never,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
enum Category {
    #[default]
    General,
    Work,
    Home,
    Birthday,
    Gurpurab,
}

impl Category {
    const ALL: [Category; 5] = [Self::General, Self::Work, Self::Home, Self::Birthday, Self::Gurpurab];
    fn name(self, pa: bool) -> &'static str {
        tr(
            pa,
            ["General", "Work", "Home", "Birthday", "Gurpurab"][self as usize],
            ["ਆਮ", "ਕੰਮ", "ਘਰ", "ਜਨਮਦਿਨ", "ਗੁਰਪੁਰਬ"][self as usize],
        )
    }
    fn color(self) -> egui::Color32 {
        let (r, g, b) = [(128, 128, 128), (59, 130, 246), (34, 197, 94), (236, 72, 153), (245, 158, 11)][self as usize];
        egui::Color32::from_rgb(r, g, b)
    }
}

/// Which calendar layout the central panel shows.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
enum View {
    Day,
    Week,
    #[default]
    Month,
    Year,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct Event {
    date: NaiveDate,
    time: String,
    title: String,
    #[serde(default)]
    repeat: Repeat,
    #[serde(default)]
    remind: bool,
    #[serde(default)]
    before: u32,
    #[serde(default)]
    category: Category,
    /// IANA zone name such as "Asia/Kolkata"; empty means the computer's zone.
    #[serde(default)]
    timezone: String,
    #[serde(default)]
    location: String,
    /// Comma-separated email addresses of people invited to this event.
    #[serde(default)]
    attendees: String,
    /// Driving minutes from home, filled in by the Travel button.
    #[serde(default)]
    travel_min: u32,
}

impl Event {
    /// The occurrence whose reminder is active at `now`, if any.
    fn due(&self, now: NaiveDateTime) -> Option<NaiveDate> {
        let time = NaiveTime::parse_from_str(&self.time, "%H:%M").unwrap_or(NaiveTime::MIN);
        [Some(now.date()), now.date().succ_opt()]
            .into_iter()
            .flatten()
            .find(|&d| {
                self.remind
                    && self.occurs_on(d)
                    && now >= d.and_time(time) - Duration::minutes((self.before + self.travel_min).into())
            })
    }

    fn occurs_on(&self, day: NaiveDate) -> bool {
        if day < self.date {
            return false;
        }
        match self.repeat {
            Repeat::Never => day == self.date,
            Repeat::Weekly => day.weekday() == self.date.weekday(),
            Repeat::Monthly => {
                // Days 29-31 fall on the last day of shorter months.
                let last = day.succ_opt().is_some_and(|n| n.month() != day.month());
                day.day() == self.date.day() || (last && self.date.day() > day.day())
            }
            Repeat::Yearly => {
                let mut wanted = (self.date.month(), self.date.day());
                // 29 February falls on 28 February in ordinary years.
                if wanted == (2, 29) && NaiveDate::from_ymd_opt(day.year(), 2, 29).is_none() {
                    wanted = (2, 28);
                }
                (day.month(), day.day()) == wanted
            }
        }
    }
}

/// Settings kept in settings.json next to events.json.
#[derive(Serialize, Deserialize, Default, Clone)]
struct Settings {
    #[serde(default)]
    maps_key: String,
    #[serde(default)]
    home: String,
    /// Show labels in Punjabi instead of English.
    #[serde(default)]
    punjabi: bool,
}

fn backup_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Documents").join("RustCalendar")
}

/// iCalendar text that Google Calendar and Outlook can import.
fn to_ics(events: &[Event]) -> String {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let mut out = String::from("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//RustCalendar//EN\r\n");
    for (i, e) in events.iter().enumerate() {
        let title = e.title.replace('\\', "\\\\").replace(';', "\\;").replace(',', "\\,");
        let start = match NaiveTime::parse_from_str(&e.time, "%H:%M") {
            Ok(t) => {
                let zone = if e.timezone.is_empty() { String::new() } else { format!(";TZID={}", e.timezone) };
                format!("DTSTART{zone}:{}T{}", e.date.format("%Y%m%d"), t.format("%H%M%S"))
            }
            Err(_) => format!("DTSTART;VALUE=DATE:{}", e.date.format("%Y%m%d")),
        };
        let attendees: String = e
            .attendees
            .split(',')
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(|a| format!("ATTENDEE:mailto:{a}\r\n"))
            .collect();
        let rule = match e.repeat {
            Repeat::Never => "",
            Repeat::Weekly => "RRULE:FREQ=WEEKLY\r\n",
            Repeat::Yearly => "RRULE:FREQ=YEARLY\r\n",
            Repeat::Monthly => "RRULE:FREQ=MONTHLY\r\n",
        };
        let location = if e.location.is_empty() {
            String::new()
        } else {
            format!("LOCATION:{}\r\n", e.location.replace(',', "\\,").replace(';', "\\;"))
        };
        out += &format!(
            "BEGIN:VEVENT\r\nUID:{i}-{stamp}@rustcalendar\r\nDTSTAMP:{stamp}\r\n{start}\r\n{rule}{location}{attendees}SUMMARY:{title}\r\nEND:VEVENT\r\n"
        );
    }
    out + "END:VCALENDAR\r\n"
}

/// Reads simple events. Returns them with the number of repeat rules not supported.
fn from_ics(text: &str) -> (Vec<Event>, usize) {
    let text = text.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "");
    let (mut events, mut simplified) = (Vec::new(), 0);
    let mut lines: Option<Vec<(&str, &str)>> = None;
    let mut nested = false;
    for line in text.lines() {
        match line {
            "BEGIN:VEVENT" => lines = Some(Vec::new()),
            "BEGIN:VALARM" => nested = true,
            "END:VALARM" => nested = false,
            "END:VEVENT" => {
                let Some(fields) = lines.take() else { continue };
                let get = |key: &str| {
                    fields.iter().find(|(k, _)| k.split(';').next() == Some(key)).map(|f| f.1)
                };
                // Changed single occurrences and cancelled events are skipped.
                if get("RECURRENCE-ID").is_some() || get("STATUS") == Some("CANCELLED") {
                    simplified += 1;
                    continue;
                }
                let Some(start) = get("DTSTART") else { continue };
                // A TZID parameter names the zone the wall-clock time is in.
                let tzid = fields
                    .iter()
                    .find(|(k, _)| k.split(';').next() == Some("DTSTART"))
                    .and_then(|(k, _)| k.split(';').find_map(|p| p.strip_prefix("TZID=")))
                    .filter(|z| z.parse::<Tz>().is_ok())
                    .unwrap_or("")
                    .to_string();
                let parse = |v: &str| NaiveDateTime::parse_from_str(v, "%Y%m%dT%H%M%S").ok();
                let (date, time) = if let Some(utc) = start.strip_suffix('Z').and_then(parse) {
                    let local = utc.and_utc().with_timezone(&Local);
                    (local.date_naive(), local.format("%H:%M").to_string())
                } else if let Some(t) = parse(start) {
                    (t.date(), t.format("%H:%M").to_string())
                } else if let Ok(d) = NaiveDate::parse_from_str(start, "%Y%m%d") {
                    (d, String::new())
                } else {
                    continue;
                };
                let rule = get("RRULE").unwrap_or("");
                // Anything beyond a plain rule is imported as a single event.
                let plain = get("EXDATE").is_none()
                    && !["COUNT=", "UNTIL=", "INTERVAL=", "BYSETPOS=", ","].iter().any(|x| rule.contains(x))
                    && !(rule.contains("BYDAY=") && !rule.contains("FREQ=WEEKLY"));
                let repeat = match rule.split(';').find_map(|p| p.strip_prefix("FREQ=")) {
                    Some("WEEKLY") if plain => Repeat::Weekly,
                    Some("MONTHLY") if plain => Repeat::Monthly,
                    Some("YEARLY") if plain => Repeat::Yearly,
                    Some(_) => {
                        simplified += 1;
                        Repeat::Never
                    }
                    None => Repeat::Never,
                };
                let title = get("SUMMARY")
                    .unwrap_or("(no title)")
                    .replace("\\n", " ")
                    .replace("\\,", ",")
                    .replace("\\;", ";")
                    .replace("\\\\", "\\");
                let location = get("LOCATION")
                    .unwrap_or("")
                    .replace("\\,", ",")
                    .replace("\\;", ";");
                let attendees = fields
                    .iter()
                    .filter(|(k, _)| k.split(';').next() == Some("ATTENDEE"))
                    .map(|(_, v)| v.trim_start_matches("mailto:").trim_start_matches("MAILTO:").to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                events.push(Event {
                    date,
                    time,
                    title,
                    repeat,
                    remind: false,
                    before: 0,
                    category: Category::General,
                    timezone: tzid,
                    location,
                    attendees,
                    travel_min: 0,
                });
            }
            _ => {
                if let (Some(fields), false) = (lines.as_mut(), nested) {
                    if let Some(pair) = line.split_once(':') {
                        fields.push(pair);
                    }
                }
            }
        }
    }
    (events, simplified)
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

fn reg(args: &[&str]) -> bool {
    let mut command = std::process::Command::new("reg");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no console
    command.args(args).output().is_ok_and(|o| o.status.success())
}

/// Held open for the whole run so that only one copy can write the data.
fn lock() -> std::io::Result<fs::File> {
    let path = data_file().with_extension("lock");
    fs::create_dir_all(path.parent().unwrap())?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    options.open(path)
}

const TITLE: &str = "Rust Calendar";

/// Finds our window; 0 if it does not exist.
fn window() -> isize {
    let title: Vec<u16> = TITLE.encode_utf16().chain(Some(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) as isize }
}

// Win32 calls are used because a hidden eframe window may stop updating.
fn show_window(hwnd: isize) {
    unsafe {
        ShowWindow(hwnd as _, SW_SHOW);
        ShowWindow(hwnd as _, SW_RESTORE);
        SetForegroundWindow(hwnd as _);
    }
}

fn hide_window(hwnd: isize) {
    unsafe {
        ShowWindow(hwnd as _, SW_HIDE);
    }
}

fn make_tray(hwnd: isize) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::new();
    menu.append(&MenuItem::with_id("open", "Open", true, None))?;
    menu.append(&MenuItem::with_id("quit", "Quit", true, None))?;
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| match e.id.0.as_str() {
        "open" => show_window(hwnd),
        // Every change is saved immediately, so exiting here loses nothing.
        "quit" => std::process::exit(0),
        _ => {}
    }));
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        if let TrayIconEvent::Click { button: MouseButton::Left, .. } = e {
            show_window(hwnd);
        }
    }));
    // A simple blue square with a white page.
    let pixels: Vec<u8> = (0..32 * 32)
        .flat_map(|i| {
            let (x, y) = (i % 32, i / 32);
            if (6..26).contains(&x) && (10..26).contains(&y) {
                [255, 255, 255, 255]
            } else {
                [37, 99, 235, 255]
            }
        })
        .collect();
    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip(TITLE)
        .with_icon(Icon::from_rgba(pixels, 32, 32)?)
        .build()?)
}

/// Shows a Windows notification for a reminder.
fn notify(e: &Event, day: NaiveDate) {
    let _ = notify_rust::Notification::new()
        .summary(TITLE)
        .body(&format!("{} {} {}", day.format("%d-%m"), local_time(e), e.title))
        .show();
}

/// Brings the window back when a new reminder is due, even while hidden.
fn watch_reminders(hwnd: isize, ctx: egui::Context) {
    std::thread::spawn(move || {
        let mut seen: Vec<(NaiveDate, Event)> = Vec::new();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
            let events: Vec<Event> = fs::read_to_string(data_file())
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
            let now = Local::now().naive_local();
            for e in events {
                if let Some(day) = e.due(now) {
                    let item = (day, e);
                    if !seen.contains(&item) {
                        notify(&item.1, item.0);
                        seen.push(item);
                        show_window(hwnd);
                        ctx.request_repaint();
                    }
                }
            }
        }
    });
}

/// Cells for a Monday-first month view; None is a blank cell.
fn month_cells(month: NaiveDate) -> Vec<Option<NaiveDate>> {
    let first = month.with_day(1).unwrap();
    let mut cells = vec![None; first.weekday().num_days_from_monday() as usize];
    cells.extend(
        first
            .iter_days()
            .take_while(|d| d.month() == first.month())
            .map(Some),
    );
    cells
}

/// The Monday of the week that contains `day`.
fn week_start(day: NaiveDate) -> NaiveDate {
    day - Duration::days(day.weekday().num_days_from_monday() as i64)
}

/// Empty time is allowed; otherwise it must be HH:MM.
fn valid_time(t: &str) -> bool {
    t.is_empty() || NaiveTime::parse_from_str(t, "%H:%M").is_ok()
}

/// Empty zone means the computer's own zone; otherwise it must be a known IANA name.
fn valid_zone(z: &str) -> bool {
    z.is_empty() || z.parse::<Tz>().is_ok()
}

/// Converts an event's wall-clock time in its own zone to UTC.
fn to_utc(date: NaiveDate, time: &str, zone: &str) -> Option<NaiveDateTime> {
    let zone: Tz = zone.parse().ok()?;
    let t = NaiveTime::parse_from_str(time, "%H:%M").ok()?;
    let local = zone.from_local_datetime(&date.and_time(t)).single()?;
    Some(local.naive_utc())
}

/// The event's start time as it reads on this computer.
fn local_time(e: &Event) -> String {
    if e.timezone.is_empty() {
        return e.time.clone();
    }
    match to_utc(e.date, &e.time, &e.timezone) {
        Some(utc) => utc.and_utc().with_timezone(&Local).format("%H:%M").to_string(),
        None => e.time.clone(),
    }
}

/// Percent-encodes a value for a URL query.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Driving minutes from `from` to `to` using the Google Distance Matrix API.
fn travel_minutes(key: &str, from: &str, to: &str) -> Result<u32, String> {
    let url = format!(
        "https://maps.googleapis.com/maps/api/distancematrix/json?origins={}&destinations={}&departure_time=now&key={}",
        encode(from),
        encode(to),
        encode(key)
    );
    let body: serde_json::Value = ureq::get(&url)
        .call()
        .map_err(|e| e.to_string())?
        .into_json()
        .map_err(|e| e.to_string())?;
    let el = &body["rows"][0]["elements"][0];
    if el["status"] != "OK" {
        return Err(format!("Maps: {}", body["status"].as_str().unwrap_or("error")));
    }
    let secs = el["duration_in_traffic"]["value"]
        .as_i64()
        .or_else(|| el["duration"]["value"].as_i64())
        .ok_or_else(|| "Maps: no duration".to_string())?;
    Ok(((secs + 59) / 60) as u32)
}

/// Uses Gurmukhi (or other Indic) fonts from Windows so Punjabi text displays.
fn install_gurmukhi_font(ctx: &egui::Context) {
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
    for name in ["Nirmala.ttf", "raavi.ttf"] {
        let path = PathBuf::from(&windir).join("Fonts").join(name);
        if let Ok(bytes) = fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts
                .font_data
                .insert("gurmukhi".to_owned(), egui::FontData::from_owned(bytes));
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                if let Some(list) = fonts.families.get_mut(&family) {
                    list.push("gurmukhi".to_owned());
                }
            }
            ctx.set_fonts(fonts);
            return;
        }
    }
}

fn data_file() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RustCalendar").join("events.json")
}

fn settings_file() -> PathBuf {
    data_file().with_file_name("settings.json")
}

fn load_settings() -> Settings {
    fs::read_to_string(settings_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

struct App {
    month: NaiveDate,
    selected: NaiveDate,
    view: View,
    events: Vec<Event>,
    time: String,
    title: String,
    zone: String,
    location: String,
    attendees: String,
    quick: String,
    /// Reminders put off until a given time.
    snoozed: Vec<((NaiveDate, Event), NaiveDateTime)>,
    editing: Option<usize>,
    dark: bool,
    can_save: bool,
    message: String,
    repeat: Repeat,
    remind: bool,
    search: String,
    dismissed: Vec<(NaiveDate, Event)>,
    alerted: usize,
    before: u32,
    category: Category,
    pending_delete: Option<usize>,
    autostart: bool,
    start_hidden: bool,
    frames: u8,
    hwnd: isize,
    tray: Option<TrayIcon>,
    settings: Settings,
}

impl App {
    fn new() -> Self {
        let today = Local::now().date_naive();
        let mut app = App {
            month: today.with_day(1).unwrap(),
            selected: today,
            view: View::Month,
            events: Vec::new(),
            time: String::new(),
            title: String::new(),
            zone: String::new(),
            location: String::new(),
            attendees: String::new(),
            quick: String::new(),
            snoozed: Vec::new(),
            editing: None,
            dark: true,
            can_save: true,
            message: String::new(),
            repeat: Repeat::Never,
            remind: false,
            search: String::new(),
            dismissed: Vec::new(),
            alerted: 0,
            before: 0,
            category: Category::General,
            pending_delete: None,
            autostart: reg(&["query", RUN_KEY, "/v", "RustCalendar"]),
            frames: 0,
            hwnd: 0,
            tray: None,
            start_hidden: std::env::args().any(|a| a == "--minimized"),
            settings: load_settings(),
        };
        let path = data_file();
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(events) => app.events = events,
                Err(_) => {
                    // Keep the damaged file instead of overwriting it.
                    app.can_save = fs::rename(&path, path.with_extension("bad.json")).is_ok();
                    app.message = "Events file was damaged; a copy was kept.".into();
                }
            },
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => {
                app.can_save = false;
                app.message = format!("Cannot read events: {e}");
            }
        }
        app
    }

    fn save(&mut self) {
        if !self.can_save {
            self.message = "Not saved: the events file could not be loaded.".into();
            return;
        }
        let path = data_file();
        let tmp = path.with_extension("tmp");
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(&tmp, serde_json::to_string_pretty(&self.events)?)?;
            fs::rename(&tmp, &path)
        })();
        self.message = match result {
            Ok(()) => "Saved".into(),
            Err(e) => format!("Save failed: {e}"),
        };
    }

    fn save_settings(&mut self) {
        let result = (|| -> std::io::Result<()> {
            fs::create_dir_all(settings_file().parent().unwrap())?;
            fs::write(settings_file(), serde_json::to_string_pretty(&self.settings)?)
        })();
        self.message = match result {
            Ok(()) => "Settings saved".into(),
            Err(e) => format!("Settings not saved: {e}"),
        };
    }

    fn clear_form(&mut self) {
        self.time.clear();
        self.title.clear();
        self.zone.clear();
        self.location.clear();
        self.attendees.clear();
        self.editing = None;
        self.repeat = Repeat::Never;
        self.remind = false;
        self.before = 0;
        self.category = Category::General;
    }

    fn set_autostart(&mut self, on: bool) {
        let ok = if on {
            std::env::current_exe().is_ok_and(|exe| {
                let value = format!("\"{}\" --minimized", exe.display());
                reg(&["add", RUN_KEY, "/v", "RustCalendar", "/d", &value, "/f"])
            })
        } else {
            reg(&["delete", RUN_KEY, "/v", "RustCalendar", "/f"])
        };
        if ok {
            self.autostart = on;
        } else {
            self.message = "Could not change the Windows startup setting.".into();
        }
    }

    fn import(&mut self) {
        let path = backup_dir().join("import.ics");
        match fs::read_to_string(&path) {
            Ok(text) => {
                let (list, simplified) = from_ics(&text);
                let mut added = 0;
                for e in list {
                    let known = self.events.iter().any(|o| o.date == e.date && o.time == e.time && o.title == e.title);
                    if !known {
                        self.events.push(e);
                        added += 1;
                    }
                }
                self.clear_form();
                self.save();
                if self.message == "Saved" {
                    self.message = format!("Imported {added}; {simplified} complex repeats simplified or skipped.");
                }
            }
            Err(_) => self.message = format!("Put the file at {}", path.display()),
        }
    }

    fn export(&mut self, ics: bool) {
        let dir = backup_dir();
        let stamp = Local::now().format("%Y%m%d-%H%M%S");
        let (path, text) = if ics {
            (dir.join(format!("calendar-{stamp}.ics")), Ok(to_ics(&self.events)))
        } else {
            (dir.join(format!("backup-{stamp}.json")), serde_json::to_string_pretty(&self.events))
        };
        let result = text.map_err(std::io::Error::from).and_then(|t| {
            fs::create_dir_all(&dir)?;
            fs::write(&path, t)
        });
        self.message = match result {
            Ok(()) => format!("Written: {}", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    /// Adds events from the newest backup without removing current ones.
    fn restore(&mut self) {
        let newest = fs::read_dir(backup_dir()).ok().and_then(|dir| {
            dir.flatten()
                .map(|f| f.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .max()
        });
        let loaded = newest
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<Vec<Event>>(&t).ok());
        match loaded {
            Some(list) => {
                for e in list {
                    if !self.events.contains(&e) {
                        self.events.push(e);
                    }
                }
                self.clear_form();
                self.save();
            }
            None => self.message = "No readable backup found.".into(),
        }
    }

    fn reminders(&mut self, ctx: &egui::Context) {
        let pa = self.settings.punjabi;
        let now = Local::now().naive_local();
        self.snoozed.retain(|(_, until)| *until > now);
        let due: Vec<(NaiveDate, Event)> = self
            .events
            .iter()
            .filter_map(|e| e.due(now).map(|d| (d, e.clone())))
            .filter(|item| !self.dismissed.contains(item) && !self.snoozed.iter().any(|(s, _)| s == item))
            .collect();
        if due.len() > self.alerted {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Critical,
            ));
        }
        self.alerted = due.len();
        if !due.is_empty() {
            egui::Window::new(tr(pa, "Reminder", "ਯਾਦ-ਦਹਾਨੀ")).collapsible(false).show(ctx, |ui| {
                for item in due {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} {} {}", item.0.format("%d-%m"), item.1.time, item.1.title));
                        if ui.button(tr(pa, "Dismiss", "ਬੰਦ ਕਰੋ")).clicked() {
                            self.dismissed.push(item.clone());
                        }
                        if ui.button(tr(pa, "Snooze 10 min", "10 ਮਿੰਟ ਬਾਦ")).clicked() {
                            self.snoozed.push((item.clone(), now + Duration::minutes(10)));
                        }
                    });
                }
            });
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(15));
    }

    fn confirm_delete(&mut self, ctx: &egui::Context) {
        let Some(i) = self.pending_delete else { return };
        let pa = self.settings.punjabi;
        egui::Window::new(tr(pa, "Delete event?", "ਇਵੈਂਟ ਮਿਟਾਉਣਾ ਹੈ?")).collapsible(false).show(ctx, |ui| {
            ui.label(self.events[i].title.as_str());
            if self.events[i].repeat != Repeat::Never {
                ui.label(tr(pa, "This deletes the whole repeating series.", "ਇਹ ਪੂਰੀ ਲੜੀ ਮਿਟਾ ਦੇਵੇਗਾ।"));
            }
            ui.horizontal(|ui| {
                if ui.button(tr(pa, "Delete", "ਮਿਟਾਓ")).clicked() {
                    self.events.remove(i);
                    self.pending_delete = None;
                    self.clear_form();
                    self.save();
                }
                if ui.button(tr(pa, "Cancel", "ਰੱਦ ਕਰੋ")).clicked() {
                    self.pending_delete = None;
                }
            });
        });
    }

    fn submit(&mut self) {
        let title = self.title.trim().to_string();
        let time = self.time.trim().to_string();
        let zone = self.zone.trim().to_string();
        if title.is_empty() || !valid_time(&time) {
            self.message = "Enter a title; time must be HH:MM or empty.".into();
            return;
        }
        if !valid_zone(&zone) {
            self.message = "Unknown time zone. Use a name like Asia/Kolkata or America/New_York.".into();
            return;
        }
        // Editing a repeating event keeps the date the series started on.
        let date = match self.editing {
            Some(i) if self.events[i].repeat != Repeat::Never => self.events[i].date,
            _ => self.selected,
        };
        let kept = match self.editing {
            Some(i) => self.events[i].travel_min,
            None => 0,
        };
        let event = Event {
            date,
            time,
            title,
            repeat: self.repeat,
            remind: self.remind,
            before: self.before,
            category: self.category,
            timezone: zone,
            location: self.location.trim().to_string(),
            attendees: self.attendees.trim().to_string(),
            travel_min: kept,
        };
        match self.editing {
            Some(i) => self.events[i] = event,
            None => self.events.push(event),
        }
        self.clear_form();
        self.save();
    }

    fn check_travel(&mut self) {
        if self.settings.maps_key.trim().is_empty() {
            self.message = "Add a Maps API key under Maps settings.".into();
            return;
        }
        if self.settings.home.trim().is_empty() || self.location.trim().is_empty() {
            self.message = "Enter a home address in settings and a location for the event.".into();
            return;
        }
        self.message = match travel_minutes(&self.settings.maps_key, self.settings.home.trim(), self.location.trim()) {
            Ok(m) => format!("Travel from home: {m} min drive"),
            Err(e) => e,
        };
    }

    fn quick_add(&mut self) {
        let Some((date, time, title)) = parse_quick(&self.quick, Local::now().date_naive()) else {
            self.message = "Could not read that. Try: kal shaam 5 vaje Mom nu phone".into();
            return;
        };
        self.events.push(Event {
            date,
            time,
            title,
            repeat: Repeat::Never,
            remind: false,
            before: 0,
            category: Category::General,
            timezone: String::new(),
            location: String::new(),
            attendees: String::new(),
            travel_min: 0,
        });
        self.selected = date;
        self.month = date.with_day(1).unwrap();
        self.quick.clear();
        self.save();
    }

    /// Works out driving time for one event and stores it, so the reminder can allow for it.
    fn travel_for(&mut self, i: usize) {
        if self.settings.maps_key.trim().is_empty() || self.settings.home.trim().is_empty() {
            self.message = "Add a Maps key and home address in Maps settings.".into();
            return;
        }
        let location = self.events[i].location.clone();
        match travel_minutes(&self.settings.maps_key, self.settings.home.trim(), &location) {
            Ok(m) => {
                self.events[i].travel_min = m;
                self.save();
                let lb = leave_by(&self.events[i]).unwrap_or_default();
                self.message = format!("{m} min drive. Leave by {lb}.");
            }
            Err(e) => self.message = e,
        }
    }

    /// Moves the view forward or back by one unit of the current view.
    fn step(&mut self, forward: bool) {
        let d: i64 = if forward { 1 } else { -1 };
        match self.view {
            View::Day => self.selected += Duration::days(d),
            View::Week => self.selected += Duration::days(7 * d),
            View::Month | View::Year => {
                let n = if self.view == View::Year { 12 } else { 1 };
                let next = if forward {
                    self.month.checked_add_months(Months::new(n))
                } else {
                    self.month.checked_sub_months(Months::new(n))
                };
                if let Some(m) = next {
                    self.month = m;
                }
                return;
            }
        }
        self.month = self.selected.with_day(1).unwrap();
    }

    fn heading(&self) -> String {
        match self.view {
            View::Day => self.selected.format("%A, %d %B %Y").to_string(),
            View::Week => {
                let start = week_start(self.selected);
                let end = start + Duration::days(6);
                format!("{} – {}", start.format("%d %b"), end.format("%d %b %Y"))
            }
            View::Month => format!("{} {}", month_name(self.month.month(), self.settings.punjabi), self.month.year()),
            View::Year => self.month.format("%Y").to_string(),
        }
    }

    /// Events that occur on `day`, sorted by the time shown on this computer.
    fn on_day(&self, day: NaiveDate) -> Vec<(usize, Event)> {
        let mut list: Vec<(usize, Event)> = self
            .events
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, e)| e.occurs_on(day))
            .collect();
        list.sort_by(|a, b| local_time(&a.1).cmp(&local_time(&b.1)));
        list
    }

    fn month_grid(&mut self, ui: &mut egui::Ui, today: NaiveDate) {
        let width = ((ui.available_width() - 48.0) / 7.0).max(40.0);
        egui::Grid::new("month").spacing([8.0, 8.0]).show(ui, |ui| {
            for day in weekday_names(self.settings.punjabi) {
                ui.label(day);
            }
            ui.end_row();
            for (n, cell) in month_cells(self.month).into_iter().enumerate() {
                if let Some(date) = cell {
                    let first = self.events.iter().find(|e| e.occurs_on(date));
                    let mark = if first.is_some() { " *" } else { "" };
                    let mut text = egui::RichText::new(format!("{}{mark}", date.day()));
                    if let Some(e) = first {
                        text = text.color(e.category.color());
                    }
                    let mut button = egui::Button::new(text).selected(date == self.selected);
                    if date == today {
                        button = button.stroke(egui::Stroke::new(2.0, egui::Color32::ORANGE));
                    }
                    if ui.add_sized([width, 56.0], button).clicked() {
                        self.selected = date;
                        self.clear_form();
                    }
                } else {
                    ui.label("");
                }
                if n % 7 == 6 {
                    ui.end_row();
                }
            }
        });
    }

    fn week_grid(&mut self, ui: &mut egui::Ui, today: NaiveDate) {
        let pa = self.settings.punjabi;
        let start = week_start(self.selected);
        let days: Vec<NaiveDate> = (0..7).map(|i| start + Duration::days(i)).collect();
        // Gather everything first so the columns closure only needs `self` for reads.
        let columns: Vec<Vec<(usize, Event)>> = days.iter().map(|&d| self.on_day(d)).collect();
        let selected = self.selected;
        let mut clicked: Option<NaiveDate> = None;
        let mut new_here: Option<NaiveDate> = None;
        let mut moves: Vec<(usize, NaiveDate)> = Vec::new();
        ui.columns(7, |cols| {
            for (i, col) in cols.iter_mut().enumerate() {
                let day = days[i];
                let mut label = egui::RichText::new(day.format("%a %d").to_string());
                if day == today {
                    label = label.strong().color(egui::Color32::ORANGE);
                }
                let (_, dropped) = col.dnd_drop_zone::<usize, ()>(egui::Frame::none(), |ui2| {
                    ui2.horizontal(|ui2| {
                        if ui2.selectable_label(day == selected, label).clicked() {
                            clicked = Some(day);
                        }
                        if ui2.small_button("+").clicked() {
                            new_here = Some(day);
                        }
                    });
                    for (idx, e) in &columns[i] {
                        ui2.dnd_drag_source(egui::Id::new(("week", *idx)), *idx, |ui2| {
                            ui2.colored_label(e.category.color(), format!("{} {}", local_time(e), e.title));
                        });
                    }
                });
                if let Some(idx) = dropped {
                    moves.push((*idx, day));
                }
            }
        });
        if let Some(day) = clicked {
            self.selected = day;
            self.clear_form();
        }
        if let Some(day) = new_here {
            self.selected = day;
            self.clear_form();
            self.time = "09:00".into();
            self.message = tr(pa, "Fill in the form on the right and press Add.", "ਸੱਜੇ ਪਾਸੇ ਭਰ ਕੇ ਇਵੈਂਟ ਜੋੜੋ ਦਬਾਓ।").into();
        }
        for (idx, day) in moves {
            let repeating = self.events.get(idx).map(|e| e.repeat != Repeat::Never).unwrap_or(false);
            if repeating {
                self.message = tr(pa, "Repeating events: change the date in the form.", "ਦੁਹਰਾਉਣ ਵਾਲੇ ਇਵੈਂਟ: ਤਾਰੀਖ ਫਾਰਮ ਵਿੱਚ ਬਦਲੋ।").into();
            } else if let Some(ev) = self.events.get_mut(idx) {
                ev.date = day;
                self.save();
            }
        }
    }

    fn day_list(&mut self, ui: &mut egui::Ui) {
        let pa = self.settings.punjabi;
        let items = self.on_day(self.selected);
        // Dropping an event on an hour moves it there and keeps its minutes.
        let mut moved: Option<(usize, u32)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let untimed: Vec<&(usize, Event)> = items.iter().filter(|(_, e)| local_time(e).is_empty()).collect();
            if !untimed.is_empty() {
                ui.strong(tr(pa, "All day", "ਪੂਰਾ ਦਿਨ"));
                for (_, e) in untimed {
                    ui.colored_label(e.category.color(), e.title.as_str());
                }
                ui.separator();
            }
            for hour in 0..24u32 {
                let prefix = format!("{hour:02}:");
                let here: Vec<&(usize, Event)> = items
                    .iter()
                    .filter(|(_, e)| local_time(e).starts_with(&prefix))
                    .collect();
                let (_, dropped) = ui.dnd_drop_zone::<usize, ()>(egui::Frame::none(), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("{hour:02}:00"));
                        if here.is_empty() && ui.small_button("+").clicked() {
                            self.time = format!("{hour:02}:00");
                        }
                        ui.vertical(|ui| {
                            for (i, e) in here {
                                ui.dnd_drag_source(egui::Id::new(("event", *i)), *i, |ui| {
                                    ui.colored_label(e.category.color(), format!("{} {}", local_time(e), e.title));
                                });
                            }
                        });
                    });
                });
                if let Some(idx) = dropped {
                    moved = Some((*idx, hour));
                }
            }
        });
        if let Some((i, hour)) = moved {
            if let Some(ev) = self.events.get_mut(i) {
                let minute = if ev.time.len() == 5 { ev.time[3..].to_string() } else { "00".to_string() };
                ev.time = format!("{hour:02}:{minute}");
                self.save();
            }
        }
    }

    fn year_grid(&mut self, ui: &mut egui::Ui) {
        let year = self.month.year();
        egui::Grid::new("year").spacing([12.0, 12.0]).show(ui, |ui| {
            for m in 1..=12u32 {
                let first = NaiveDate::from_ymd_opt(year, m, 1).unwrap();
                let count = first
                    .iter_days()
                    .take_while(|d| d.month() == m)
                    .filter(|d| self.events.iter().any(|e| e.occurs_on(*d)))
                    .count();
                let days_label = tr(self.settings.punjabi, "days with events", "ਦਿਨ ਇਵੈਂਟ ਨਾਲ");
                let text = format!("{}\n{} {}", month_name(m, self.settings.punjabi), count, days_label);
                if ui.add_sized([170.0, 60.0], egui::Button::new(text)).clicked() {
                    self.month = first;
                    self.selected = first;
                    self.view = View::Month;
                    self.clear_form();
                }
                if m % 4 == 0 {
                    ui.end_row();
                }
            }
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        let pa = self.settings.punjabi;
        let today = Local::now().date_naive();
        // eframe shows the window after the first frame, so hide a little later.
        if self.frames < 3 {
            self.frames += 1;
            ctx.request_repaint();
            if self.frames == 3 && self.start_hidden && self.tray.is_some() {
                hide_window(self.hwnd);
            }
        }
        // Without a tray icon the close button really closes.
        if self.tray.is_some() && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            hide_window(self.hwnd);
        }
        self.reminders(ctx);
        self.confirm_delete(ctx);

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("<").clicked() {
                    self.step(false);
                }
                ui.heading(self.heading());
                if ui.button(">").clicked() {
                    self.step(true);
                }
                if ui.button(tr(pa, "Today", "ਅੱਜ")).clicked() {
                    self.month = today.with_day(1).unwrap();
                    self.selected = today;
                    self.clear_form();
                }
                for (v, text) in [
                    (View::Day, tr(pa, "Day", "ਦਿਨ")),
                    (View::Week, tr(pa, "Week", "ਹਫ਼ਤਾ")),
                    (View::Month, tr(pa, "Month", "ਮਹੀਨਾ")),
                    (View::Year, tr(pa, "Year", "ਸਾਲ")),
                ] {
                    ui.selectable_value(&mut self.view, v, text);
                }
                ui.checkbox(&mut self.dark, tr(pa, "Dark mode", "ਡਾਰਕ ਮੋਡ"));
                if ui.checkbox(&mut self.settings.punjabi, tr(pa, "Punjabi", "ਪੰਜਾਬੀ")).changed() {
                    self.save_settings();
                }
                ui.separator();
                if ui.button(tr(pa, "Backup", "ਬੈਕਅੱਪ")).clicked() {
                    self.export(false);
                }
                if ui.button(tr(pa, "Restore", "ਰੀਸਟੋਰ")).clicked() {
                    self.restore();
                }
                if ui.button(tr(pa, "Export .ics", "Export .ics")).clicked() {
                    self.export(true);
                }
                if ui.button(tr(pa, "Import .ics", "Import .ics")).clicked() {
                    self.import();
                }
                let mut autostart = self.autostart;
                if ui.checkbox(&mut autostart, tr(pa, "Start with Windows", "ਵਿੰਡੋਜ਼ ਨਾਲ ਸ਼ੁਰੂ ਕਰੋ")).changed() {
                    self.set_autostart(autostart);
                }
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.label(&self.message);
        });

        egui::SidePanel::right("events").exact_width(320.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().id_salt("side").show(ui, |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(tr(pa, "Search: word, cat:Work, loc:Amritsar, date:2026-03", "ਖੋਜ: ਸ਼ਬਦ, cat:Work, loc:ਅੰਮ੍ਰਿਤਸਰ, date:2026-03")));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.quick).hint_text(tr(
                    pa,
                    "e.g. kal shaam 5 vaje Mom nu phone",
                    "ਜਿਵੇਂ: ਕੱਲ੍ਹ ਸ਼ਾਮ 5 ਵਜੇ Mom ਨੂੰ ਫੋਨ",
                )));
                if ui.small_button(tr(pa, "Add", "ਜੋੜੋ")).clicked() {
                    self.quick_add();
                }
            });
            let query = self.search.trim().to_lowercase();
            if !query.is_empty() {
                let found: Vec<Event> = self
                    .events
                    .iter()
                    .filter(|e| matches_search(e, &query))
                    .cloned()
                    .collect();
                egui::ScrollArea::vertical().id_salt("found").max_height(90.0).show(ui, |ui| {
                    for e in found {
                        if ui.link(format!("{} {}", e.date.format("%d-%m-%Y"), e.title)).clicked() {
                            self.selected = e.date;
                            self.month = e.date.with_day(1).unwrap();
                            self.clear_form();
                        }
                    }
                });
            }
            ui.separator();
            ui.heading(self.selected.format("%d %B %Y").to_string());
            let list = self.on_day(self.selected);
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for (i, e) in list {
                    ui.horizontal_wrapped(|ui| {
                        let mut text = format!("{} {}", local_time(&e), e.title);
                        if e.travel_min > 0 {
                            if let Some(lb) = leave_by(&e) {
                                text.push_str(&format!(" (leave {lb})"));
                            }
                        }
                        if !e.timezone.is_empty() {
                            text.push_str(&format!(" [{}]", e.timezone));
                        }
                        ui.colored_label(e.category.color(), text);
                        if ui.small_button(tr(pa, "Edit", "ਸੋਧੋ")).clicked() {
                            self.editing = Some(i);
                            self.time = e.time.clone();
                            self.title = e.title.clone();
                            self.repeat = e.repeat;
                            self.remind = e.remind;
                            self.before = e.before;
                            self.category = e.category;
                            self.zone = e.timezone.clone();
                            self.location = e.location.clone();
                            self.attendees = e.attendees.clone();
                        }
                        if !e.location.is_empty() && ui.small_button(tr(pa, "Travel", "ਸਫ਼ਰ")).clicked() {
                            self.travel_for(i);
                        }
                        if ui.small_button(tr(pa, "Delete", "ਮਿਟਾਓ")).clicked() {
                            self.pending_delete = Some(i);
                        }
                    });
                }
            });
            ui.separator();
            ui.add(egui::TextEdit::singleline(&mut self.title).hint_text(tr(pa, "Event title", "ਇਵੈਂਟ ਦਾ ਨਾਮ")));
            ui.add(egui::TextEdit::singleline(&mut self.time).hint_text(tr(pa, "Time HH:MM (optional)", "ਸਮਾਂ HH:MM (ਵਿਕਲਪਿਕ)")));
            ui.add(egui::TextEdit::singleline(&mut self.zone).hint_text(tr(pa, "Time zone, e.g. Asia/Kolkata (optional)", "ਸਮਾ ਖੇਤਰ, ਜਿਵੇਂ Asia/Kolkata (ਵਿਕਲਪਿਕ)")));
            ui.add(egui::TextEdit::singleline(&mut self.location).hint_text(tr(pa, "Location (optional)", "ਥਾਂ (ਵਿਕਲਪਿਕ)")));
            ui.add(egui::TextEdit::singleline(&mut self.attendees).hint_text(tr(pa, "Invitees, comma-separated emails (optional)", "ਸੱਦੇ ਗਏ ਲੋਕ, ਈਮੇਲ ਕਾਮੇ ਨਾਲ (ਵਿਕਲਪਿਕ)")));
            ui.horizontal(|ui| {
                if ui.small_button(tr(pa, "Travel time", "ਸਫ਼ਰ ਦਾ ਸਮਾਂ")).clicked() {
                    self.check_travel();
                }
            });
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.repeat, Repeat::Never, tr(pa, "Once", "ਇੱਕ ਵਾਰ"));
                ui.radio_value(&mut self.repeat, Repeat::Weekly, tr(pa, "Weekly", "ਹਫ਼ਤਾਵਾਰੀ"));
                ui.radio_value(&mut self.repeat, Repeat::Monthly, tr(pa, "Monthly", "ਮਹੀਨਾਵਾਰੀ"));
                ui.radio_value(&mut self.repeat, Repeat::Yearly, tr(pa, "Yearly", "ਸਾਲਾਨਾ"));
            });
            ui.checkbox(&mut self.remind, tr(pa, "Remind me", "ਯਾਦ ਦਿਵਾਓ"));
            ui.horizontal_wrapped(|ui| {
                for (minutes, text) in [
                    (0, tr(pa, "At time", "ਸਮੇਂ ਤੇ")),
                    (10, tr(pa, "10 min", "10 ਮਿੰਟ")),
                    (60, tr(pa, "1 hour", "1 ਘੰਟਾ")),
                    (1440, tr(pa, "1 day", "1 ਦਿਨ")),
                    (4320, tr(pa, "3 days", "3 ਦਿਨ")),
                    (10080, tr(pa, "1 week", "1 ਹਫ਼ਤਾ")),
                ] {
                    ui.radio_value(&mut self.before, minutes, text);
                }
            });
            ui.horizontal_wrapped(|ui| {
                for c in Category::ALL {
                    ui.radio_value(&mut self.category, c, egui::RichText::new(c.name(pa)).color(c.color()));
                }
            });
            let label = if self.editing.is_some() {
                tr(pa, "Update event", "ਬਦਲਾਅ ਸੇਵ ਕਰੋ")
            } else {
                tr(pa, "Add event", "ਇਵੈਂਟ ਜੋੜੋ")
            };
            if ui.button(label).clicked() {
                self.submit();
            }
            ui.separator();
            ui.collapsing(tr(pa, "Maps settings", "ਨਕਸ਼ੇ ਦੀਆਂ ਸੈਟਿੰਗਾਂ"), |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.settings.maps_key)
                        .password(true)
                        .hint_text(tr(pa, "Google Maps API key", "Google Maps API key")),
                );
                ui.add(egui::TextEdit::singleline(&mut self.settings.home).hint_text(tr(pa, "Home address", "ਘਰ ਦਾ ਪਤਾ")));
                if ui.button(tr(pa, "Save settings", "ਸੈਟਿੰਗਾਂ ਸੇਵ ਕਰੋ")).clicked() {
                    self.save_settings();
                }
            });
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| match self.view {
            View::Month => self.month_grid(ui, today),
            View::Week => self.week_grid(ui, today),
            View::Day => self.day_list(ui),
            View::Year => self.year_grid(ui),
        });
    }
}

/// Weekday headers, Monday first.
/// Month names, in Punjabi or English.
fn month_name(month: u32, pa: bool) -> &'static str {
    let idx = (month as usize).saturating_sub(1).min(11);
    if pa {
        ["ਜਨਵਰੀ", "ਫ਼ਰਵਰੀ", "ਮਾਰਚ", "ਅਪ੍ਰੈਲ", "ਮਈ", "ਜੂਨ", "ਜੁਲਾਈ", "ਅਗਸਤ", "ਸਤੰਬਰ", "ਅਕਤੂਬਰ", "ਨਵੰਬਰ", "ਦਸੰਬਰ"][idx]
    } else {
        ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"][idx]
    }
}

/// Search words: plain words match title, location or invitees; `cat:`, `loc:` and `date:` narrow it.
/// Every word must match. `query` is already lowercase.
fn matches_search(e: &Event, query: &str) -> bool {
    query.split_whitespace().all(|word| {
        if let Some(c) = word.strip_prefix("cat:") {
            e.category.name(false).to_lowercase().contains(c) || e.category.name(true).contains(c)
        } else if let Some(l) = word.strip_prefix("loc:") {
            e.location.to_lowercase().contains(l)
        } else if let Some(d) = word.strip_prefix("date:") {
            e.date.to_string().contains(d)
        } else {
            e.title.to_lowercase().contains(word)
                || e.location.to_lowercase().contains(word)
                || e.attendees.to_lowercase().contains(word)
        }
    })
}

fn weekday_names(pa: bool) -> [&'static str; 7] {
    if pa {
        ["ਸੋਮ", "ਮੰਗਲ", "ਬੁਧ", "ਵੀਰ", "ਸ਼ੁਕਰ", "ਸ਼ਨਿ", "ਐਤ"]
    } else {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    }
}

/// Picks the Punjabi or English text for a label.
fn tr(pa: bool, en: &'static str, punjabi: &'static str) -> &'static str {
    if pa { punjabi } else { en }
}

/// Parses "5", "5:30", "5pm" or "9am" into hour, minute and an optional am/pm flag.
fn parse_clock(tok: &str) -> Option<(u32, u32, Option<bool>)> {
    let (body, marker) = if let Some(b) = tok.strip_suffix("pm") {
        (b, Some(true))
    } else if let Some(b) = tok.strip_suffix("am") {
        (b, Some(false))
    } else {
        (tok, None)
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h, m),
        None => (body, "0"),
    };
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    Some((h, m, marker))
}

/// Reads a short sentence such as "kal shaam 5 vaje Mom nu phone" into a date, time and title.
fn parse_quick(input: &str, today: NaiveDate) -> Option<(NaiveDate, String, String)> {
    let mut date = today;
    let mut hour_min: Option<(u32, u32)> = None;
    let mut pm: Option<bool> = None;
    let mut title: Vec<&str> = Vec::new();
    for tok in input.split_whitespace() {
        let low = tok.to_lowercase();
        let low = low.as_str();
        if ["kal", "tomorrow", "ਕੱਲ੍ਹ", "ਕੱਲ"].contains(&low) {
            date = today + Duration::days(1);
            continue;
        }
        if ["parson", "ਪਰਸੋਂ"].contains(&low) {
            date = today + Duration::days(2);
            continue;
        }
        if ["aaj", "today", "ਅੱਜ"].contains(&low) {
            continue;
        }
        if ["shaam", "sham", "raat", "ਸ਼ਾਮ", "ਰਾਤ"].contains(&low) {
            pm = Some(true);
            continue;
        }
        if ["subah", "savere", "sawere", "ਸਵੇਰੇ", "ਸਵੇਰ"].contains(&low) {
            pm = Some(false);
            continue;
        }
        if ["vaje", "baje", "ਵਜੇ", "ਵਜ"].contains(&low) {
            continue;
        }
        if hour_min.is_none() {
            if let Some((h, m, marker)) = parse_clock(low) {
                hour_min = Some((h, m));
                if marker.is_some() {
                    pm = marker;
                }
                continue;
            }
        }
        title.push(tok);
    }
    let title = title.join(" ");
    if title.is_empty() {
        return None;
    }
    let time = match hour_min {
        Some((h, m)) => {
            // Without am/pm, small hours in the day are read as evening (5 means 17:00).
            let h = match pm {
                Some(true) if h < 12 => h + 12,
                Some(false) if h == 12 => 0,
                None if (1..=6).contains(&h) => h + 12,
                _ => h,
            };
            format!("{h:02}:{m:02}")
        }
        None => String::new(),
    };
    Some((date, time, title))
}

/// The time to leave so the travel time is covered.
fn leave_by(e: &Event) -> Option<String> {
    let start = NaiveTime::parse_from_str(&local_time(e), "%H:%M").ok()?;
    Some((start - Duration::minutes(e.travel_min.into())).format("%H:%M").to_string())
}

fn main() -> eframe::Result {
    let Ok(_lock) = lock() else {
        return Ok(()); // already running
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 680.0])
            .with_min_inner_size([960.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(TITLE, options, Box::new(|cc| {
        install_gurmukhi_font(&cc.egui_ctx);
        let mut app = App::new();
        app.hwnd = window();
        if app.hwnd != 0 {
            match make_tray(app.hwnd) {
                Ok(tray) => {
                    app.tray = Some(tray);
                    watch_reminders(app.hwnd, cc.egui_ctx.clone());
                }
                Err(e) => app.message = format!("No tray icon: {e}"),
            }
        }
        Ok(Box::new(app))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn leap_february() {
        let cells = month_cells(NaiveDate::from_ymd_opt(2028, 2, 10).unwrap());
        assert_eq!(cells.iter().flatten().count(), 29);
        assert_eq!(cells.iter().take_while(|c| c.is_none()).count(), 1);
    }

    #[test]
    fn repeats_and_old_data() {
        let old = r#"{"date":"2028-02-29","time":"","title":"x"}"#;
        let mut e: Event = serde_json::from_str(old).unwrap();
        assert!(e.repeat == Repeat::Never && !e.remind);
        assert!(e.timezone.is_empty() && e.location.is_empty());
        e.repeat = Repeat::Yearly;
        assert!(e.occurs_on(day(2029, 2, 28)));
        assert!(!e.occurs_on(day(2027, 2, 28)));
        e.repeat = Repeat::Weekly;
        assert!(e.occurs_on(day(2028, 3, 7)));
    }

    #[test]
    fn monthly_early_reminder_and_import() {
        let ics = "BEGIN:VEVENT\r\nDTSTART:20260131T090000\r\nRRULE:FREQ=MONTHLY\r\nSUMMARY:Rent\\, home\r\nEND:VEVENT\r\n";
        let (list, simplified) = from_ics(ics);
        assert_eq!((list.len(), simplified), (1, 0));
        let mut e = list[0].clone();
        assert_eq!(e.title, "Rent, home");
        let feb = day(2026, 2, 28);
        assert!(e.occurs_on(feb));
        e.remind = true;
        e.before = 1440;
        let now = day(2026, 2, 27).and_hms_opt(9, 0, 0).unwrap();
        assert!(e.due(now) == Some(feb));
    }

    #[test]
    fn time_check() {
        assert!(valid_time(""));
        assert!(valid_time("09:30"));
        assert!(!valid_time("25:00"));
    }

    #[test]
    fn week_starts_on_monday() {
        // 29 December 2026 is a Tuesday, so its week starts on 28 December.
        assert_eq!(week_start(day(2026, 12, 29)), day(2026, 12, 28));
        assert_eq!(week_start(day(2026, 12, 28)), day(2026, 12, 28));
    }

    #[test]
    fn time_zone_conversion() {
        // 09:00 in Kolkata (UTC+05:30) is 03:30 UTC.
        let utc = to_utc(day(2026, 3, 1), "09:00", "Asia/Kolkata").unwrap();
        assert_eq!(utc, day(2026, 3, 1).and_hms_opt(3, 30, 0).unwrap());
        assert!(valid_zone("") && valid_zone("Asia/Kolkata"));
        assert!(!valid_zone("Mars/Base"));
        assert!(to_utc(day(2026, 3, 1), "09:00", "Mars/Base").is_none());
    }

    #[test]
    fn ics_keeps_zone_and_invitees() {
        let e = Event {
            date: day(2026, 3, 1),
            time: "09:00".into(),
            title: "Standup".into(),
            repeat: Repeat::Never,
            remind: false,
            before: 0,
            category: Category::Work,
            timezone: "Asia/Kolkata".into(),
            location: "Office".into(),
            attendees: "a@example.com, b@example.com".into(),
            travel_min: 0,
        };
        let text = to_ics(&[e]);
        assert!(text.contains("DTSTART;TZID=Asia/Kolkata:20260301T090000"));
        assert!(text.contains("ATTENDEE:mailto:a@example.com"));
        let (back, _) = from_ics(&text);
        assert_eq!(back[0].timezone, "Asia/Kolkata");
        assert_eq!(back[0].time, "09:00");
        assert_eq!(back[0].attendees, "a@example.com,b@example.com");
        assert_eq!(back[0].location, "Office");
    }

    #[test]
    fn quick_add_reads_day_time_and_title() {
        let today = day(2026, 12, 29);
        let (d, t, title) = parse_quick("kal shaam 5 vaje Mom nu phone", today).unwrap();
        assert_eq!(d, day(2026, 12, 30));
        assert_eq!(t, "17:00");
        assert_eq!(title, "Mom nu phone");
        let (d, t, title) = parse_quick("tomorrow 9am call bank", today).unwrap();
        assert_eq!((d, t.as_str(), title.as_str()), (day(2026, 12, 30), "09:00", "call bank"));
        assert!(parse_quick("kal", today).is_none());
    }

    #[test]
    fn leave_early_for_travel() {
        let mut e: Event = serde_json::from_str(r#"{"date":"2026-03-01","time":"09:00","title":"x"}"#).unwrap();
        assert_eq!(leave_by(&e).as_deref(), Some("09:00"));
        e.travel_min = 25;
        assert_eq!(leave_by(&e).as_deref(), Some("08:35"));
    }

    #[test]
    fn url_encoding() {
        assert_eq!(encode("a b&c"), "a%20b%26c");
        assert_eq!(encode("Amritsar-1"), "Amritsar-1");
    }
}
