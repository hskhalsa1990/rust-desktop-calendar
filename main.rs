#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::{Datelike, Local, Months, NaiveDate, NaiveTime};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Default)]
enum Repeat {
    #[default]
    Never,
    Weekly,
    Yearly,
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
}

impl Event {
    fn occurs_on(&self, day: NaiveDate) -> bool {
        if day < self.date {
            return false;
        }
        match self.repeat {
            Repeat::Never => day == self.date,
            Repeat::Weekly => day.weekday() == self.date.weekday(),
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
            Ok(t) => format!("DTSTART:{}T{}", e.date.format("%Y%m%d"), t.format("%H%M%S")),
            Err(_) => format!("DTSTART;VALUE=DATE:{}", e.date.format("%Y%m%d")),
        };
        let rule = match e.repeat {
            Repeat::Never => "",
            Repeat::Weekly => "RRULE:FREQ=WEEKLY\r\n",
            Repeat::Yearly => "RRULE:FREQ=YEARLY\r\n",
        };
        out += &format!(
            "BEGIN:VEVENT\r\nUID:{i}-{stamp}@rustcalendar\r\nDTSTAMP:{stamp}\r\n{start}\r\n{rule}SUMMARY:{title}\r\nEND:VEVENT\r\n"
        );
    }
    out + "END:VCALENDAR\r\n"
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

/// Empty time is allowed; otherwise it must be HH:MM.
fn valid_time(t: &str) -> bool {
    t.is_empty() || NaiveTime::parse_from_str(t, "%H:%M").is_ok()
}

fn data_file() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RustCalendar").join("events.json")
}

struct App {
    month: NaiveDate,
    selected: NaiveDate,
    events: Vec<Event>,
    time: String,
    title: String,
    editing: Option<usize>,
    dark: bool,
    can_save: bool,
    message: String,
    repeat: Repeat,
    remind: bool,
    search: String,
    dismissed: Vec<(NaiveDate, Event)>,
    alerted: usize,
}

impl App {
    fn new() -> Self {
        let today = Local::now().date_naive();
        let mut app = App {
            month: today.with_day(1).unwrap(),
            selected: today,
            events: Vec::new(),
            time: String::new(),
            title: String::new(),
            editing: None,
            dark: true,
            can_save: true,
            message: String::new(),
            repeat: Repeat::Never,
            remind: false,
            search: String::new(),
            dismissed: Vec::new(),
            alerted: 0,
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

    fn clear_form(&mut self) {
        self.time.clear();
        self.title.clear();
        self.editing = None;
        self.repeat = Repeat::Never;
        self.remind = false;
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
        let now = Local::now();
        let today = now.date_naive();
        let clock = now.format("%H:%M").to_string();
        let due: Vec<Event> = self
            .events
            .iter()
            .filter(|e| e.remind && e.occurs_on(today))
            .filter(|e| e.time.is_empty() || NaiveTime::parse_from_str(&e.time, "%H:%M").is_ok_and(|t| t <= now.time()))
            .filter(|e| !self.dismissed.contains(&(today, (*e).clone())))
            .cloned()
            .collect();
        if due.len() > self.alerted {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Critical,
            ));
        }
        self.alerted = due.len();
        if !due.is_empty() {
            egui::Window::new("Reminder").collapsible(false).show(ctx, |ui| {
                ui.label(format!("Now {clock}"));
                for e in due {
                    ui.horizontal(|ui| {
                        ui.label(format!("{} {}", e.time, e.title));
                        if ui.button("Dismiss").clicked() {
                            self.dismissed.push((today, e.clone()));
                        }
                    });
                }
            });
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(15));
    }

    fn submit(&mut self) {
        let title = self.title.trim().to_string();
        let time = self.time.trim().to_string();
        if title.is_empty() || !valid_time(&time) {
            self.message = "Enter a title; time must be HH:MM or empty.".into();
            return;
        }
        // Editing a repeating event keeps the date the series started on.
        let date = match self.editing {
            Some(i) if self.events[i].repeat != Repeat::Never => self.events[i].date,
            _ => self.selected,
        };
        let event = Event { date, time, title, repeat: self.repeat, remind: self.remind };
        match self.editing {
            Some(i) => self.events[i] = event,
            None => self.events.push(event),
        }
        self.clear_form();
        self.save();
    }

