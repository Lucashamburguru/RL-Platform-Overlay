//! Date-grouped replay list and match inspector.
use super::super::replay_viewer;
use super::*;
use egui::{Align2, Color32 as Color, FontId, Rect, RichText, Stroke, vec2};

#[derive(Clone, Debug, Default)]
pub(super) struct Filters {
    pub(super) favorites: bool,
    mode: String,
    player: String,
    date: String,
}
fn mode(row: &ReplayCacheRow) -> &str {
    if row.metadata.as_ref().is_some_and(blade_ball_entry) {
        return "Blade Ball";
    }
    row.metadata.as_ref().map_or("", |e| e.match_type.trim())
}

impl Filters {
    pub(super) fn draw(&mut self, ui: &mut egui::Ui, rows: &[ReplayCacheRow]) {
        ui.toggle_value(&mut self.favorites, "★ Favorites");
        egui::ComboBox::from_id_salt("playlist")
            .width(125.)
            .selected_text(if self.mode.is_empty() {
                "All match types"
            } else {
                &self.mode
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.mode, String::new(), "All match types");
                for name in rows
                    .iter()
                    .map(mode)
                    .filter(|s| !s.is_empty())
                    .collect::<std::collections::BTreeSet<_>>()
                {
                    ui.selectable_value(&mut self.mode, name.to_owned(), name);
                }
            });
        let active = !self.player.is_empty() || !self.date.is_empty();
        ui.menu_button(
            if active {
                "Player / date •"
            } else {
                "Player / date"
            },
            |ui| {
                ui.label("Player name");
                ui.text_edit_singleline(&mut self.player);
                ui.label("Date");
                ui.add(egui::TextEdit::singleline(&mut self.date).hint_text("YYYY-MM-DD"));
                if ui.button("Clear player and date").clicked() {
                    self.date.clear();
                    self.player.clear();
                }
            },
        );
    }
    pub(super) fn matches(&self, row: &ReplayCacheRow, favorites: &[String]) -> bool {
        (!self.favorites || favorites.contains(&row.key))
            && (self.mode.is_empty() || mode(row) == self.mode)
            && row.date.starts_with(self.date.trim())
            && (self.player.trim().is_empty()
                || row.metadata.as_ref().is_some_and(|e| {
                    let needle = self.player.trim().to_lowercase();
                    e.player_names
                        .iter()
                        .chain(e.players.iter().map(|p| &p.name))
                        .any(|n| n.to_lowercase().contains(&needle))
                }))
    }
}

fn outcome(row: &ReplayCacheRow, name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        return None;
    }
    let (a, b) = row.score_value?;
    let mut found = row
        .metadata
        .as_ref()?
        .players
        .iter()
        .filter(|p| p.name == name);
    let team = found.next()?.team?;
    if found.next().is_some() || a == b || !(0..=1).contains(&team) {
        return None;
    }
    Some(if (team == 0) == (a > b) {
        "WIN"
    } else {
        "LOSS"
    })
}

