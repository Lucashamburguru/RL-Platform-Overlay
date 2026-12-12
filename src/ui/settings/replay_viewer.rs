//! Local replay playback. Keep the decoder off the UI thread and separate from live telemetry.
mod cars;
mod clip;
mod field;

use crate::ui::dashboard::ReplayFeed;
use clip::Clip;
use eframe::egui;
use std::path::Path;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone)]
struct Viewer {
    title: String,
    result: Arc<OnceLock<Result<Clip, String>>>,
    controls: Controls,
    on_dashboard: bool,
    visible_pass: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Field,
    Ball,
    Player(usize),
}

#[derive(Clone)]
struct Controls {
    time: f32,
    playing: bool,
    speed: f32,
    names: bool,
    guides: bool,
    trail: bool,
    orbit: bool,
    focus: Focus,
    include_ball: bool,
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            time: 0.,
            playing: true,
            speed: 1.,
            names: true,
            guides: false,
            trail: true,
            orbit: false,
            focus: Focus::Field,
            include_ball: true,
            yaw: 0.32,
            pitch: 0.76,
            zoom: 1.,
        }
    }
}

#[derive(Clone)]
struct Preview {
    path: std::path::PathBuf,
    result: Arc<OnceLock<Result<Clip, String>>>,
}

fn preview_id() -> egui::Id {
    egui::Id::new("library_frame")
}

fn cached(ctx: &egui::Context, folder: &str, filename: &str) -> Option<Preview> {
    ctx.data(|d| d.get_temp::<Preview>(preview_id()))
        .filter(|p| p.path == Path::new(folder).join(filename))
}

pub(super) fn preview(ui: &mut egui::Ui, folder: &str, filename: &str) {
    let Some(preview) = cached(ui.ctx(), folder, filename) else {
        if ui
            .button("Preview play")
            .on_hover_text("Load a frame from the local recording")
            .clicked()
        {
            let preview = Preview {
                path: Path::new(folder).join(filename),
                result: Arc::default(),
            };
            decode(ui.ctx(), folder, filename, preview.result.clone());
            ui.data_mut(|d| d.insert_temp(preview_id(), preview));
        }
        return;
    };
    match preview.result.get() {
        None => {
            ui.spinner();
        }
        Some(Err(message)) => {
            ui.label(message);
            if ui.button("Dismiss").clicked() {
                ui.data_mut(|d| d.remove::<Preview>(preview_id()));
            }
        }
        Some(Ok(clip)) => {
            if let Some(last) = clip
                .frames
                .iter()
                .rev()
                .find(|f| !f.board.players.is_empty())
            {
                damage_panel(ui, &last.board, "Final damage");
            }
            let mut time = ui
                .data(|d| d.get_temp::<f32>(preview_id().with(&preview.path)))
                .unwrap_or(clip.duration() * 0.4);
            let (rect, _) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 148.), egui::Sense::hover());
            field::paint(
                &ui.painter_at(rect),
                rect,
                &Controls {
                    time,
                    names: false,
                    ..Default::default()
                },
                clip,
            );
            if ui
                .add(egui::Slider::new(&mut time, 0.0..=clip.duration()).suffix(" s"))
                .changed()
            {
                ui.data_mut(|d| d.insert_temp(preview_id().with(&preview.path), time));
            }
        }
    }
}

fn damage_panel(ui: &mut egui::Ui, board: &crate::ui::dashboard::ReplayBoard, label: &str) {
    if !board.players.iter().any(|p| p.damage.is_some()) {
        return;
    }
    let display = |value: Option<u32>| value.map_or_else(|| "—".to_owned(), |n| n.to_string());
    let totals = [0, 1].map(|side| {
        crate::ui::dashboard::damage_total(
            board
                .players
                .iter()
                .filter(|p| p.team == side)
                .map(|p| p.damage),
        )
    });
    egui::CollapsingHeader::new(format!(
        "{label}   ·   Blue {}   /   Orange {}",
        display(totals[0]),
        display(totals[1])
    ))
    .id_salt(label)
    .show(ui, |ui| {
        for player in &board.players {
            ui.horizontal(|ui| {
                ui.monospace(format!("{:>3}", display(player.damage)));
                let color = if player.team == 0 {
                    egui::Color32::from_rgb(105, 180, 255)
                } else {
                    egui::Color32::from_rgb(255, 175, 90)
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(player.name.as_ref()).color(color))
                        .truncate(),
                );
            });
        }
        if totals.contains(&None) {
            ui.weak("A dash means the recording has no value yet.");
        }
    });
}