    fn shift_month(&mut self, forward: bool) {
        let step = Months::new(1);
        let next = if forward {
            self.month.checked_add_months(step)
        } else {
            self.month.checked_sub_months(step)
        };
        if let Some(m) = next {
            self.month = m;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        let today = Local::now().date_naive();
        self.reminders(ctx);

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if ui.button("<").clicked() {
                    self.shift_month(false);
                }
                ui.heading(self.month.format("%B %Y").to_string());
                if ui.button(">").clicked() {
                    self.shift_month(true);
                }
                if ui.button("Today").clicked() {
                    self.month = today.with_day(1).unwrap();
                    self.selected = today;
                    self.clear_form();
                }
                ui.checkbox(&mut self.dark, "Dark mode");
                ui.separator();
                if ui.button("Backup").clicked() {
                    self.export(false);
                }
                if ui.button("Restore").clicked() {
                    self.restore();
                }
                if ui.button("Export .ics").clicked() {
                    self.export(true);
                }
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.label(&self.message);
        });

        egui::SidePanel::right("events").exact_width(280.0).show(ctx, |ui| {
            ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("Search events"));
            let query = self.search.trim().to_lowercase();
            if !query.is_empty() {
                let found: Vec<Event> = self
                    .events
                    .iter()
                    .filter(|e| e.title.to_lowercase().contains(&query))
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
            let mut list: Vec<(usize, Event)> = self
                .events
                .iter()
                .cloned()
                .enumerate()
                .filter(|(_, e)| e.occurs_on(self.selected))
                .collect();
            list.sort_by(|a, b| a.1.time.cmp(&b.1.time));
            let mut delete = None;
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for (i, e) in list {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{} {}", e.time, e.title));
                        if ui.small_button("Edit").clicked() {
                            self.editing = Some(i);
                            self.time = e.time.clone();
                            self.title = e.title.clone();
                            self.repeat = e.repeat;
                            self.remind = e.remind;
                        }
                        if ui.small_button("Delete").clicked() {
                            delete = Some(i);
                        }
                    });
                }
            });
            if let Some(i) = delete {
                self.events.remove(i);
                self.clear_form();
                self.save();
            }
            ui.separator();
            ui.add(egui::TextEdit::singleline(&mut self.title).hint_text("Event title"));
            ui.add(egui::TextEdit::singleline(&mut self.time).hint_text("Time HH:MM (optional)"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.repeat, Repeat::Never, "Once");
                ui.radio_value(&mut self.repeat, Repeat::Weekly, "Weekly");
                ui.radio_value(&mut self.repeat, Repeat::Yearly, "Yearly");
            });
            ui.checkbox(&mut self.remind, "Remind me");
            let label = if self.editing.is_some() { "Update event" } else { "Add event" };
            if ui.button(label).clicked() {
                self.submit();
            }
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            let width = ((ui.available_width() - 48.0) / 7.0).max(40.0);
            egui::Grid::new("month").spacing([8.0, 8.0]).show(ui, |ui| {
                for day in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"] {
                    ui.label(day);
                }
                ui.end_row();
                for (n, cell) in month_cells(self.month).into_iter().enumerate() {
                    if let Some(date) = cell {
                        let has = self.events.iter().any(|e| e.occurs_on(date));
                        let mark = if has { " *" } else { "" };
                        let mut button = egui::Button::new(format!("{}{mark}", date.day()))
                            .selected(date == self.selected);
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
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 640.0])
            .with_min_inner_size([900.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("Rust Calendar", options, Box::new(|_cc| Ok(Box::new(App::new()))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_february() {
        let cells = month_cells(NaiveDate::from_ymd_opt(2028, 2, 10).unwrap());
        assert_eq!(cells.iter().flatten().count(), 29);
        assert_eq!(cells.iter().take_while(|c| c.is_none()).count(), 1);
    }

    #[test]
    fn repeats_and_old_data() {
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let old = r#"{"date":"2028-02-29","time":"","title":"x"}"#;
        let mut e: Event = serde_json::from_str(old).unwrap();
        assert!(e.repeat == Repeat::Never && !e.remind);
        e.repeat = Repeat::Yearly;
        assert!(e.occurs_on(day(2029, 2, 28)));
        assert!(!e.occurs_on(day(2027, 2, 28)));
        e.repeat = Repeat::Weekly;
        assert!(e.occurs_on(day(2028, 3, 7)));
    }

    #[test]
    fn time_check() {
        assert!(valid_time(""));
        assert!(valid_time("09:30"));
        assert!(!valid_time("25:00"));
    }
}
