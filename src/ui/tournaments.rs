use crate::{
    state::{AppState, Config},
    tournaments::{Event, Snapshot},
};
use eframe::egui::{self, Color32, RichText, Ui};
use jiff::{Timestamp, civil::Time, tz::TimeZone};
use std::{sync::atomic::Ordering, time::Duration};

const ACCENT: Color32 = Color32::from_rgb(111, 216, 235);
const MUTED: Color32 = Color32::from_rgb(166, 184, 205);
const REGIONS: &[(&str, &str)] = &[
    ("", "Service default"),
    ("USE", "US East"),
    ("USC", "US Central"),
    ("USW", "US West"),
    ("EU", "Europe"),
    ("SAM", "South America"),
    ("OCE", "Oceania"),
    ("ME", "Middle East"),
    ("ASM", "Asia (ASM)"),
    ("ASC", "Asia (ASC)"),
    ("JPN", "Japan"),
    ("IND", "India"),
    ("SAF", "South Africa"),
];

fn clock_time(time: Time, twelve_hour: bool) -> String {
    time.strftime(if twelve_hour { "%-I:%M %p" } else { "%H:%M" })
        .to_string()
}

fn countdown(seconds: i64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours >= 24 {
        format!("{}d {}h {minutes:02}m", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("{hours}h {minutes:02}m {seconds:02}s")
    } else {
        format!("{minutes}m {seconds:02}s")
    }
}

pub(super) fn render(ui: &mut Ui, state: &AppState, config: &mut Config, changed: &mut bool) {
    let service = &state.tournaments;
    service.viewing.store(true, Ordering::Relaxed);
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    let data = service.snapshot.load();
    ui.heading("Upcoming tournaments");
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Time format");
        let clock = &mut config.tournament_12_hour_clock;
        *changed |= ui
            .selectable_value(clock, true, "12-hour (2:30 PM)")
            .changed();
        *changed |= ui
            .selectable_value(clock, false, "24-hour (14:30)")
            .changed();
    });
    let zone = TimeZone::system();
    let local_time = |time: Timestamp| time.to_zoned(zone.clone()).datetime();
    let clock = |time: Time| clock_time(time, config.tournament_12_hour_clock);
    ui.horizontal_wrapped(|ui| {
        ui.label("Schedule region");
        let region = &mut config.tournament_region;
        let selected = REGIONS
            .iter()
            .find(|(id, _)| id == region)
            .map_or(region.as_str(), |(_, name)| *name);
        egui::ComboBox::from_id_salt("schedule_region")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for &(id, name) in REGIONS {
                    *changed |= ui.selectable_value(region, id.to_owned(), name).changed();
                }
            });
        if ui
            .add_enabled(
                !data.loading && data.retry_ready(),
                egui::Button::new("Refresh"),
            )
            .clicked()
        {
            service.refresh.store(true, Ordering::Relaxed);
        }
        if data.loading {
            ui.spinner();
        }
        if data.requested == *region
            && let Some(time) = data.updated
        {
            ui.colored_label(
                MUTED,
                format!(
                    "{} · Updated {}",
                    data.region,
                    clock(local_time(time).time())
                ),
            );
        }
    });
    *changed |= ui
        .checkbox(
            &mut config.tournament_reminders,
            "Show HUD reminders 15 and 5 minutes before each start",
        )
        .changed();
    ui.colored_label(
        MUTED,
        "Local times · Reminders appear when the lobby HUD is visible and settings are closed.",
    );
    ui.add_space(10.0);
    if data.requested != config.tournament_region
        || (data.updated.is_none() && data.error.is_none())
    {
        ui.label("Loading schedule…");
        return;
    }
    if let Some(error) = data.error {
        ui.colored_label(ui.visuals().warn_fg_color, error);
        if data.updated.is_none() {
            return;
        }
        ui.label("Showing the last available schedule. Reminders are paused.");
    }
    let now = Timestamp::now();
    let mut upcoming = data.events.iter().filter(|event| event.start > now);
    let Some(first) = upcoming.next() else {
        ui.label("No upcoming tournaments are scheduled for this region.");
        return;
    };
    let next_start = local_time(first.start);
    egui::Frame::new()
        .fill(Color32::from_rgb(23, 42, 56))
        .inner_margin(14.0)
        .corner_radius(8.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ACCENT, "NEXT UP");
                ui.colored_label(
                    MUTED,
                    format!(
                        "{} · {}",
                        next_start.strftime("%a, %b %-d"),
                        clock(next_start.time())
                    ),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.heading(RichText::new(&first.label).color(Color32::WHITE));
                ui.label(
                    RichText::new(format!("in {}", countdown(remaining(first, now))))
                        .color(ACCENT)
                        .strong(),
                );
            });
        });
    let mut day = None;
    for event in upcoming {
        let start = local_time(event.start);
        let date = start.date();
        if day != Some(date) {
            day = Some(date);
            ui.add_space(12.0);
            ui.strong(date.strftime("%A, %B %-d").to_string());
            ui.separator();
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(clock(start.time())).color(ACCENT).monospace());
            ui.add_space(10.0);
            ui.strong(&event.label);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.colored_label(MUTED, countdown(remaining(event, now)));
            });
        });
    }
}

