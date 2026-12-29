#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use chrono::{Datelike, Local, Months, NaiveDate, NaiveTime};
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::{fs, io::ErrorKind, path::PathBuf};

#[derive(Serialize, Deserialize, Clone)]
struct Event {
    date: NaiveDate,
    time: String,
    title: String,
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
    }

    fn submit(&mut self) {
        let title = self.title.trim().to_string();
        let time = self.time.trim().to_string();
        if title.is_empty() || !valid_time(&time) {
            self.message = "Enter a title; time must be HH:MM or empty.".into();
            return;
        }
        let event = Event { date: self.selected, time, title };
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
            });
        });

        egui::TopBottomPanel::bottom("status").show(ctx, |ui| {
            ui.label(&self.message);
        });

        egui::SidePanel::right("events").exact_width(280.0).show(ctx, |ui| {
            ui.heading(self.selected.format("%d %B %Y").to_string());
            let mut list: Vec<(usize, Event)> = self
                .events
                .iter()
                .cloned()
                .enumerate()
                .filter(|(_, e)| e.date == self.selected)
                .collect();
            list.sort_by(|a, b| a.1.time.cmp(&b.1.time));
            let mut delete = None;
            egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for (i, e) in list {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("{} {}", e.time, e.title));
                        if ui.small_button("Edit").clicked() {
                            self.editing = Some(i);
                            self.time = e.time.clone();
                            self.title = e.title.clone();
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
                        let has = self.events.iter().any(|e| e.date == date);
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
            .with_inner_size([900.0, 560.0])
            .with_min_inner_size([760.0, 480.0]),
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
    fn time_check() {
        assert!(valid_time(""));
        assert!(valid_time("09:30"));
        assert!(!valid_time("25:00"));
    }
}