pub(super) fn show(
    ui: &mut egui::Ui,
    state: &Arc<AppState>,
    config: &mut Config,
    changed: &mut bool,
    rows: &[&ReplayCacheRow],
    valid: bool,
    current: bool,
) {
    let id = ui.make_persistent_id("browse_match");
    let selected = ui.data(|d| d.get_temp::<String>(id));
    let mut index = rows
        .iter()
        .position(|r| Some(&r.key) == selected.as_ref())
        .unwrap_or(0);
    let progress = state.replays.download_progress.load();
    let reserve =
        if state.replays.download_active.load(Ordering::SeqCst) || !progress.message.is_empty() {
            if progress.last_error.is_empty() {
                74.
            } else {
                102.
            }
        } else {
            0.
        };
    let height = (library_table::remaining_height(ui) - reserve).max(50.);
    let width = ui.available_width();
    let left = (width * 0.44).min(414.).round();
    let name = state.game.local_player_name.load();
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            vec2(left, height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("match_list")
                    .auto_shrink([false, false])
                    .show_viewport(ui, |ui, viewport| {
                        let origin = ui.cursor().min;
                        let mut top = 0.;
                        let mut last = None;
                        for (i, row) in rows.iter().enumerate() {
                            let date = row.date_key.map(|[y, m, d, ..]| (y, m, d));
                            if i == 0 || date != last {
                                last = date;
                                if top + 24. >= viewport.top() && top <= viewport.bottom() {
                                    let label = date
                                        .and_then(|(y, m, d)| {
                                            chrono::NaiveDate::from_ymd_opt(y as i32, m, d)
                                        })
                                        .map(|d| d.format("%a, %b %-d  ·  %Y").to_string())
                                        .unwrap_or_else(|| "Undated".into());
                                    ui.painter().text(
                                        origin + vec2(2., top + 11.),
                                        Align2::LEFT_CENTER,
                                        label,
                                        FontId::proportional(13.),
                                        Color::from_rgb(165, 183, 211),
                                    );
                                }
                                top += 24.;
                            }
                            let rect =
                                Rect::from_min_size(origin + vec2(0., top), vec2(left - 10., 66.));
                            top += 72.;
                            if top < viewport.top() || top - 72. > viewport.bottom() {
                                continue;
                            }
                            let response =
                                ui.interact(rect, id.with(&row.key), egui::Sense::click());
                            if response.clicked() {
                                index = i;
                            }
                            card(
                                ui,
                                row,
                                rect,
                                response,
                                index == i,
                                config.replay_favorites.contains(&row.key),
                                &name,
                            );
                        }
                        ui.set_min_size(vec2(left - 10., top));
                    });
            },
        );
        let row = rows[index];
        ui.data_mut(|d| d.insert_temp(id, row.key.clone()));
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("match_details", &row.key))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .fill(Color::from_rgb(24, 29, 40))
                            .corner_radius(8)
                            .inner_margin(10.)
                            .show(ui, |ui| {
                                inspector(ui, row, state, config, changed, valid, current);
                            });
                    });
            },
        );
    });
}

fn scoreboard(ui: &mut egui::Ui, entry: &crate::replay_metadata::ReplayMetadataEntry) {
    ui.add_space(6.);
    if entry.players.is_empty() {
        ui.label(entry.player_names.join(", "));
        return;
    }
    let mut players: Vec<_> = entry.players.iter().collect();
    let columns = if blade_ball_entry(entry) {
        players.sort_by_key(|p| std::cmp::Reverse(p.score));
        1
    } else {
        players.sort_by_key(|p| p.team.unwrap_or(2));
        5
    };
    let width = ui.available_width();
    let step = (width / 10.).clamp(17., 43.);
    for i in 0..=players.len() {
        let (rect, response) = ui.allocate_exact_size(vec2(width, 21.), egui::Sense::hover());
        let p = ui.painter_at(rect);
        if i % 2 == 1 {
            p.rect_filled(rect, 3., Color::from_white_alpha(9));
        }
        let (name, values, color) = if i == 0 {
            (
                "Player",
                ["Pts", "G", "A", "S", "Sh"].map(String::from),
                Color::GRAY,
            )
        } else {
            let player = players[i - 1];
            (
                &*player.name,
                [
                    player.score,
                    player.goals,
                    player.assists,
                    player.saves,
                    player.shots,
                ]
                .map(|v| v.map(|v| v.to_string()).unwrap_or_else(|| "–".into())),
                replay_team_color(player.team),
            )
        };
        let mut label = rect;
        label.max.x -= step * (columns as f32 + 0.5);
        p.with_clip_rect(label).text(
            rect.left_center() + vec2(3., 0.),
            Align2::LEFT_CENTER,
            name,
            FontId::proportional(12.),
            color,
        );
        for (j, value) in values.iter().take(columns).enumerate() {
            p.text(
                rect.right_center() - vec2(step * (columns as f32 - 0.5 - j as f32), 0.),
                Align2::CENTER_CENTER,
                value,
                FontId::proportional(12.),
                Color::LIGHT_GRAY,
            );
        }
        response.on_hover_text(if i == 0 && columns == 1 {
            "Points"
        } else if i == 0 {
            "Points · Goals · Assists · Saves · Shots"
        } else {
            name
        });
    }
}

