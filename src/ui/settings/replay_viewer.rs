//! Local replay playback. Keep the decoder off the UI thread and separate from live telemetry.
mod cars;
mod clip;
mod field;
mod panel;
pub(super) use field::vent_preview;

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
    detached: bool,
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
    stats: bool,
    names: bool,
    boost_meters: bool,
    show_demos: bool,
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
            stats: true,
            names: true,
            boost_meters: true,
            show_demos: true,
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

pub(super) fn watch_button() -> egui::Button<'static> {
    egui::Button::new(
        egui::RichText::new("▶  Watch replay")
            .strong()
            .color(panel::BACKGROUND),
    )
    .fill(panel::ACCENT)
    .corner_radius(8)
    .min_size(egui::vec2(118., 30.))
}

pub(super) fn preview(ui: &mut egui::Ui, folder: &str, filename: &str) {
    let Some(preview) = cached(ui.ctx(), folder, filename) else {
        if panel::button(ui, "Preview play", false)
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
                    boost_meters: false,
                    show_demos: false,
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
            viewer_id(),
            Viewer {
                title: title.to_owned(),
                result,
                controls: Controls::default(),
                on_dashboard,
                detached: false,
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
            notify.request_repaint_of(egui::ViewportId::ROOT);
            notify.request_repaint_of(window_id());
        })
        .is_err()
    {
        BUSY.store(false, Ordering::Release);
        let _ = result.set(Err("Could not start replay decoder.".into()));
    }
}

fn viewer_id() -> egui::Id {
    egui::Id::new("local_replay_viewer")
}

fn window_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("replay_window")
}

pub(super) fn show(ui: &mut egui::Ui) -> bool {
    let Some(mut viewer) = ui.data(|d| d.get_temp::<Viewer>(viewer_id())) else {
        return false;
    };
    if viewer.detached {
        ui.horizontal(|ui| {
            if panel::button(ui, "Dock replay", false).clicked() {
                viewer.detached = false;
                ui.data_mut(|d| d.insert_temp(viewer_id(), viewer.clone()));
                ui.ctx().request_repaint();
            }
            if panel::button(ui, "Show window", false).clicked() {
                ui.ctx()
                    .send_viewport_cmd_to(window_id(), egui::ViewportCommand::Focus);
            }
            ui.add(egui::Label::new(&viewer.title).truncate());
        });
        return false;
    }
    render_viewer(ui, viewer)
}

// Register from the root even while another settings tab is active. Only the
// viewport currently hosting playback advances the shared viewer.
pub(in crate::ui) fn show_window(ctx: &egui::Context) {
    if !ctx.data(|d| {
        d.get_temp::<Viewer>(viewer_id())
            .is_some_and(|v| v.detached)
    }) {
        return;
    }
    let builder = egui::ViewportBuilder::default()
        .with_title("Replay viewer")
        .with_inner_size([1120., 760.])
        .with_min_inner_size([580., 480.])
        .with_resizable(true)
        .with_decorations(true)
        .with_transparent(false)
        .with_mouse_passthrough(false);
    ctx.show_viewport_deferred(window_id(), builder, |root, class| {
        let ctx = root.ctx().clone();
        let Some(mut viewer) = ctx
            .data(|d| d.get_temp::<Viewer>(viewer_id()))
            .filter(|v| v.detached)
        else {
            return;
        };
        if class != egui::ViewportClass::EmbeddedWindow
            && ctx.input(|i| i.viewport().close_requested())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            viewer.detached = false;
            ctx.data_mut(|d| d.insert_temp(viewer_id(), viewer));
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        let content = |ui: &mut egui::Ui| {
            crate::ui::common::settings_style(ui);
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    render_viewer(ui, viewer);
                });
        };
        if class == egui::ViewportClass::EmbeddedWindow {
            content(root);
        } else {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(panel::BACKGROUND).inner_margin(14))
                .show(root, content);
        }
    });
}