fn remaining(event: &Event, now: Timestamp) -> i64 {
    event.start.as_second() - now.as_second()
}

// The same time window drives both renderers so a backend switch cannot restart a notice.
fn due<'a>(data: &'a Snapshot, region: &str, now: Timestamp) -> Option<(i64, &'a str)> {
    if data.requested != region || data.error.is_some() {
        return None;
    }
    data.events.iter().find_map(|event| {
        let seconds = remaining(event, now);
        [5, 15]
            .into_iter()
            .find(|minutes| (0..15).contains(&(minutes * 60 - seconds)))
            .map(|minutes| (minutes, event.label.as_str()))
    })
}

pub(super) fn reminder(ctx: &egui::Context, state: &AppState) {
    let config = state.system.config.load();
    if !config.tournament_reminders
        || config.layout_mode
        || state.flags.is_settings_visible.load(Ordering::Relaxed)
    {
        return;
    }
    let data = state.tournaments.snapshot.load();
    let Some((minutes, label)) = due(&data, &config.tournament_region, Timestamp::now()) else {
        return;
    };
    egui::Area::new("tournament_reminder".into())
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -42.0))
        .interactable(false)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(20, 28, 38, 240))
                .inner_margin(12.0)
                .corner_radius(8.0)
                .show(ui, |ui| {
                    ui.set_max_width(360.0);
                    ui.colored_label(
                        ACCENT,
                        format!("Tournament in {minutes} minutes · {}", data.region),
                    );
                    ui.strong(label);
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_windows_follow_event_start_and_ignore_old_region_or_failed_refresh() {
        let mut data = Snapshot::sample();
        let start = data.events[0].start;
        let at = |seconds| start - jiff::SignedDuration::from_secs(seconds);
        for minutes in [5, 15] {
            let seconds = minutes * 60;
            assert_eq!(due(&data, "", at(seconds + 1)), None);
            assert_eq!(due(&data, "", at(seconds)), Some((minutes, "2v2 Soccar")));
            assert_eq!(
                due(&data, "", at(seconds - 14)),
                Some((minutes, "2v2 Soccar"))
            );
            assert_eq!(due(&data, "", at(seconds - 15)), None);
        }
        assert_eq!(due(&data, "", start), Some((15, "2v2 Soccar (2nd Chance)")));
        assert_eq!(due(&data, "EU", at(300)), None);
        data.error = Some("Offline");
        assert_eq!(due(&data, "", at(300)), None);
    }

    #[test]
    fn reminders_use_elapsed_time_across_both_daylight_saving_transitions() {
        let mut data = Snapshot::default();
        for (now, start) in [
            ("2026-03-08T01:55:00-08:00", "2026-03-08T03:10:00-07:00"),
            ("2026-11-01T01:55:00-07:00", "2026-11-01T01:10:00-08:00"),
        ] {
            data.events = [Event {
                start: start.parse().unwrap(),
                label: "Soccar".into(),
            }]
            .into();
            assert_eq!(due(&data, "", now.parse().unwrap()), Some((15, "Soccar")));
        }
    }

    #[test]
    fn clock_formats_midnight_noon_and_afternoon() {
        for (hour, twelve, military) in [
            (0, "12:05 AM", "00:05"),
            (9, "9:05 AM", "09:05"),
            (12, "12:05 PM", "12:05"),
            (17, "5:05 PM", "17:05"),
        ] {
            let time = Time::new(hour, 5, 0, 0).unwrap();
            assert_eq!(clock_time(time, true), twelve);
            assert_eq!(clock_time(time, false), military);
        }
    }

    #[test]
    fn clock_preference_persists_and_old_configs_keep_24_hour_time() {
        let mut config: Config = toml::from_str("").unwrap();
        assert!(!config.tournament_12_hour_clock);
        config.tournament_12_hour_clock = true;
        let saved = toml::to_string(&config).unwrap();
        assert!(
            toml::from_str::<Config>(&saved)
                .unwrap()
                .tournament_12_hour_clock
        );
    }

    #[test]
    fn countdown_handles_hour_and_day_boundaries() {
        assert_eq!(countdown(59), "0m 59s");
        assert_eq!(countdown(3600), "1h 00m 00s");
        assert_eq!(countdown(90060), "1d 1h 01m");
    }
}