// The headless layout test only paints three frames. Wait for egui's
// asynchronous JPEG loader so that the captured frame contains the artwork.
#[cfg(test)]
pub(super) fn await_preview(ctx: &egui::Context, index: usize) {
    let start = std::time::Instant::now();
    while matches!(
        arenas::image(index)
            .load_for_size(ctx, vec2(65., 50.))
            .expect("arena JPEG"),
        egui::load::TexturePoll::Pending { .. }
    ) {
        assert!(
            start.elapsed().as_secs() < 10,
            "arena JPEG loading timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

// Fill both thumbnail and banner while preserving the screenshot's 2:1 aspect.
fn arena(ui: &egui::Ui, r: Rect, row: &ReplayCacheRow) {
    if row.map == "Vent" {
        replay_viewer::vent_preview(&ui.painter_at(r), r);
        return;
    }
    let artwork = row.artwork;
    let p = ui.painter();
    let Some(tile) = artwork else {
        p.rect_filled(r, 5., Color::from_rgb(36, 50, 72));
        p.rect_stroke(
            r.shrink(5.),
            4.,
            Stroke::new(1., Color::from_gray(130)),
            egui::StrokeKind::Inside,
        );
        p.circle_stroke(
            r.center(),
            r.height() * 0.22,
            Stroke::new(1., Color::from_gray(130)),
        );
        return;
    };
    let aspect = r.aspect_ratio() / 2.;
    let size = vec2(aspect.min(1.), (1. / aspect).min(1.));
    let uv = Rect::from_center_size(egui::pos2(0.5, 0.5), size);
    arenas::image(tile).uv(uv).corner_radius(5).paint_at(ui, r);
}

fn card(
    ui: &egui::Ui,
    row: &ReplayCacheRow,
    rect: Rect,
    response: egui::Response,
    active: bool,
    favorite: bool,
    name: &str,
) {
    let p = ui.painter_at(rect);
    let fill = if active {
        Color::from_rgb(36, 53, 88)
    } else if response.hovered() {
        Color::from_rgb(42, 48, 61)
    } else {
        Color::from_rgb(29, 34, 45)
    };
    p.rect_filled(rect, 6., fill);
    if active {
        p.rect_stroke(
            rect,
            6.,
            Stroke::new(1.3, Color::from_rgb(108, 151, 255)),
            egui::StrokeKind::Inside,
        );
    }
    let mut inner = rect.shrink(8.);
    if inner.width() > 206. {
        arena(ui, Rect::from_min_size(inner.min, vec2(65., 50.)), row);
        inner.min.x += 74.;
    }
    let mid = inner.right() - 23.;
    if row.metadata.as_ref().is_some_and(blade_ball_entry) {
        p.text(
            egui::pos2(mid, inner.top() + 10.),
            Align2::CENTER_CENTER,
            "FFA",
            FontId::proportional(12.),
            Color::from_rgb(85, 219, 214),
        );
    } else {
        let [blue, orange] = score_parts(row.metadata.as_ref());
        for (dx, anchor, text, color) in [
            (-4., Align2::RIGHT_CENTER, blue, replay_team_color(Some(0))),
            (0., Align2::CENTER_CENTER, "–".into(), Color::GRAY),
            (4., Align2::LEFT_CENTER, orange, replay_team_color(Some(1))),
        ] {
            p.text(
                egui::pos2(mid + dx, inner.top() + 10.),
                anchor,
                text,
                FontId::proportional(16.),
                color,
            );
        }
    }
    if let Some(result) = outcome(row, name) {
        p.text(
            egui::pos2(mid, inner.center().y + 3.),
            Align2::CENTER_CENTER,
            result,
            FontId::proportional(10.),
            if result == "WIN" {
                Color::LIGHT_GREEN
            } else {
                Color::LIGHT_RED
            },
        );
    }
    if let Some([_, _, _, h, m, _]) = row.date_key {
        p.text(
            inner.right_bottom(),
            Align2::RIGHT_BOTTOM,
            format!("{h:02}:{m:02}"),
            FontId::monospace(11.),
            Color::LIGHT_GRAY,
        );
    }
    inner.max.x -= 50.;
    let caption = p.with_clip_rect(inner);
    let title = if mode(row).is_empty() {
        &row.primary
    } else {
        mode(row)
    };
    let star = if favorite { "★ " } else { "" };
    caption.text(
        inner.left_top(),
        Align2::LEFT_TOP,
        format!("{star}{title}"),
        FontId::proportional(14.),
        Color::WHITE,
    );
    caption.text(
        inner.left_center(),
        Align2::LEFT_CENTER,
        &row.map,
        FontId::proportional(12.),
        Color::from_rgb(185, 200, 220),
    );
    let ot = if row
        .metadata
        .as_ref()
        .is_some_and(|e| e.overtime == Some(true))
    {
        " · OT"
    } else {
        ""
    };
    caption.text(
        inner.left_bottom(),
        Align2::LEFT_BOTTOM,
        format!("{}{ot}", row.source_label),
        FontId::proportional(11.),
        row.source_color,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&row.primary);
}

fn inspector(
    ui: &mut egui::Ui,
    row: &ReplayCacheRow,
    state: &Arc<AppState>,
    config: &mut Config,
    changed: &mut bool,
    valid: bool,
    current: bool,
) {
    ui.set_width((ui.available_width() - 8.).max(80.));
    ui.horizontal(|ui| {
        let favorite = config.replay_favorites.contains(&row.key);
        if ui
            .selectable_label(favorite, if favorite { "★" } else { "☆" })
            .on_hover_text("Toggle favorite")
            .clicked()
        {
            if favorite {
                config.replay_favorites.retain(|k| k != &row.key)
            } else {
                config.replay_favorites.push(row.key.clone())
            }
            *changed = true;
        }
        ui.add(egui::Label::new(RichText::new(&row.map).size(19.).strong()).truncate())
            .on_hover_text(&row.map);
    });
    ui.add(egui::Label::new(&row.primary).truncate())
        .on_hover_text(&row.primary);
    ui.horizontal_wrapped(|ui| {
        ui.label(&row.date);
        ui.colored_label(row.source_color, row.source_label);
    });
    ui.add_space(4.);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 108.), egui::Sense::hover());
    let p = ui.painter_at(rect);
    arena(ui, rect, row);
    let center = if row.map == "Vent" && rect.width() > 230. {
        rect.left_center() + vec2(rect.width() * 0.66, 0.)
    } else {
        rect.center() - vec2(0., 5.)
    };
    p.rect_filled(
        Rect::from_center_size(center, vec2(122., 63.)),
        7.,
        Color::from_rgba_unmultiplied(9, 16, 32, 224),
    );
    if row.metadata.as_ref().is_some_and(blade_ball_entry) {
        p.text(
            center - vec2(0., 10.),
            Align2::CENTER_CENTER,
            "Blade Ball",
            FontId::proportional(19.),
            Color::from_rgb(85, 219, 214),
        );
    } else {
        let [a, b] = score_parts(row.metadata.as_ref());
        for (dx, text, color) in [
            (-32., a, replay_team_color(Some(0))),
            (0., "–".into(), Color::WHITE),
            (32., b, replay_team_color(Some(1))),
        ] {
            p.text(
                center + vec2(dx, -9.),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(29.),
                color,
            );
        }
    }
    if let Some(e) = &row.metadata {
        let time = e
            .duration_seconds
            .map(replay_time_label)
            .unwrap_or_default();
        p.text(
            center + vec2(0., 16.),
            Align2::CENTER_CENTER,
            format!(
                "{time}{}",
                if e.overtime == Some(true) { "  OT" } else { "" }
            ),
            FontId::monospace(13.),
            Color::WHITE,
        );
    }
    if row.has_local {
        ui.add_enabled_ui(valid && current, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (button, dashboard) in [
                    (replay_viewer::watch_button(), false),
                    (
                        egui::Button::new("Dashboard")
                            .corner_radius(8)
                            .min_size(vec2(92., 30.)),
                        true,
                    ),
                ] {
                    if ui.add(button).clicked() {
                        replay_viewer::open(
                            ui.ctx(),
                            &config.replays_folder,
                            &row.filename,
                            &row.primary,
                            dashboard,
                        );
                    }
                }
            });
            {
                replay_viewer::preview(ui, &config.replays_folder, &row.filename);
            }
        })
        .response
        .on_disabled_hover_text("Refresh your local replay folder first.");
    }
    if let Some(entry) = &row.metadata {
        scoreboard(ui, entry);
        render_goals(ui, row, entry);
    }
    render_files(
        ui,
        row,
        state,
        valid && downloads_available(state) && !config.ballchasing_api_key.trim().is_empty(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay_metadata::{ReplayMetadataEntry, ReplayPlayerMetadata};
    #[test]
    fn vent_replays_show_free_for_all_without_inventing_team_scores() {
        let mut entry = ReplayMetadataEntry {
            map_name: "Labs_Octagon_Vent_P".into(),
            match_type: "Online".into(),
            ..Default::default()
        };
        for map in ["Labs_Octagon_Vent_P", "Vent", "labs_octagon_vent_p.upk"] {
            entry.map_name = map.into();
            let row = replay_cache_row("test.replay", Some(&entry));
            assert_eq!(row.map, "Vent");
            assert_eq!(row.score, "FFA");
            assert_eq!(mode(&row), "Blade Ball");
        }
        entry.team0_score = Some(2);
        assert_eq!(score_label(&entry), "2-?");
    }
    #[tokio::test]
    async fn vent_library_preview_shows_mode_and_points() {
        let entry = ReplayMetadataEntry {
            map_name: "Labs_Octagon_Vent_P".into(),
            duration_seconds: Some(183),
            display_name: "Sample match".into(),
            players: vec![ReplayPlayerMetadata {
                name: "Pilot".into(),
                score: Some(610),
                ..Default::default()
            }],
            ..Default::default()
        };
        let row = replay_cache_row("sample.replay", Some(&entry));
        let ctx = egui::Context::default();
        let state = AppState::new();
        let size = [480., 440.];
        let output = crate::ui::review_renderer::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                ..Default::default()
            },
            |root| {
                egui::CentralPanel::default().show(root, |ui| {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(320., 66.), egui::Sense::click());
                    card(ui, &row, rect, response, true, false, "");
                    inspector(
                        ui,
                        &row,
                        &state,
                        &mut Config::default(),
                        &mut false,
                        false,
                        false,
                    );
                });
            },
        );
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        for expected in ["FFA", "Blade Ball", "Pts", "610"] {
            assert!(labels.contains(&expected));
        }
        assert!(!labels.contains(&"?"));
        let path = std::env::var_os("RL_VIEWER_PREVIEW")
            .map(|dir| std::path::Path::new(&dir).join("vent-library.png"));
        crate::ui::review_renderer::ReviewRenderer::default().capture(
            &ctx,
            &output,
            size,
            path.as_deref(),
        );
    }

    #[test]
    fn match_filters_and_unambiguous_results() {
        let mut entry = ReplayMetadataEntry {
            date: "2026-06-14:20-15".into(),
            match_type: "Doubles".into(),
            team0_score: Some(3),
            team1_score: Some(2),
            players: vec![
                ReplayPlayerMetadata {
                    name: "Blue".into(),
                    team: Some(0),
                    ..Default::default()
                },
                ReplayPlayerMetadata {
                    name: "Orange".into(),
                    team: Some(1),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let row = replay_cache_row("test.replay", Some(&entry));
        let mut filters = Filters {
            mode: "Doubles".into(),
            favorites: true,
            date: "2026-06".into(),
            player: "blu".into(),
        };
        assert!(filters.matches(&row, std::slice::from_ref(&row.key)));
        assert!(!filters.matches(&row, &[]));
        filters.favorites = false;
        filters.date = "2026-07".into();
        assert!(!filters.matches(&row, &[]));
        assert_eq!(outcome(&row, "Blue"), Some("WIN"));
        assert_eq!(outcome(&row, "Orange"), Some("LOSS"));
        assert_eq!(outcome(&row, "Unknown"), None);
        entry.players[1].name = "Blue".into();
        assert_eq!(
            outcome(&replay_cache_row("test.replay", Some(&entry)), "Blue"),
            None
        );
    }
}