pub(super) fn open(
    ctx: &egui::Context,
    folder: &str,
    filename: &str,
    title: &str,
    on_dashboard: bool,
) {
    let result = cached(ctx, folder, filename)
        .filter(|p| !matches!(p.result.get(), Some(Err(_))))
        .map(|p| p.result)
        .unwrap_or_else(|| {
            let result = Arc::default();
            decode(ctx, folder, filename, Arc::clone(&result));
            result
        });
    ctx.data_mut(|d| {
        d.remove::<Preview>(preview_id());
        d.insert_temp(
            egui::Id::new("local_replay_viewer"),
            Viewer {
                title: title.to_owned(),
                result,
                controls: Controls::default(),
                on_dashboard,
                visible_pass: None,
            },
        );
    });
    ctx.request_repaint();
}

fn decode(
    ctx: &egui::Context,
    folder: &str,
    filename: &str,
    result: Arc<OnceLock<Result<Clip, String>>>,
) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let file = Path::new(filename);
    if folder.trim().is_empty()
        || file.file_name() != Some(file.as_os_str())
        || file
            .extension()
            .is_none_or(|s| !s.eq_ignore_ascii_case("replay"))
    {
        let _ = result.set(Err("Select a local replay from your replay folder.".into()));
        return;
    }
    if BUSY.swap(true, Ordering::AcqRel) {
        let _ = result.set(Err(
            "A replay is still loading. Try again in a moment.".into()
        ));
        return;
    }
    let path = Path::new(folder.trim()).join(file);
    let notify = ctx.clone();
    let target = result.clone();
    if std::thread::Builder::new()
        .name("replay-decoder".into())
        .spawn(move || {
            let decoded = std::panic::catch_unwind(|| Clip::load(&path))
                .unwrap_or_else(|_| Err("Could not decode replay.".into()));
            let _ = target.set(decoded);
            BUSY.store(false, Ordering::Release);
            notify.request_repaint();
        })
        .is_err()
    {
        BUSY.store(false, Ordering::Release);
        let _ = result.set(Err("Could not start replay decoder.".into()));
    }
}

pub(super) fn show(ui: &mut egui::Ui) -> bool {
    let id = egui::Id::new("local_replay_viewer");
    let Some(mut viewer) = ui.data(|d| d.get_temp::<Viewer>(id)) else {
        return false;
    };
    let (close, changed) = ui
        .horizontal(|ui| {
            let close = ui.button("Back to library").clicked();
            let changed = matches!(viewer.result.get(), Some(Ok(_)))
                && ui
                    .checkbox(&mut viewer.on_dashboard, "Show on dashboard")
                    .on_hover_text(
                        "Follow playback on the dashboard without changing live session stats.",
                    )
                    .changed();
            ui.add(egui::Label::new(egui::RichText::new(&viewer.title).strong()).truncate());
            (close, changed)
        })
        .inner;
    if close {
        ui.data_mut(|d| d.remove::<Viewer>(id));
        return false;
    }
    match viewer.result.get() {
        None => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading replay frames...");
            });
        }
        Some(Err(message)) => {
            ui.colored_label(egui::Color32::LIGHT_RED, message);
        }
        Some(Ok(clip)) => {
            viewer.visible_pass = Some(ui.ctx().cumulative_pass_nr());
            let before = viewer.controls.time;
            let was_playing = viewer.controls.playing;
            viewer.controls.draw(ui, clip);
            if changed
                || (viewer.on_dashboard
                    && (was_playing != viewer.controls.playing
                        || (!viewer.controls.playing && before != viewer.controls.time)
                        || (before * 10.) as u32 != (viewer.controls.time * 10.) as u32))
            {
                ui.ctx()
                    .request_repaint_of(crate::ui_repaint::dashboard_viewport_id());
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, viewer));
    true
}

// Only a viewer drawn in this root pass can take over the dashboard.
// The deferred viewport receives a small immutable snapshot, never the clip.
pub(in crate::ui) fn dashboard_feed(ctx: &egui::Context) -> Option<ReplayFeed> {
    let viewer = ctx.data(|d| d.get_temp::<Viewer>(egui::Id::new("local_replay_viewer")))?;
    if !viewer.on_dashboard || viewer.visible_pass != Some(ctx.cumulative_pass_nr()) {
        return None;
    }
    let clip = viewer.result.get()?.as_ref().ok()?;
    Some(ReplayFeed {
        board: clip.board_at(viewer.controls.time),
        elapsed: viewer.controls.time as u32,
        playing: viewer.controls.playing,
    })
}