fn render_viewer(ui: &mut egui::Ui, mut viewer: Viewer) -> bool {
    let detached = viewer.detached;
    let dashboard = viewer.on_dashboard;
    let close = ui
        .horizontal_wrapped(|ui| {
            let close = panel::button(
                ui,
                if detached {
                    "Close replay"
                } else {
                    "‹ Library"
                },
                false,
            )
            .clicked();
            if panel::button(ui, if detached { "Dock" } else { "Pop out" }, false)
                .on_hover_text(if detached {
                    "Return to the replay library"
                } else {
                    "Open a separate resizable window"
                })
                .clicked()
            {
                viewer.detached = !detached;
            }
            if detached && ui.ctx().viewport_id() == window_id() {
                let fullscreen = ui.input(|i| i.viewport().fullscreen.unwrap_or(false));
                if panel::button(
                    ui,
                    if fullscreen {
                        "Exit full screen"
                    } else {
                        "Full screen"
                    },
                    fullscreen,
                )
                .clicked()
                    || (fullscreen && ui.input(|i| i.key_pressed(egui::Key::Escape)))
                {
                    ui.ctx()
                        .send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
                }
            }
            if matches!(viewer.result.get(), Some(Ok(_)))
                && panel::button(ui, "Dashboard", viewer.on_dashboard)
                    .on_hover_text("Show recorded stats on the separate dashboard")
                    .clicked()
            {
                viewer.on_dashboard = !viewer.on_dashboard;
            }
            ui.add(egui::Label::new(egui::RichText::new(&viewer.title).strong()).truncate());
            close
        })
        .inner;
    let ctx = ui.ctx().clone();
    if close {
        ctx.data_mut(|d| d.remove::<Viewer>(viewer_id()));
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        return false;
    }
    let mut notify = detached != viewer.detached || dashboard != viewer.on_dashboard;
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
            viewer.visible_pass = (!detached).then(|| ctx.cumulative_pass_nr());
            let before = viewer.controls.time;
            let was_playing = viewer.controls.playing;
            if detached == viewer.detached {
                viewer.controls.draw(ui, clip);
                if !viewer.controls.playing && before != viewer.controls.time {
                    ctx.request_repaint();
                }
            }
            notify |= viewer.on_dashboard
                && (was_playing != viewer.controls.playing
                    || (!viewer.controls.playing && before != viewer.controls.time)
                    || (before * 10.) as u32 != (viewer.controls.time * 10.) as u32);
        }
    }
    if notify {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
        ctx.request_repaint_of(crate::ui_repaint::dashboard_viewport_id());
    }
    ctx.data_mut(|d| d.insert_temp(viewer_id(), viewer));
    true
}

