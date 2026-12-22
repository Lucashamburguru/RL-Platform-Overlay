//! Playback controls and the recorded scoreboard share the same playhead.
use super::{Clip, Controls, Focus, clock, field};
use crate::ui::dashboard::{ReplayBoard, ReplayPlayer};
use eframe::egui::{
    self, Align2, Color32 as Color, FontId, Rect, RichText, Stroke, Ui, pos2, vec2,
};

pub(super) const BACKGROUND: Color = Color::from_rgb(13, 18, 27);
const PANEL: Color = Color::from_rgb(24, 32, 46);
pub(super) const ACCENT: Color = Color::from_rgb(101, 224, 212);
const MUTED: Color = Color::from_rgb(166, 182, 204);
const BLUE: Color = Color::from_rgb(96, 186, 255);
const ORANGE: Color = Color::from_rgb(255, 168, 92);

pub(super) fn button(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let fill = if selected {
        Color::from_rgb(26, 72, 76)
    } else {
        Color::from_rgb(38, 48, 65)
    };
    let fg = if selected {
        ACCENT
    } else {
        Color::from_rgb(224, 232, 244)
    };
    let response = ui.add(
        egui::Button::new(RichText::new(text).size(13.).color(fg))
            .min_size(vec2(0., 28.))
            .fill(fill)
            .stroke(Stroke::new(
                1.,
                if selected {
                    ACCENT
                } else {
                    Color::from_rgb(53, 68, 87)
                },
            ))
            .corner_radius(7),
    );
    if response.hovered() {
        ui.painter().rect_stroke(
            response.rect,
            7,
            Stroke::new(1., ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    response
}

fn score_strip(ui: &mut Ui, board: &ReplayBoard) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), egui::Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 8, PANEL);
    let c = r.center();
    let timer = board
        .seconds
        .map_or_else(|| "–:––".to_owned(), |s| clock(s as f32));
    let time = if board.overtime {
        format!("OT {timer}")
    } else {
        timer
    };
    p.text(
        c,
        Align2::CENTER_CENTER,
        time,
        FontId::monospace(16.),
        Color::WHITE,
    );
    if board.blade_ball {
        p.text(
            c - vec2(60., 0.),
            Align2::RIGHT_CENTER,
            "Blade Ball",
            FontId::proportional(16.),
            ACCENT,
        );
        p.text(
            c + vec2(60., 0.),
            Align2::LEFT_CENTER,
            "FFA",
            FontId::proportional(14.),
            MUTED,
        );
    } else {
        for (side, dir, color, name) in [(0, -1., BLUE, "BLUE"), (1, 1., ORANGE, "ORANGE")] {
            p.text(
                c + vec2(dir * 71., 0.),
                Align2::CENTER_CENTER,
                board.scores[side].to_string(),
                FontId::proportional(24.),
                color,
            );
            if r.width() > 340. {
                p.text(
                    c + vec2(dir * 126., 0.),
                    Align2::CENTER_CENTER,
                    name,
                    FontId::proportional(12.),
                    color,
                );
            }
        }
    }
}

fn player_row(ui: &mut Ui, player: &ReplayPlayer, color: Color, ffa: bool) {
    let h = if ffa { 44. } else { 60. };
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), egui::Sense::hover());
    response.on_hover_text(player.name.as_ref());
    let p = ui.painter_at(r);
    let text = |x, y, align, text: &str, size, fg| {
        p.text(
            r.min + vec2(x, y),
            align,
            text,
            FontId::proportional(size),
            fg,
        );
    };
    let w = r.width();
    p.with_clip_rect(Rect::from_min_max(r.min, r.max - vec2(76., 0.)))
        .text(
            r.min,
            Align2::LEFT_TOP,
            player.name.as_ref(),
            FontId::proportional(14.),
            Color::WHITE,
        );
    text(
        w,
        0.,
        Align2::RIGHT_TOP,
        &format!("{} pts", player.score),
        13.,
        color,
    );
    let y = if ffa { 26. } else { 43. };
    if !ffa {
        let stats = format!(
            "{} G   {} A   {} S   {} SH",
            player.goals, player.assists, player.saves, player.shots
        );
        text(0., 20., Align2::LEFT_TOP, &stats, 12., MUTED);
        if let Some(damage) = player.damage {
            text(
                w,
                20.,
                Align2::RIGHT_TOP,
                &format!("{damage} DMG"),
                12.,
                ACCENT,
            );
        }
    }
    let bar = Rect::from_min_size(pos2(r.left(), r.top() + y), vec2(w - 45., 5.));
    p.rect_filled(bar, 3, Color::from_rgb(49, 62, 80));
    if let Some(boost) = player.boost {
        let mut amount = bar;
        amount.set_width(bar.width() * boost.min(100) as f32 / 100.);
        p.rect_filled(amount, 3, color);
    }
    let label = player
        .boost
        .map_or_else(|| "—".to_owned(), |b| format!("{b}%"));
    text(w, y + 2., Align2::RIGHT_CENTER, &label, 12., MUTED);
}