pub(in crate::ui) fn stop_dashboard(ctx: &egui::Context) {
    let id = egui::Id::new("local_replay_viewer");
    ctx.data_mut(|d| {
        if let Some(mut viewer) = d.get_temp::<Viewer>(id) {
            viewer.on_dashboard = false;
            d.insert_temp(id, viewer);
        }
    });
    ctx.request_repaint_of(egui::ViewportId::ROOT);
}

fn clock(seconds: f32) -> String {
    let secs = seconds as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}

impl clip::Goal {
    fn color(&self) -> egui::Color32 {
        match self.team {
            Some(0) => egui::Color32::from_rgb(80, 181, 255),
            Some(1) => egui::Color32::from_rgb(255, 158, 68),
            _ => egui::Color32::WHITE,
        }
    }
    fn label(&self) -> String {
        format!(
            "{}  {}",
            clock(self.time),
            if self.scorer.is_empty() {
                "Goal"
            } else {
                &self.scorer
            }
        )
    }
}

impl Controls {
    fn timeline(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let end = clip.duration();
        ui.horizontal(|ui| {
            ui.monospace(clock(self.time));
            let (rect, response) = ui.allocate_exact_size(
                egui::vec2((ui.available_width() - 60.).max(36.), 30.),
                egui::Sense::click_and_drag(),
            );
            let bar = rect.shrink2(egui::vec2(6., 12.));
            let x = |t: f32| bar.left() + t / end * bar.width();
            let y = bar.center().y;
            let p = ui.painter();
            p.rect_filled(bar, 3., egui::Color32::from_rgb(55, 71, 93));
            let accent = egui::Color32::from_rgb(101, 200, 255);
            p.rect_filled(
                egui::Rect::from_min_max(bar.min, egui::pos2(x(self.time), bar.bottom())),
                3.,
                accent,
            );
            for goal in &clip.goals {
                let mark =
                    egui::Rect::from_center_size(egui::pos2(x(goal.time), y), egui::vec2(4., 18.));
                p.rect_filled(mark, 2., goal.color());
            }
            p.circle_filled(egui::pos2(x(self.time), y), 5., egui::Color32::WHITE);
            if let Some(pos) = response
                .interact_pointer_pos()
                .or_else(|| response.hover_pos())
            {
                let time = ((pos.x - bar.left()) / bar.width()).clamp(0., 1.) * end;
                let dist = |g: &clip::Goal| (x(g.time) - pos.x).abs();
                let goal = clip
                    .goals
                    .iter()
                    .filter(|g| dist(g) < 6.)
                    .min_by(|a, b| dist(a).total_cmp(&dist(b)));
                if response.clicked()
                    && let Some(g) = goal
                {
                    self.time = (g.time - 5.).max(0.);
                    self.playing = true;
                } else if response.clicked() || response.dragged() {
                    self.time = time;
                    self.playing = false;
                }
                response.on_hover_text_at_pointer(
                    goal.map_or_else(|| clock(time), |g| format!("{} · Watch lead-up", g.label())),
                );
            }
            ui.monospace(clock(end));
        });
    }