// Docked viewers must be visible in this root pass. Detached viewers have their own pass.
pub(in crate::ui) fn dashboard_feed(ctx: &egui::Context) -> Option<ReplayFeed> {
    let viewer = ctx.data(|d| d.get_temp::<Viewer>(viewer_id()))?;
    if !viewer.on_dashboard
        || (!viewer.detached && viewer.visible_pass != Some(ctx.cumulative_pass_nr()))
    {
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
    let id = viewer_id();
    ctx.data_mut(|d| {
        if let Some(mut viewer) = d.get_temp::<Viewer>(id) {
            viewer.on_dashboard = false;
            d.insert_temp(id, viewer);
        }
    });
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    ctx.request_repaint_of(window_id());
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
            boost: None,
            name: Arc::default(),
            team: None,
        };
        let clip = Clip {
            markers: vec![],
            court: clip::Court::Soccer,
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
            markers: vec![],
            court: clip::Court::Soccer,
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
            detached: false,
            visible_pass: None,
        };
        ctx.data_mut(|d| d.insert_temp(viewer_id(), viewer));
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
    fn viewer_detaches_and_redocks_without_resetting_playback() {
        use crate::ui::review_renderer::run_ui;
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let board = Arc::new(crate::ui::dashboard::ReplayBoard {
            scores: [2, 1],
            seconds: Some(162),
            players: vec![crate::ui::dashboard::ReplayPlayer {
                name: "Pilot".into(),
                damage: Some(45),
                score: 910,
                boost: Some(71),
                ..Default::default()
            }],
            ..Default::default()
        });
        let clip = Clip {
            markers: vec![],
            court: clip::Court::Soccer,
            frames: [0., 120.]
                .map(|time| Sample {
                    time,
                    board: board.clone(),
                    bodies: vec![],
                })
                .into(),
            goals: vec![],
            players: vec![],
        };
        let viewer = Viewer {
            title: "Test replay".into(),
            result: Arc::new(OnceLock::from(Ok(clip))),
            controls: Controls {
                time: 78.,
                orbit: true,
                playing: false,
                zoom: 1.6,
                speed: 0.5,
                ..Default::default()
            },
            detached: false,
            on_dashboard: true,
            visible_pass: None,
        };
        ctx.data_mut(|data| data.insert_temp(viewer_id(), viewer));
        let root_frame = |events| {
            run_ui(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760., 680.),
                    )),
                    events,
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        show(ui);
                    });
                    show_window(&ctx);
                },
            )
        };
        let frame = root_frame(vec![]);
        let pos = frame
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(t) if t.galley.text() == "Pop out" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        let click = |pressed| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        root_frame(click(true));
        let opened = root_frame(click(false));
        let render = opened.viewport_output[&window_id()]
            .viewport_ui_cb
            .as_ref()
            .unwrap();
        let child_frame = |closing| {
            let mut input = egui::RawInput {
                viewport_id: window_id(),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(580., 480.),
                )),
                ..Default::default()
            };
            let child = input.viewports.entry(window_id()).or_default();
            child.parent = Some(egui::ViewportId::ROOT);
            if closing {
                child.events.push(egui::ViewportEvent::Close);
            }
            run_ui(&ctx, input, |root| render(root))
        };
        let detached = child_frame(false);
        for label in ["Dock", "45 DMG", "71%", "910 pts", "Full screen"] {
            assert!(
                detached
                    .shapes
                    .iter()
                    .any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==label)),
                "missing {label}"
            );
        }
        assert!(Arc::ptr_eq(&dashboard_feed(&ctx).unwrap().board, &board));
        child_frame(true);
        let redocked = root_frame(vec![]);
        assert!(!redocked.viewport_output.contains_key(&window_id()));
        let viewer = ctx
            .data(|data| data.get_temp::<Viewer>(viewer_id()))
            .unwrap();
        assert!(viewer.on_dashboard && !viewer.detached && !viewer.controls.playing);
        assert!(viewer.controls.orbit);
        assert_eq!(
            (
                viewer.controls.time,
                viewer.controls.zoom,
                viewer.controls.speed
            ),
            (78., 1.6, 0.5)
        );
    }

    #[test]
    fn viewer_renders_both_cameras() {
        render_cameras(clip::Court::Soccer);
    }
    #[test]
    fn viewer_renders_hoops_in_both_cameras() {
        render_cameras(clip::Court::Hoops);
    }
    #[test]
    fn viewer_renders_vent_in_both_cameras() {
        render_cameras(clip::Court::Vent);
    }
    fn render_cameras(court: clip::Court) {
        let hoops = court == clip::Court::Hoops;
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
                boost: [Some(78), Some(35), Some(63), None, None][i],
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
        let blade_ball = court == clip::Court::Vent;
        let board = Arc::new(crate::ui::dashboard::ReplayBoard {
            blade_ball,
            scores: [1, 0],
            seconds: Some(202),
            players: bodies[..4]
                .iter()
                .enumerate()
                .map(|(i, b)| crate::ui::dashboard::ReplayPlayer {
                    name: b.name.clone(),
                    team: if blade_ball { 0 } else { (i / 2) as u8 },
                    score: [421, 212, 147, 92][i],
                    goals: u32::from(i == 0),
                    shots: 2,
                    saves: 1,
                    boost: b.boost,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        });
        let clip = Clip {
            markers: vec![
                clip::Marker {
                    time: 97.4,
                    position: [-1650., 1200., 30.],
                    respawn: false,
                },
                clip::Marker {
                    time: 97.7,
                    position: bodies[0].position,
                    respawn: true,
                },
            ],
            court,
            frames: vec![
                Sample {
                    board: board.clone(),
                    time: 0.,
                    bodies: bodies.clone(),
                },
                Sample {
                    time: 320.,
                    bodies,
                    board,
                },
            ],
            goals: [(42., 0, "Nova"), (172., 1, "Aspen"), (245., 0, "Flint")]
                .into_iter()
                .filter(|_| !blade_ball)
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
            let size = match focus {
                Focus::Player(_) => [1120., 760.],
                Focus::Ball => [580., 560.],
                _ => [800., 650.],
            };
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
                        assert!(
                            ui.min_rect().width() <= size[0],
                            "viewer width {} for {size:?}",
                            ui.min_rect().width()
                        );
                    });
                },
            );
            let path = std::env::var_os("RL_VIEWER_PREVIEW").map(|dir| {
                if court == clip::Court::Vent {
                    return Path::new(&dir).join(match focus {
                        Focus::Player(_) => "vent-player.png",
                        Focus::Ball => "vent-ball.png",
                        Focus::Field if orbit => "vent-orbit.png",
                        Focus::Field => "vent-top.png",
                    });
                }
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