fn standings(ui: &mut Ui, board: &ReplayBoard) {
    if board.players.is_empty() {
        ui.colored_label(MUTED, "Waiting for recorded player stats…");
        return;
    }
    for (team, title, color) in [(0, "BLUE", BLUE), (1, "ORANGE", ORANGE)] {
        let (title, color) = if board.blade_ball {
            ("STANDINGS", ACCENT)
        } else {
            (title, color)
        };
        let players = board
            .players
            .iter()
            .filter(|p| board.blade_ball || p.team == team);
        let damage = crate::ui::dashboard::damage_total(players.clone().map(|p| p.damage));
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).strong().color(color))
                .on_hover_text(
                    "G · Goals   A · Assists   S · Saves   SH · Shots\nBars show recorded boost.",
                );
            if let Some(total) = damage {
                ui.colored_label(ACCENT, format!("{total} damage"));
            }
        });
        for player in players {
            player_row(ui, player, color, board.blade_ball);
        }
        if board.blade_ball {
            break;
        }
    }
}

fn triangle(ui: &Ui, c: egui::Pos2, dir: f32, color: Color) {
    ui.painter().add(egui::Shape::convex_polygon(
        vec![
            c + vec2(-4. * dir, -6.),
            c + vec2(5. * dir, 0.),
            c + vec2(-4. * dir, 6.),
        ],
        color,
        Stroke::NONE,
    ));
}

fn frame_button(ui: &mut Ui, forward: bool) -> bool {
    let dir = if forward { 1. } else { -1. };
    let hint = if forward {
        "Next recorded frame"
    } else {
        "Previous recorded frame"
    };
    let response = ui.add(
        egui::Button::new("")
            .min_size(vec2(36., 28.))
            .corner_radius(7),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, hint));
    let c = response.rect.center();
    let color = if response.hovered() {
        ACCENT
    } else {
        Color::WHITE
    };
    triangle(ui, c - vec2(dir * 2., 0.), dir, color);
    ui.painter().rect_filled(
        Rect::from_center_size(c + vec2(5. * dir, 0.), vec2(2., 12.)),
        1,
        color,
    );
    response.on_hover_text(hint).clicked()
}