    fn advance(&mut self, delta: f32, end: f32) {
        if self.playing {
            self.time = (self.time + delta * self.speed).min(end);
            if self.time >= end {
                self.playing = false;
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui, clip: &Clip) {
        let end = clip.duration();
        self.advance(ui.input(|i| i.unstable_dt).min(0.1), end);
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.orbit, false, "Top down");
            ui.selectable_value(&mut self.orbit, true, "3D orbit");
            ui.separator();
            ui.label("Follow");
            let label = match self.focus {
                Focus::Field => "Full field",
                Focus::Ball => "Ball",
                Focus::Player(id) => clip
                    .players
                    .iter()
                    .find(|(n, _)| *n == id)
                    .map_or("Player", |(_, name)| name.as_str()),
            };
            egui::ComboBox::from_id_salt("follow_target")
                .width(144.)
                .truncate()
                .selected_text(label)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.focus, Focus::Field, "Full field");
                    ui.selectable_value(&mut self.focus, Focus::Ball, "Ball");
                    for (id, name) in &clip.players {
                        ui.selectable_value(&mut self.focus, Focus::Player(*id), name);
                    }
                });
            if matches!(self.focus, Focus::Player(_)) {
                ui.checkbox(&mut self.include_ball, "Keep ball in view");
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.names, "Names");
            ui.checkbox(&mut self.trail, "Ball trail");
            if self.orbit {
                ui.spacing_mut().slider_width = 100.;
                ui.checkbox(&mut self.guides, "Height guides")
                    .on_hover_text("Draw a line from airborne cars and the ball to the ground");
                if ui.button("Reset camera").clicked() {
                    let defaults = Self::default();
                    self.yaw = defaults.yaw;
                    self.pitch = defaults.pitch;
                    self.zoom = 1.;
                    self.focus = Focus::Field;
                }
                ui.add(
                    egui::Slider::new(&mut self.zoom, 0.7..=2.5)
                        .text("Zoom")
                        .show_value(false),
                );
            }
        });
        let width = ui.available_width();
        let height = (width * 0.61)
            .clamp(160., 440.)
            .min((ui.clip_rect().height() - 205.).max(160.));
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(width, height),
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
        self.timeline(ui, clip);
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if self.playing {
                    "Pause"
                } else if self.time >= end {
                    "Restart"
                } else {
                    "Play"
                })
                .clicked()
            {
                if self.time >= end {
                    self.time = 0.;
                }
                self.playing = !self.playing;
            }
            if ui.button("-5 s").clicked() {
                self.time = (self.time - 5.).max(0.);
            }
            if ui.button("+5 s").clicked() {
                self.time = (self.time + 5.).min(end);
            }
            ui.separator();
            for (forward, label, hint) in [
                (false, "-1f", "Previous recorded frame"),
                (true, "+1f", "Next recorded frame"),
            ] {
                if ui.button(label).on_hover_text(hint).clicked() {
                    self.playing = false;
                    self.time = clip.step(self.time, forward);
                }
            }
            ui.separator();
            for speed in [0.25, 0.5, 1., 1.5, 2.] {
                ui.selectable_value(&mut self.speed, speed, format!("{speed}x"));
            }
        });
        damage_panel(ui, &clip.board_at(self.time), "Damage");
        if !clip.goals.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.weak("Goals");
                for goal in &clip.goals {
                    if ui
                        .small_button(egui::RichText::new(goal.label()).color(goal.color()))
                        .on_hover_text("Watch from five seconds before the goal")
                        .clicked()
                    {
                        self.time = (goal.time - 5.).max(0.);
                        self.playing = true;
                    }
                }
            });
        }
        if self.playing {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clip::{Body, Sample};
    #[test]
    fn viewer_interpolates_motion_but_not_respawns_or_resets() {
        let body = |serial, x| Body {
            style: Default::default(),
            serial,
            player: Some(serial),
            position: [x, 0., 0.],
            forward: [1., 0., 0.],
            up: [0., 0., 1.],
            ball: false,
            name: Arc::default(),
            team: None,
        };
        let clip = Clip {
            hoops: false,
            goals: vec![],
            players: vec![],
            frames: vec![
                Sample {
                    board: Default::default(),
                    time: 0.,
                    bodies: vec![body(1, 0.), body(2, 5.), body(3, 40.)],
                },
                Sample {
                    board: Default::default(),
                    time: 0.1,
                    bodies: vec![body(1, 40.), body(4, 55.), body(3, 3200.)],
                },
            ],
        };
        assert_eq!(
            field::tracked_position(&clip, &clip.frames[0].bodies[2], 0.)[0],
            40.
        );
        assert_eq!(
            field::tracked_position(&clip, &clip.frames[1].bodies[1], 0.1)[0],
            55.
        );
        assert_eq!(clip.step(0.05, true), 0.1);
        assert_eq!(clip.step(0.05, false), 0.);
        assert_eq!(clip.step(0., false), 0.);
        assert_eq!(clip.step(0.1, true), 0.1);
        assert_eq!(clip.step(0.1, false), 0.);
        let mid = clip.at(0.05);
        assert_eq!(mid[0].position[0], 20.);
        assert_eq!(mid[1].position[0], 5.);
        assert_eq!(mid[2].position[0], 40.);
        assert_eq!(clip.at(0.1)[1].serial, 4);
        let mut control = Controls {
            speed: 2.,
            ..Default::default()
        };
        control.advance(0.025, clip.duration());
        assert_eq!(control.time, 0.05);
        control.advance(0.1, clip.duration());
        assert!(!control.playing);
        assert_eq!(control.time, clip.duration());
    }

    #[test]
    fn viewer_dashboard_seeks_back_and_releases_live_dashboard() {
        use crate::ui::dashboard::ReplayBoard;
        let ctx = egui::Context::default();
        let clip = Clip {
            hoops: false,
            frames: vec![
                Sample {
                    time: 0.,
                    board: Default::default(),
                    bodies: vec![],
                },
                Sample {
                    time: 5.,
                    board: Arc::new(ReplayBoard {
                        scores: [1, 0],
                        ..Default::default()
                    }),
                    bodies: vec![],
                },
            ],
            goals: vec![],
            players: vec![],
        };
        assert_eq!(clip.board_at(5.).scores, [1, 0]);
        assert_eq!(clip.board_at(4.99).scores, [0, 0]);
        let viewer = Viewer {
            title: "Fixture".into(),
            result: Arc::new(OnceLock::from(Ok(clip))),
            controls: Controls {
                time: 5.,
                playing: false,
                ..Default::default()
            },
            on_dashboard: true,
            visible_pass: None,
        };
        ctx.data_mut(|d| d.insert_temp(egui::Id::new("local_replay_viewer"), viewer));
        let _frame = crate::ui::review_renderer::run_ui(&ctx, Default::default(), |ui| {
            assert!(show(ui));
            let feed = dashboard_feed(&ctx).unwrap();
            assert!(!feed.playing);
            assert_eq!(feed.board.scores, [1, 0]);
        });
        assert!(dashboard_feed(&ctx).is_none());
        stop_dashboard(&ctx);
        let _frame = crate::ui::review_renderer::run_ui(&ctx, Default::default(), |ui| {
            assert!(show(ui));
            assert!(dashboard_feed(&ctx).is_none());
        });
    }

    #[test]
    fn viewer_renders_both_cameras() {
        render_cameras(false);
    }
    #[test]
    fn viewer_renders_hoops_in_both_cameras() {
        render_cameras(true);
    }
    fn render_cameras(hoops: bool) {
        let ctx = egui::Context::default();
        let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
        let mut bodies = vec![];
        for (i, position) in [
            [2100., -3600., 30.],
            [-2100., -1400., 35.],
            [400., 2100., 300.],
            [-2700., 3400., 30.],
            [300., 850., 1100.],
        ]
        .into_iter()
        .enumerate()
        {
            bodies.push(Body {
                style: cars::Style::from_id([23, 4284, 403, 30, 0][i]),
                serial: i,
                player: Some(i),
                ball: i == 4,
                position: if hoops {
                    [position[0] * 0.8, position[1] * 0.75, position[2]]
                } else {
                    position
                },
                up: [0., 0., 1.],
                forward: [0.35, if i < 2 { 1. } else { -1. }, 0.],
                name: Arc::from(["Nova", "Flint", "Aspen", "Pip", ""][i]),
                team: Some((i / 2) as u8),
            });
        }
        let clip = Clip {
            hoops,
            frames: vec![
                Sample {
                    board: Default::default(),
                    time: 0.,
                    bodies: bodies.clone(),
                },
                Sample {
                    time: 320.,
                    bodies,
                    board: Default::default(),
                },
            ],
            goals: [(42., 0, "Nova"), (172., 1, "Aspen"), (245., 0, "Flint")]
                .into_iter()
                .map(|(time, team, name)| clip::Goal {
                    time,
                    team: Some(team),
                    scorer: name.into(),
                })
                .collect(),
            players: vec![(2, "Orange · Aspen".into())],
        };
        for (orbit, focus) in [
            (false, Focus::Field),
            (true, Focus::Field),
            (true, Focus::Player(2)),
            (false, Focus::Ball),
        ] {
            let size = [800., 650.];
            let mut controls = Controls {
                orbit,
                focus,
                time: 98.,
                playing: false,
                ..Default::default()
            };
            let output = crate::ui::review_renderer::run_ui(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        crate::ui::common::settings_style(ui);
                        controls.draw(ui, &clip);
                        assert!(ui.min_rect().width() <= size[0]);
                    });
                },
            );
            let path = std::env::var_os("RL_VIEWER_PREVIEW").map(|dir| {
                Path::new(&dir).join(match (hoops, orbit) {
                    (false, _) if matches!(focus, Focus::Player(_)) => "player.png",
                    (false, _) if focus == Focus::Ball => "ball.png",
                    (true, _) if matches!(focus, Focus::Player(_)) => "hoops-player.png",
                    (true, _) if focus == Focus::Ball => "hoops-ball.png",
                    (true, true) => "hoops-orbit.png",
                    (true, false) => "hoops-top.png",
                    (false, true) => "orbit.png",
                    _ => "tactical.png",
                })
            });
            renderer.capture(&ctx, &output, size, path.as_deref());
        }
    }
}