impl Controls {
    fn camera_bar(&mut self, ui: &mut Ui, clip: &Clip) {
        ui.horizontal_wrapped(|ui| {
            if button(ui, "Top down", !self.orbit).clicked() {
                self.orbit = false;
            }
            if button(ui, "3D orbit", self.orbit).clicked() {
                self.orbit = true;
            }
            ui.separator();
            let label = match self.focus {
                Focus::Field => "Full field",
                Focus::Ball => "Follow ball",
                Focus::Player(id) => clip
                    .players
                    .iter()
                    .find(|(n, _)| *n == id)
                    .map_or("Player", |(_, name)| name),
            };
            egui::ComboBox::from_id_salt("follow_target")
                .width(132.)
                .truncate()
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.focus, Focus::Field, "Full field");
                    ui.selectable_value(&mut self.focus, Focus::Ball, "Follow ball");
                    for (id, name) in &clip.players {
                        ui.selectable_value(&mut self.focus, Focus::Player(*id), name);
                    }
                });
            ui.menu_button("View options", |ui| {
                ui.checkbox(&mut self.names, "Player names");
                ui.checkbox(&mut self.boost_meters, "Boost meters");
                ui.checkbox(&mut self.show_demos, "Demolitions and respawns");
                ui.checkbox(&mut self.trail, "Ball trail");
                if matches!(self.focus, Focus::Player(_)) {
                    ui.checkbox(&mut self.include_ball, "Keep ball in view");
                }
                if self.orbit {
                    ui.checkbox(&mut self.guides, "Height guides");
                    ui.add(egui::Slider::new(&mut self.zoom, 0.7..=2.5).text("Zoom"));
                }
                if ui.button("Reset camera").clicked() {
                    let defaults = Self::default();
                    self.yaw = defaults.yaw;
                    self.pitch = defaults.pitch;
                    self.zoom = 1.;
                    self.focus = Focus::Field;
                    ui.close();
                }
            });
            if button(ui, "Stats", self.stats)
                .on_hover_text("Show or hide player stats")
                .clicked()
            {
                self.stats = !self.stats;
            }
        });
    }

    fn draw_field(&mut self, ui: &mut Ui, clip: &Clip, size: egui::Vec2) {
        let (rect, response) = ui.allocate_exact_size(
            size,
            if self.orbit {
                egui::Sense::drag()
            } else {
                egui::Sense::hover()
            },
        );
        if self.orbit {
            let delta = response.drag_delta();
            self.yaw += delta.x * 0.008;
            self.pitch = (self.pitch + delta.y * 0.008).clamp(0.15, 1.48);
        }
        field::paint(&ui.painter_at(rect), rect, self, clip);
    }

    fn transport(&mut self, ui: &mut Ui, clip: &Clip) {
        let end = clip.duration();
        ui.horizontal_wrapped(|ui| {
            let space = ((ui.available_width() - 365.) * 0.5).max(0.);
            if space > 0. {
                ui.add_space(space);
            }
            if frame_button(ui, false) {
                self.playing = false;
                self.time = clip.step(self.time, false);
            }
            if button(ui, "−5s", false)
                .on_hover_text("Skip back five seconds")
                .clicked()
            {
                self.time = (self.time - 5.).max(0.);
            }
            let label = if self.time >= end {
                "Restart"
            } else if self.playing {
                "Pause"
            } else {
                "Play"
            };
            let play = ui.add(
                egui::Button::new(
                    RichText::new(format!("    {label}"))
                        .strong()
                        .color(BACKGROUND),
                )
                .fill(ACCENT)
                .stroke(Stroke::NONE)
                .corner_radius(18)
                .min_size(vec2(96., 36.)),
            );
            let center = play.rect.left_center() + vec2(19., 0.);
            if self.playing {
                for dx in [-3., 3.] {
                    ui.painter().rect_filled(
                        Rect::from_center_size(center + vec2(dx, 0.), vec2(3., 12.)),
                        1,
                        BACKGROUND,
                    );
                }
            } else {
                triangle(ui, center, 1., BACKGROUND);
            }
            if play.hovered() {
                ui.painter().rect_stroke(
                    play.rect,
                    18,
                    Stroke::new(1.5, Color::WHITE),
                    egui::StrokeKind::Inside,
                );
            }
            if play.clicked() {
                if self.time >= end {
                    self.time = 0.;
                }
                self.playing = !self.playing;
            }
            if button(ui, "+5s", false)
                .on_hover_text("Skip ahead five seconds")
                .clicked()
            {
                self.time = (self.time + 5.).min(end);
                if self.time >= end {
                    self.playing = false;
                }
            }
            if frame_button(ui, true) {
                self.playing = false;
                self.time = clip.step(self.time, true);
            }
            egui::ComboBox::from_id_salt("playback_speed")
                .width(78.)
                .selected_text(format!("{}×", self.speed))
                .show_ui(ui, |ui| {
                    for speed in [0.25, 0.5, 1., 1.5, 2.] {
                        ui.selectable_value(&mut self.speed, speed, format!("{speed}×"));
                    }
                })
                .response
                .on_hover_text("Playback speed");
        });
    }
    pub(super) fn draw(&mut self, ui: &mut Ui, clip: &Clip) {
        let style = ui.style_mut();
        style.visuals.widgets.inactive.weak_bg_fill = Color::from_rgb(38, 48, 65);
        style.visuals.widgets.inactive.bg_fill = Color::from_rgb(38, 48, 65);
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1., Color::from_rgb(53, 68, 87));
        for visuals in [
            &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.active,
            &mut style.visuals.widgets.hovered,
        ] {
            visuals.corner_radius = 7.into();
        }
        self.advance(ui.input(|i| i.unstable_dt).min(0.1), clip.duration());
        let board = clip.board_at(self.time);
        score_strip(ui, &board);
        self.camera_bar(ui, clip);
        let width = ui.available_width();
        let side = self.stats && width >= 540.;
        // Use the scroll content origin so scrolling cannot stretch the field.
        let height = (ui.clip_rect().height()
            - (ui.cursor().top() - ui.max_rect().top())
            - if clip.goals.is_empty() { 88. } else { 124. })
        .max(180.);
        if side {
            let sidebar = (width * 0.31).clamp(225., 310.);
            let gap = ui.spacing().item_spacing.x;
            ui.horizontal_top(|ui| {
                self.draw_field(ui, clip, vec2(width - sidebar - gap, height));
                ui.allocate_ui_with_layout(
                    vec2(sidebar, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        egui::Frame::new()
                            .fill(PANEL)
                            .corner_radius(8)
                            .inner_margin(10)
                            .show(ui, |ui| {
                                ui.set_min_height((height - 20.).max(0.));
                                ui.set_min_width(ui.available_width());
                                egui::ScrollArea::vertical()
                                    .id_salt("replay_roster")
                                    .max_height(height - 20.)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| standings(ui, &board));
                            });
                    },
                );
            });
        } else {
            self.draw_field(ui, clip, vec2(width, height));
        }
        self.timeline(ui, clip);
        self.transport(ui, clip);
        if !clip.goals.is_empty() {
            egui::ScrollArea::horizontal()
                .id_salt("scorers")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(MUTED, "Goals");
                        for goal in &clip.goals {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(goal.label()).color(goal.color()),
                                    )
                                    .corner_radius(6)
                                    .fill(PANEL),
                                )
                                .on_hover_text("Watch from five seconds before the goal")
                                .clicked()
                            {
                                self.time = (goal.time - 5.).max(0.);
                                self.playing = true;
                            }
                        }
                    });
                });
        }
        if self.stats && !side {
            ui.separator();
            standings(ui, &board);
        }
        if self.playing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}
