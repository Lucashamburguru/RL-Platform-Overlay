use crate::state::AppState;
use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::boost_hud::{render_teammate_boost, render_teammate_boost_position_preview};
use super::dashboard::{DashboardViewportState, render_dashboard_viewport};
use super::debug::render_debug_settings_tab;
use super::hotkeys::handle_focused_hotkeys;
use super::lobby_overlay::render_overlay;
use super::session_hud::render_session_overlay;
use super::settings::OverlaySubtab;
use super::settings::{
    ArrangeHudAction, render_boost_settings_tab, render_history_settings_tab,
    render_launch_controls, render_overlay_settings_tab, render_overlay_subtabs,
    render_replays_settings_tab, render_session_settings_tab, render_settings_tabs,
    render_setup_settings_tab, render_support_settings_tab, render_update_notice,
};
#[cfg(not(feature = "microsoft-store"))]
use super::settings::{ItemSwapperAction, ItemSwapperUiState, render_item_swapper_settings_tab};

#[derive(Clone, Copy, Debug, PartialEq)]
struct HudPositionSnapshot {
    lobby: Option<[f32; 2]>,
    boost: Option<[f32; 2]>,
    session: Option<[f32; 2]>,
}

impl HudPositionSnapshot {
    fn from_config(config: &crate::state::Config) -> Self {
        Self {
            lobby: config.lobby_manual_position,
            boost: config.teammate_boost_manual_position,
            session: config.session_manual_position,
        }
    }

    fn restore(self, config: &mut crate::state::Config) {
        config.lobby_manual_position = self.lobby;
        config.teammate_boost_manual_position = self.boost;
        config.session_manual_position = self.session;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmAction {
    ResetConfig,
    ClearUploadCache,
    #[cfg(not(feature = "microsoft-store"))]
    AlphaBoostApply,
    #[cfg(not(feature = "microsoft-store"))]
    AlphaBoostRestore,
    #[cfg(not(feature = "microsoft-store"))]
    ItemSwapApply,
    DeleteBackups,
    ClearHistory,
}

pub struct MainApp {
    #[cfg(target_os = "linux")]
    wayland_overlay: Option<super::wayland_overlay::WaylandOverlay>,
    encounter_notice: super::encounter_notice::EncounterNotice,
    state: Arc<AppState>,
    repaint_context: Option<Arc<egui::Context>>,
    settings_tab: SettingsTab,
    overlay_subtab: OverlaySubtab,
    is_rl_running: bool,
    rl_process_detection_detail: String,
    last_rl_check: std::time::Instant,
    last_runtime_log: Option<std::time::Instant>,
    last_logged_show_settings: Option<bool>,
    last_settings_requested: bool,
    #[allow(clippy::type_complexity)]
    last_viewport_state: Option<(bool, bool, bool, bool, Option<egui::Pos2>, [f32; 2])>,
    dashboard_viewport_state: DashboardViewportState,
    #[allow(dead_code)]
    hwnd: Option<isize>,
    rocket_league_process_watcher: crate::assets::RocketLeagueProcessWatcher,
    launched_by_layout_mode: bool,
    hud_position_snapshot: Option<HudPositionSnapshot>,
    confirm_modal: Option<ConfirmAction>,
    tos_accepted: bool,
    history_search_query: String,
    #[cfg(not(feature = "microsoft-store"))]
    item_swapper_ui: ItemSwapperUiState,
    #[cfg(not(feature = "microsoft-store"))]
    pending_item_swap: Option<(String, String, crate::item_swapper::SoundChoice)>,
    #[cfg(not(feature = "microsoft-store"))]
    item_swap_risk_accepted: bool,
    settings_content_overflow: bool,
}

impl MainApp {
    pub fn new(state: Arc<AppState>, hwnd: Option<isize>) -> Self {
        Self {
            #[cfg(target_os = "linux")]
            wayland_overlay: None,
            encounter_notice: super::encounter_notice::EncounterNotice::default(),
            state,
            repaint_context: None,
            settings_tab: SettingsTab::Overlay,
            overlay_subtab: OverlaySubtab::Lobby,
            is_rl_running: false,
            rl_process_detection_detail: "not checked".to_string(),
            last_rl_check: std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(5))
                .unwrap_or_else(std::time::Instant::now),
            last_logged_show_settings: None,
            last_settings_requested: false,
            last_runtime_log: None,
            last_viewport_state: None,
            dashboard_viewport_state: DashboardViewportState::default(),
            hwnd,
            rocket_league_process_watcher: crate::assets::RocketLeagueProcessWatcher::new(),
            launched_by_layout_mode: false,
            hud_position_snapshot: None,
            confirm_modal: None,
            tos_accepted: false,
            history_search_query: String::new(),
            #[cfg(not(feature = "microsoft-store"))]
            item_swapper_ui: ItemSwapperUiState::default(),
            #[cfg(not(feature = "microsoft-store"))]
            pending_item_swap: None,
            #[cfg(not(feature = "microsoft-store"))]
            item_swap_risk_accepted: false,
            settings_content_overflow: false,
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn start_wayland_overlay(&mut self) {
        self.wayland_overlay = super::wayland_overlay::WaylandOverlay::start(self.state.clone());
    }

    fn uses_native_overlay(&self, launched: bool, layout_mode: bool) -> bool {
        #[cfg(target_os = "linux")]
        if self
            .wayland_overlay
            .as_ref()
            .is_some_and(|overlay| overlay.ready())
        {
            return launched && layout_mode;
        }
        let _ = layout_mode;
        launched
    }

    fn sync_settings_window(&mut self, ctx: &egui::Context) {
        if self.repaint_context.as_deref() != Some(ctx) {
            self.repaint_context = Some(self.state.ui_repaint.bind(ctx));
        }
        let requested = self.state.flags.is_settings_visible.load(Ordering::SeqCst);
        if requested && !self.last_settings_requested {
            // eframe can run logic without UI while the window is occluded or
            // minimized. Restore it here so opening settings can resume drawing.
            for command in [
                egui::ViewportCommand::Visible(true),
                egui::ViewportCommand::Minimized(false),
                egui::ViewportCommand::Focus,
            ] {
                ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, command);
            }
            ctx.request_repaint();
        }
        self.last_settings_requested = requested;
    }

    fn refresh_rocket_league_process_detection(&mut self) {
        let now = std::time::Instant::now();
        if !should_poll_rocket_league_process(now, self.last_rl_check) {
            return;
        }

        let detection = self.rocket_league_process_watcher.detect();
        if !self.is_rl_running && detection.running {
            let setup_result = self.state.system.stats_api_setup_result.load();
            if setup_result.restart_required {
                self.state.system.stats_api_setup_result.store(Arc::new(
                    crate::setup::StatsApiSetupResult {
                        restart_required: false,
                        message: "Rocket League restart detected. The Stats API setting should now be active."
                            .to_string(),
                        ..(**setup_result).clone()
                    },
                ));
            }
        }
        self.is_rl_running = detection.running;
        self.rl_process_detection_detail = detection.detail;
        self.last_rl_check = now;
    }
}

fn should_poll_rocket_league_process(
    now: std::time::Instant,
    last_check: std::time::Instant,
) -> bool {
    now.duration_since(last_check) >= std::time::Duration::from_secs(2)
}

#[cfg(all(test, not(feature = "microsoft-store")))]
#[path = "page_tour.rs"]
mod page_tour;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrange_hud_drag_done_and_cancel_complete_with_live_repaints() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                let game = tempfile::tempdir().unwrap();
                let game_config = game.path().join("TAGame/Config");
                std::fs::create_dir_all(&game_config).unwrap();
                std::fs::write(
                    game_config.join("DefaultStatsAPI.ini"),
                    "[TAGame.MatchStatsExporter_TA]\nPacketSendRate=30\nPort=49123\n",
                )
                .unwrap();
                state.update_config(|config| {
                    config.rocket_league_path = game.path().to_string_lossy().into_owned();
                    config.dashboard_enabled = false;
                    config.session_overlay_enabled = true;
                    config.show_teammate_boost = true;
                    // Keep all three drag handles clear of the settings window.
                    config.lobby_manual_position = Some([0.65, 0.1]);
                    config.session_manual_position = Some([0.65, 0.45]);
                    config.teammate_boost_manual_position = Some([0.65, 0.7]);
                });
                let mut app = MainApp::new(state.clone(), None);
                app.last_rl_check = std::time::Instant::now();
                let ctx = egui::Context::default();
                let mut frame = eframe::Frame::_new_kittest();
                let mut render = |events| {
                    crate::ui::review_renderer::run_ui(
                        &ctx,
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1920.0, 1080.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |ui| {
                            eframe::App::logic(&mut app, &ctx, &mut frame);
                            eframe::App::ui(&mut app, ui, &mut frame);
                        },
                    )
                };
                let mut saved_positions = None;
                for label in ["Arrange HUD", "Done", "Arrange HUD", "Cancel"] {
                    tx.send(format!("rendering before {label}")).unwrap();
                    for _ in 0..3 {
                        let _ = render(vec![]);
                    }
                    let output = render(vec![]);
                    let pos = output
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::epaint::Shape::Text(text) = &shape.shape
                                && text.galley.text() == label
                            {
                                Some(text.visual_bounding_rect().center())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| panic!("missing button: {label}"));
                    tx.send(format!("clicking {label}")).unwrap();
                    for pressed in [true, false] {
                        let _ = render(vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ]);
                    }
                    let arranging = label == "Arrange HUD";
                    assert_eq!(state.system.config.load().layout_mode, arranging);
                    assert_eq!(state.flags.is_launched.load(Ordering::SeqCst), arranging);
                    if arranging {
                        for _ in 0..3 {
                            let _ = render(vec![]);
                        }
                        let output = render(vec![]);
                        let handles: Vec<_> = output
                            .shapes
                            .iter()
                            .filter_map(|shape| {
                                if let egui::epaint::Shape::Text(text) = &shape.shape
                                    && text.galley.text() == "Drag to move"
                                {
                                    Some(text.visual_bounding_rect().center())
                                } else {
                                    None
                                }
                            })
                            .collect();
                        assert_eq!(handles.len(), 3);
                        let before = HudPositionSnapshot::from_config(&state.system.config.load());
                        for pos in handles {
                            tx.send("dragging a HUD panel".to_owned()).unwrap();
                            let _ = render(vec![
                                egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed: true,
                                    modifiers: egui::Modifiers::NONE,
                                },
                            ]);
                            let end = pos + egui::vec2(70.0, 30.0);
                            let _ = render(vec![egui::Event::PointerMoved(end)]);
                            let _ = render(vec![egui::Event::PointerButton {
                                pos: end,
                                button: egui::PointerButton::Primary,
                                pressed: false,
                                modifiers: egui::Modifiers::NONE,
                            }]);
                        }
                        let after = HudPositionSnapshot::from_config(&state.system.config.load());
                        assert_ne!(after.lobby, before.lobby);
                        assert_ne!(after.boost, before.boost);
                        assert_ne!(after.session, before.session);
                    } else if label == "Done" {
                        saved_positions = Some(HudPositionSnapshot::from_config(
                            &state.system.config.load(),
                        ));
                    } else {
                        assert_eq!(
                            Some(HudPositionSnapshot::from_config(
                                &state.system.config.load()
                            )),
                            saved_positions
                        );
                    }
                }
            });
            tx.send("complete".to_owned()).unwrap();
        });
        let mut stage = "starting".to_owned();
        loop {
            stage = rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap_or_else(|error| panic!("Arrange HUD stalled while {stage}: {error}"));
            if stage == "complete" {
                break;
            }
        }
    }

    #[test]
    fn global_f1_restores_settings_without_a_ui_pass() {
        let state = AppState::new();
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
        let mut app = MainApp::new(state.clone(), None);
        let ctx = egui::Context::default();
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.minimized = Some(true);
        viewport.occluded = Some(true);
        let _ = ctx.run_logic(&input, |ctx| app.sync_settings_window(ctx));
        crate::input::toggle_settings_hotkey(&state, "rdev");
        let output = ctx.run_logic(&input, |ctx| app.sync_settings_window(ctx));
        let commands = &output.viewport_commands[&egui::ViewportId::ROOT];
        assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
        assert!(commands.contains(&egui::ViewportCommand::Minimized(false)));
        assert!(commands.contains(&egui::ViewportCommand::Focus));
        // Opening once must not keep stealing focus on subsequent logic ticks.
        let output = ctx.run_logic(&input, |ctx| app.sync_settings_window(ctx));
        assert!(
            output
                .viewport_commands
                .values()
                .all(|commands| !commands.contains(&egui::ViewportCommand::Focus))
        );
    }

    #[test]
    fn setup_account_selection_releases_config_guard_and_persists_identity() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let state = AppState::new();
                state.update_local_player_identity(crate::state::LocalPlayerIdentity {
                    name: "Current".into(),
                    platform: "Steam".into(),
                    primary_id: "Steam|current|0".into(),
                });
                let other = crate::state::PlayerInfo {
                    name: "Other".into(),
                    platform: "Steam".into(),
                    primary_id: "Steam|other|0".into(),
                    team: 1,
                    ..Default::default()
                };
                state
                    .game
                    .players
                    .store(Arc::new(std::collections::HashMap::from([(
                        crate::state::PlayerKey::from_account(&other).unwrap(),
                        other,
                    )])));
                let mut app = MainApp::new(state.clone(), None);
                app.settings_tab = SettingsTab::Setup;
                app.last_rl_check = std::time::Instant::now();
                let ctx = egui::Context::default();
                for theme in [egui::Theme::Dark, egui::Theme::Light] {
                    ctx.style_mut_of(theme, |style| style.animation_time = 0.0);
                }
                let mut render = |events| {
                    crate::ui::review_renderer::run_ui(
                        &ctx,
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(1100.0, 1000.0),
                            )),
                            events,
                            ..Default::default()
                        },
                        |root_ui| {
                            egui::CentralPanel::default().show(root_ui, |ui| {
                                app.render_settings_content(ui, &ctx, false);
                            });
                        },
                    )
                };
                for label in ["Your account", "Current", "Other · Steam"] {
                    for _ in 0..3 {
                        let _ = render(Vec::new());
                    }
                    let output = render(Vec::new());
                    let pos = output
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::epaint::Shape::Text(text) = &shape.shape
                                && text.galley.text() == label
                            {
                                Some(text.visual_bounding_rect().center())
                            } else {
                                None
                            }
                        })
                        .unwrap_or_else(|| panic!("missing account control: {label}"));
                    for pressed in [true, false] {
                        let _ = render(vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::default(),
                            },
                        ]);
                    }
                }
                assert_eq!(
                    state.game.local_player_identity.load().primary_id,
                    "Steam|other|0"
                );
                assert_eq!(state.game.local_player_name.load().as_str(), "Other");
                assert_eq!(state.game.local_team.load(Ordering::SeqCst), 1);
                state.flush_config().unwrap();
                let (saved, _) =
                    crate::state::Config::load_from_path(state.paths.config_path.clone());
                assert_eq!(
                    saved.cached_local_player_identity.primary_id,
                    "Steam|other|0"
                );
            });
            tx.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(10))
            .expect("Setup account selection failed or blocked on the config mutex");
    }

    #[tokio::test]
    async fn root_ui_keeps_overlay_transparent_and_click_through() {
        let state = AppState::new();
        state.flags.is_launched.store(true, Ordering::SeqCst);
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
        state.update_config(|config| {
            config.dashboard_enabled = false;
            config.layout_mode = false;
        });
        let mut app = MainApp::new(state, None);
        app.last_rl_check = std::time::Instant::now();
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let output = crate::ui::review_renderer::run_ui(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 720.0),
                )),
                ..Default::default()
            },
            |ui| eframe::App::ui(&mut app, ui, &mut frame),
        );
        assert_eq!(
            eframe::App::clear_color(&app, &egui::Visuals::dark()),
            [0.0; 4]
        );
        let commands = &output.viewport_output[&egui::ViewportId::ROOT].commands;
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::MousePassthrough(true)))
        );
        assert!(commands.iter().any(|command| matches!(
            command,
            egui::ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop)
        )));
    }

    #[tokio::test]
    async fn hidden_window_logic_still_logs_health_and_accepts_exit() {
        let state = AppState::new();
        state.flags.should_exit.store(true, Ordering::SeqCst);
        let mut app = MainApp::new(state, None);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let output = ctx.run_logic(&egui::RawInput::default(), |ctx| {
            eframe::App::logic(&mut app, ctx, &mut frame);
        });
        assert!(app.last_runtime_log.is_some());
        assert!(
            output.viewport_commands[&egui::ViewportId::ROOT]
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Close))
        );
    }

    #[tokio::test]
    async fn settled_huds_only_animate_low_boost() {
        for mode in ["lobby", "session", "boost_high", "boost_empty", "boost_low"] {
            let state = AppState::new();
            state.update_config(|config| {
                config.dashboard_enabled = false;
                config.layout_mode = false;
                config.session_overlay_enabled = mode == "session";
                config.session_overlay_follow_lobby_hotkey = false;
                config.show_teammate_boost = mode.starts_with("boost");
            });
            state.flags.is_launched.store(true, Ordering::SeqCst);
            state
                .flags
                .is_settings_visible
                .store(false, Ordering::SeqCst);
            state
                .flags
                .is_visible
                .store(mode == "lobby", Ordering::SeqCst);
            state.game.local_team.store(0, Ordering::SeqCst);
            if mode != "boost_empty" {
                let teammate = crate::state::PlayerInfo {
                    name: "Teammate".into(),
                    team: 0,
                    boost: if mode == "boost_low" { 10 } else { 80 },
                    boost_known: true,
                    ..Default::default()
                };
                state
                    .game
                    .players
                    .store(Arc::new(std::collections::HashMap::from([(
                        crate::state::PlayerKey::for_match(&teammate, "test", None, 0),
                        teammate,
                    )])));
            }
            let mut app = MainApp::new(state, None);
            let ctx = egui::Context::default();
            let mut frame = eframe::Frame::_new_kittest();
            for pass in 0..12 {
                let output = crate::ui::review_renderer::run_ui(
                    &ctx,
                    egui::RawInput {
                        time: Some(pass as f64),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1280.0, 720.0),
                        )),
                        ..Default::default()
                    },
                    |ui| eframe::App::ui(&mut app, ui, &mut frame),
                );
                if pass >= 8 {
                    let root = &output.viewport_output[&egui::ViewportId::ROOT];
                    if mode == "boost_low" {
                        assert!(root.repaint_delay <= Duration::from_millis(16));
                    } else {
                        assert!(
                            root.repaint_delay >= Duration::from_millis(900),
                            "{mode} still requests rapid redraws: {:?}; causes: {:?}",
                            root.repaint_delay,
                            ctx.repaint_causes()
                        );
                    }
                    assert!(
                        !root.commands.iter().any(|command| matches!(
                            command,
                            egui::ViewportCommand::WindowLevel(_)
                        ))
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn settings_pages_fit_supported_sizes_and_keep_footer_visible() {
        let state = AppState::new();
        state.update_config(|config| {
            config.rocket_league_path.clear();
            config.replays_folder.clear();
            config.ballchasing_api_key.clear();
            config.history_enabled = true;
            config.session_overlay_display = crate::session::SessionOverlayDisplay::Expanded;
            config.session_overlay_scale = 2.5;
            config.ui_scale = 2.5;
        });
        state.history.all_players_snapshot.store(Arc::new(
            crate::history::HistoryPlayersSnapshot {
                loaded: true,
                players: vec![crate::history::PlayerHistorySummary {
                    player_key: "sample".into(),
                    name: "Sample player 漢字 with a long display name".into(),
                    platform: "Steam".into(),
                    games_with: 15,
                    games_against: 3,
                    wins_with: 9,
                    losses_with: 6,
                    ..Default::default()
                }],
                ..Default::default()
            },
        ));
        state
            .history
            .totals
            .store(Arc::new(crate::history::HistoryTotals {
                matches: 18,
                players: 1,
                wins: 10,
                losses: 8,
            }));
        *state.history.status.lock().unwrap() = "History ready.".into();
        state.replays.merged_metadata_cache.store(Arc::new(
            crate::replay_metadata::ReplayMetadataSnapshot {
                entries: std::collections::HashMap::from([(
                    "sample.replay".into(),
                    crate::replay_metadata::ReplayMetadataEntry {
                        filename: "sample.replay".into(),
                        display_name: "Sample match with a long title".into(),
                        file_size: 1024,
                        map_name: "Stadium_P".into(),
                        date: "2026-09-05:12-48-00".into(),
                        ..Default::default()
                    },
                )]),
                ..Default::default()
            },
        ));
        for size in [[640.0, 600.0], [760.0, 820.0], [1100.0, 900.0]] {
            for zoom in [1.0, 1.25] {
                let ctx = egui::Context::default();
                if std::env::var_os("RL_OVERLAY_REVIEW_DIR").is_some() {
                    super::super::fonts::install_fallbacks(&ctx);
                }
                let mut renderer = super::super::review_renderer::ReviewRenderer::default();
                let warmup = crate::ui::review_renderer::run_ui(
                    &ctx,
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(size[0], size[1]),
                        )),
                        ..Default::default()
                    },
                    |_| {},
                );
                renderer.capture(&ctx, &warmup, size, None);
                ctx.set_zoom_factor(zoom);
                let mut app = MainApp::new(state.clone(), None);
                for (tab, overlay_subtab) in [
                    (SettingsTab::Setup, OverlaySubtab::Lobby),
                    (SettingsTab::Overlay, OverlaySubtab::Lobby),
                    (SettingsTab::Dashboard, OverlaySubtab::Lobby),
                    (SettingsTab::Session, OverlaySubtab::Lobby),
                    (SettingsTab::Overlay, OverlaySubtab::Session),
                    (SettingsTab::Overlay, OverlaySubtab::Boost),
                    #[cfg(not(feature = "microsoft-store"))]
                    (SettingsTab::ItemSwapper, OverlaySubtab::Lobby),
                    (SettingsTab::Replays, OverlaySubtab::Lobby),
                    (SettingsTab::Tournaments, OverlaySubtab::Lobby),
                    (SettingsTab::History, OverlaySubtab::Lobby),
                    (SettingsTab::Support, OverlaySubtab::Lobby),
                ] {
                    app.settings_tab = tab;
                    app.overlay_subtab = overlay_subtab;
                    app.last_rl_check = std::time::Instant::now();
                    for frame in 0..6 {
                        let mut input = egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(size[0], size[1]),
                            )),
                            ..Default::default()
                        };
                        input
                            .viewports
                            .get_mut(&egui::ViewportId::ROOT)
                            .unwrap()
                            .inner_rect = input.screen_rect;
                        input
                            .viewports
                            .get_mut(&egui::ViewportId::ROOT)
                            .unwrap()
                            .native_pixels_per_point = Some(1.0);
                        if frame == 1 {
                            input.events.push(egui::Event::Key {
                                key: egui::Key::Tab,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: egui::Modifiers::default(),
                            });
                        }
                        if frame == 3 {
                            input
                                .events
                                .push(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
                            input.events.push(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                phase: egui::TouchPhase::Move,
                                delta: egui::vec2(0.0, -450.0),
                                modifiers: egui::Modifiers::default(),
                            });
                        }
                        let output = crate::ui::review_renderer::run_ui(&ctx, input, |root_ui| {
                            let ctx = &root_ui.ctx().clone();
                            egui::CentralPanel::default().show(root_ui, |ui| {
                                app.render_settings_content(ui, ctx, false);
                                assert!(
                                    ui.min_rect().right() <= size[0] + 1.0,
                                    "{tab:?} overflow at {size:?}, zoom {zoom}: {:?}",
                                    ui.min_rect()
                                );
                                assert!(
                                    ui.min_rect().bottom() <= size[1] + 1.0,
                                    "{tab:?} footer overflow at {size:?}, zoom {zoom}: {:?}",
                                    ui.min_rect()
                                );
                            });
                        });
                        if size == [760.0, 820.0] && zoom == 1.0 && frame == 0 {
                            assert!(
                                !app.settings_content_overflow,
                                "{tab:?} requires scrolling at the default window size"
                            );
                        }
                        let quit_shape = output.shapes.iter().find_map(|shape| {
                            if let egui::epaint::Shape::Text(text) = &shape.shape
                                && text.galley.text() == "Quit"
                            {
                                Some((shape.clip_rect, text.visual_bounding_rect()))
                            } else {
                                None
                            }
                        });
                        let Some((quit_clip, quit_rect)) = quit_shape else {
                            panic!("footer missing on {tab:?}");
                        };
                        assert!(
                            quit_clip.intersects(quit_rect)
                                && quit_rect.top() >= 0.0
                                && quit_rect.bottom() <= size[1],
                            "footer is clipped on {tab:?}: {quit_rect:?}, clip={quit_clip:?}"
                        );
                        if frame == 1 {
                            assert!(
                                ctx.memory(|memory| memory.focused().is_some()),
                                "keyboard navigation has no focus on {tab:?}"
                            );
                        }
                        let path = std::env::var_os("RL_OVERLAY_REVIEW_DIR")
                            .filter(|_| {
                                size == [760.0, 820.0] && zoom == 1.0 && (frame == 2 || frame == 5)
                            })
                            .map(|directory| {
                                let directory = std::path::PathBuf::from(directory);
                                std::fs::create_dir_all(&directory).unwrap();
                                directory.join(format!(
                                    "{tab:?}_{overlay_subtab:?}{}.png",
                                    if frame == 5 { "_scrolled" } else { "" }
                                ))
                            });
                        renderer.capture(&ctx, &output, size, path.as_deref());
                    }
                }
            }
        }
    }

    #[tokio::test]
    async fn floating_settings_do_not_grow_to_monitor_height() {
        let state = AppState::new();
        for (size, zoom, arranging) in [
            ([640.0, 600.0], 1.0, false),
            ([760.0, 720.0], 1.0, false),
            ([760.0, 720.0], 1.25, false),
            ([640.0, 600.0], 1.0, true),
        ] {
            state.update_config(|config| config.layout_mode = arranging);
            for (tab, overlay_subtab) in [
                (SettingsTab::Setup, OverlaySubtab::Lobby),
                (SettingsTab::Overlay, OverlaySubtab::Lobby),
                (SettingsTab::Overlay, OverlaySubtab::Session),
                (SettingsTab::Dashboard, OverlaySubtab::Lobby),
                (SettingsTab::Session, OverlaySubtab::Lobby),
                (SettingsTab::Overlay, OverlaySubtab::Boost),
                #[cfg(not(feature = "microsoft-store"))]
                (SettingsTab::ItemSwapper, OverlaySubtab::Lobby),
                (SettingsTab::Replays, OverlaySubtab::Lobby),
                (SettingsTab::Tournaments, OverlaySubtab::Lobby),
                (SettingsTab::History, OverlaySubtab::Lobby),
                (SettingsTab::Support, OverlaySubtab::Lobby),
            ] {
                let ctx = egui::Context::default();
                ctx.set_zoom_factor(zoom);
                let mut app = MainApp::new(state.clone(), None);
                app.settings_tab = tab;
                app.overlay_subtab = overlay_subtab;
                app.last_rl_check = std::time::Instant::now();
                let mut settled_height = None;
                for frame in 0..120 {
                    let _ = crate::ui::review_renderer::run_ui(
                        &ctx,
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(2560.0, 1440.0),
                            )),
                            ..Default::default()
                        },
                        |root_ui| {
                            let ctx = &root_ui.ctx().clone();
                            let window = egui::Window::new("RL Overlay Settings")
                                .default_pos([16.0, 16.0])
                                .default_size(size)
                                .min_width(640.0)
                                .min_height(520.0)
                                .constrain_to(ctx.viewport_rect().shrink(8.0))
                                .show(ctx, |ui| app.render_settings_content(ui, ctx, true))
                                .unwrap();
                            let height = window.response.rect.height();
                            if frame == 5 {
                                settled_height = Some(height);
                            }
                            if frame > 5 {
                                assert!(
                                    height <= settled_height.unwrap() + 1.0,
                                    "{tab:?} at {size:?} grew on frame {frame}: {height} vs {settled_height:?}"
                                );
                            }
                            assert!(
                                height < size[1] + 100.0,
                                "{tab:?} settings exceed intended height: {height}"
                            );
                        },
                    );
                }
            }
        }
    }

    #[test]
    fn process_polling_rechecks_after_interval_even_if_running() {
        let now = std::time::Instant::now();
        assert!(should_poll_rocket_league_process(
            now,
            now - std::time::Duration::from_secs(2)
        ));
        assert!(!should_poll_rocket_league_process(
            now,
            now - std::time::Duration::from_millis(1500)
        ));
    }

    #[test]
    fn hud_position_snapshot_restores_all_movable_panels() {
        let mut config = crate::state::Config {
            lobby_manual_position: Some([0.1, 0.2]),
            teammate_boost_manual_position: None,
            session_manual_position: Some([0.3, 0.4]),
            ..Default::default()
        };
        let snapshot = HudPositionSnapshot::from_config(&config);

        config.lobby_manual_position = None;
        config.teammate_boost_manual_position = Some([0.5, 0.6]);
        config.session_manual_position = None;
        snapshot.restore(&mut config);

        assert_eq!(config.lobby_manual_position, Some([0.1, 0.2]));
        assert_eq!(config.teammate_boost_manual_position, None);
        assert_eq!(config.session_manual_position, Some([0.3, 0.4]));
    }

    #[test]
    fn static_content_uses_slow_fallback_but_interaction_stays_fast() {
        assert_eq!(repaint_delay(false, false, false), Duration::from_secs(1));
        assert_eq!(
            repaint_delay(true, false, false),
            Duration::from_millis(250)
        );
        assert_eq!(repaint_delay(false, true, false), Duration::from_millis(16));
        assert_eq!(repaint_delay(true, false, true), Duration::from_millis(16));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsTab {
    Setup,
    Overlay,
    Dashboard,
    Session,
    #[cfg(not(feature = "microsoft-store"))]
    ItemSwapper,
    Replays,
    Tournaments,
    History,
    Support,
    Debug,
}

impl eframe::App for MainApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let is_launched = self.state.flags.is_launched.load(Ordering::SeqCst);
        if self.uses_native_overlay(is_launched, self.state.system.config.load().layout_mode) {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [0.12, 0.12, 0.12, 1.0]
        }
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_settings_window(ctx);
        let now = std::time::Instant::now();
        if self
            .last_runtime_log
            .is_none_or(|last| now.duration_since(last) >= Duration::from_secs(30))
        {
            crate::crash_logging::log_runtime_health(&self.state);
            self.last_runtime_log = Some(now);
        }

        if self.state.flags.should_exit.load(Ordering::SeqCst) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, root_ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root_ui.ctx().clone();
        if self.repaint_context.as_deref() != Some(ctx) {
            self.repaint_context = Some(self.state.ui_repaint.bind(ctx));
        }
        ctx.set_zoom_factor(1.0);

        if self.state.flags.should_exit.load(Ordering::SeqCst) {
            return;
        }

        let is_launched = self.state.flags.is_launched.load(Ordering::SeqCst);
        let is_recording_any = self.state.hotkeys.is_recording_kb.load(Ordering::SeqCst)
            || self.state.hotkeys.is_recording_ctrl.load(Ordering::SeqCst)
            || self
                .state
                .hotkeys
                .is_recording_settings
                .load(Ordering::SeqCst)
            || self
                .state
                .hotkeys
                .is_recording_launch
                .load(Ordering::SeqCst);
        // Process focused input in both launcher and overlay modes, before
        // deriving visibility and mouse passthrough for this frame.
        if !is_recording_any {
            handle_focused_hotkeys(ctx, &self.state, is_launched);
            self.sync_settings_window(ctx);
        }
        let is_launched = self.state.flags.is_launched.load(Ordering::SeqCst);
        let show_settings =
            self.state.flags.is_settings_visible.load(Ordering::SeqCst) || is_recording_any;
        if self
            .state
            .system
            .stats_api_setup_attention_requested
            .swap(false, Ordering::SeqCst)
        {
            self.settings_tab = SettingsTab::Setup;
        }

        // Leaving the guided arrangement workflow without Done behaves like Cancel.
        let mut config = self.state.system.config.load();
        if (!show_settings || !is_launched) && config.layout_mode {
            let snapshot = self.hud_position_snapshot.take();
            self.state.update_config(|config| {
                if let Some(snapshot) = snapshot {
                    snapshot.restore(config);
                }
                config.layout_mode = false;
            });
            config = self.state.system.config.load();
            if self.launched_by_layout_mode {
                self.state.flags.is_launched.store(false, Ordering::SeqCst);
                self.launched_by_layout_mode = false;
            }
        }
        let is_launched =
            if config.dashboard_enabled && !config.dashboard_keep_overlay_enabled && is_launched {
                self.state.flags.is_launched.store(false, Ordering::SeqCst);
                false
            } else {
                is_launched
            };

        let lobby_hotkey_visible = self.state.flags.is_visible.load(Ordering::SeqCst);
        let show_hud = is_launched && (lobby_hotkey_visible || config.layout_mode);
        let show_session_overlay = is_launched
            && config.session_overlay_enabled
            && (!config.session_overlay_follow_lobby_hotkey
                || lobby_hotkey_visible
                || config.layout_mode);
        let show_boost_position_preview =
            (is_launched && config.show_teammate_boost && config.layout_mode)
                || (show_settings
                    && self.settings_tab == SettingsTab::Overlay
                    && self.overlay_subtab == OverlaySubtab::Boost
                    && config.show_teammate_boost);
        let show_boost_hud =
            is_launched && config.show_teammate_boost && !show_settings && !config.layout_mode;
        let show_dashboard = config.dashboard_enabled;
        let native_overlay = self.uses_native_overlay(is_launched, config.layout_mode);
        let mouse_passthrough = native_overlay && !show_settings && !config.layout_mode;
        #[allow(unused_mut)]
        let mut target_size = if native_overlay {
            config.window_size
        } else {
            [760.0, 820.0]
        };

        #[allow(unused_mut)]
        let mut target_pos = None;
        #[allow(unused_mut)]
        let mut fullscreen = false;

        #[cfg(target_os = "windows")]
        if is_launched && let Some(hwnd) = self.hwnd {
            use winapi::shared::windef::HWND;
            use winapi::um::winuser::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            };
            let hwnd_val = hwnd as HWND;
            unsafe {
                let hmonitor = MonitorFromWindow(hwnd_val, MONITOR_DEFAULTTONEAREST);
                let mut info: MONITORINFO = std::mem::zeroed();
                info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFO as *mut _) != 0 {
                    let scale = ctx.pixels_per_point();
                    let monitor_x = info.rcMonitor.left as f32 / scale;
                    let monitor_y = info.rcMonitor.top as f32 / scale;
                    let monitor_w = (info.rcMonitor.right - info.rcMonitor.left) as f32 / scale;
                    let monitor_h = (info.rcMonitor.bottom - info.rcMonitor.top) as f32 / scale;

                    target_pos = Some(egui::pos2(monitor_x, monitor_y));
                    target_size = [monitor_w, monitor_h - 1.0];
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        if native_overlay {
            fullscreen = true;
        }

        // Style enforcement on Windows
        #[cfg(target_os = "windows")]
        if let Some(hwnd) = self.hwnd {
            use winapi::shared::windef::HWND;
            use winapi::um::winuser::{GWL_EXSTYLE, GetWindowLongW, WS_EX_LAYERED};
            let hwnd_val = hwnd as HWND;
            unsafe {
                let ex_style = GetWindowLongW(hwnd_val, GWL_EXSTYLE);
                let is_layered = (ex_style & WS_EX_LAYERED as i32) != 0;
                if is_launched != is_layered {
                    set_window_transparency(hwnd, is_launched);
                }
                enforce_borderless_style(hwnd, !is_launched);
            }
        }

        let viewport_state = (
            native_overlay,
            show_settings,
            mouse_passthrough,
            fullscreen,
            target_pos,
            target_size,
        );
        if self.last_viewport_state != Some(viewport_state) {
            if native_overlay {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::AlwaysOnTop,
                ));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(fullscreen));
            ctx.send_viewport_cmd(egui::ViewportCommand::MousePassthrough(mouse_passthrough));
            if self
                .last_viewport_state
                .is_none_or(|previous| previous.0 != native_overlay)
                || (native_overlay
                    && self
                        .last_viewport_state
                        .is_some_and(|previous| previous.5 != target_size))
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_size.into()));
            }
            if let Some(pos) = target_pos {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
            }
            ctx.request_repaint();
            self.last_viewport_state = Some(viewport_state);
        }

        if native_overlay {
            // 1. Unified Background (Transparent)
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(egui::Color32::from_rgba_unmultiplied(0, 0, 0, 0)))
                .show(root_ui, |_ui| {
                    if show_hud {
                        render_overlay(ctx, &self.state);
                        self.encounter_notice.render(ctx, &self.state);
                        super::tournaments::reminder(ctx, &self.state);
                    }
                    if show_session_overlay {
                        render_session_overlay(ctx, &self.state);
                    }

                    if self.last_logged_show_settings != Some(show_settings) {
                        crate::input::append_hotkey_debug_log(
                            self.state.debug_logging_enabled.load(Ordering::SeqCst),
                            format!(
                                "ui_show_settings visible={show_settings} launched={is_launched} recording_kb={} recording_ctrl={} recording_settings={} recording_launch={}",
                                self.state.hotkeys.is_recording_kb.load(Ordering::SeqCst),
                                self.state.hotkeys.is_recording_ctrl.load(Ordering::SeqCst),
                                self.state.hotkeys.is_recording_settings.load(Ordering::SeqCst),
                                self.state.hotkeys.is_recording_launch.load(Ordering::SeqCst)
                            ),
                        );
                        self.last_logged_show_settings = Some(show_settings);
                    }

                    // 2. Always-on Teammate Boost HUD
                    // Settings mode uses the Boost tab preview instead of the floating in-game HUD.
                    if config.show_teammate_boost && config.layout_mode {
                        render_teammate_boost_position_preview(ctx, &self.state, true);
                    } else if show_boost_hud {
                        render_teammate_boost(ctx, &self.state);
                    } else if show_boost_position_preview {
                        render_teammate_boost_position_preview(ctx, &self.state, false);
                    }

                    if config.layout_mode {
                        super::layout::render_arrange_hud_banner(ctx);
                    }

                    // Show gear icon ONLY if settings are hidden AND mouse is in top-left
                    if !show_settings {
                        let mouse_pos = ctx.input(|i| {
                            i.pointer
                                .interact_pos()
                                .unwrap_or(egui::Pos2::new(-100.0, -100.0))
                        });
                        let gear_rect =
                            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));

                        if gear_rect.contains(mouse_pos) {
                            egui::Area::new("settings_toggle".into())
                                .anchor(egui::Align2::LEFT_TOP, egui::vec2(10.0, 10.0))
                                .show(ctx, |ui| {
                                    let btn = ui.add(egui::Button::new("⚙ Settings").frame(true));
                                    if btn.clicked() {
                                        crate::input::append_hotkey_debug_log(
                                            self.state.debug_logging_enabled.load(Ordering::SeqCst),
                                            "gear_settings_button_clicked visible=true",
                                        );
                                        self.state.flags.is_settings_visible.store(true, Ordering::SeqCst);
                                    }
                                });
                        }
                    }

                    // Float settings Window over overlay
                    if show_settings {
                        let mut settings_open = true;
                        egui::Window::new("RL Overlay Settings")
                            .collapsible(true)
                            .resizable(true)
                            .movable(true)
                            .default_pos([16.0, 16.0])
                            .default_size([760.0, 720.0])
                            .min_width(640.0)
                            .min_height(520.0)
                            .constrain_to(ctx.viewport_rect().shrink(8.0))
                            .open(&mut settings_open)
                            .show(ctx, |ui| {
                                self.render_settings_content(ui, ctx, is_launched);
                            });
                        if !settings_open {
                            crate::input::append_hotkey_debug_log(
                                self.state.debug_logging_enabled.load(Ordering::SeqCst),
                                "settings_window_close_clicked visible=false",
                            );
                            self.state
                                .flags
                                .is_settings_visible
                                .store(false, Ordering::SeqCst);
                        }
                    }
                });
        } else {
            // Launcher Stopped: Render dashboard or settings directly filled
            // Custom Title Bar
            egui::Panel::top("custom_title_bar")
                .frame(
                    egui::Frame::default()
                        .fill(egui::Color32::from_rgb(20, 20, 25))
                        .inner_margin(8.0),
                )
                .show(root_ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("⚙  RL Platform Overlay")
                                .strong()
                                .color(egui::Color32::from_rgb(220, 220, 230))
                                .size(13.0),
                        );

                        let mut close_clicked = false;
                        let mut min_clicked = false;

                        let button_rects = ui
                            .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let button_style =
                                    |ui: &mut egui::Ui,
                                     text: &str,
                                     hover_color: egui::Color32|
                                     -> egui::Response {
                                        let (rect, response) = ui.allocate_exact_size(
                                            egui::vec2(28.0, 24.0),
                                            egui::Sense::click(),
                                        );

                                        let bg_color = if response.is_pointer_button_down_on() {
                                            hover_color.linear_multiply(0.8)
                                        } else if response.hovered() {
                                            hover_color
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };

                                        ui.painter().rect_filled(rect, 3.0, bg_color);
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            text,
                                            egui::FontId::proportional(11.0),
                                            if response.hovered() {
                                                egui::Color32::WHITE
                                            } else {
                                                egui::Color32::from_rgb(180, 180, 190)
                                            },
                                        );
                                        response
                                    };

                                let close_resp =
                                    button_style(ui, "🗙", egui::Color32::from_rgb(200, 50, 50));
                                let min_resp =
                                    button_style(ui, "🗕", egui::Color32::from_rgb(60, 60, 70));
                                let max_resp =
                                    button_style(ui, "□", egui::Color32::from_rgb(60, 60, 70))
                                        .on_hover_text("Maximize / Restore");

                                (close_resp, min_resp, max_resp)
                            })
                            .inner;

                        if button_rects.0.clicked() {
                            close_clicked = true;
                        }
                        if button_rects.1.clicked() {
                            min_clicked = true;
                        }

                        if close_clicked {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if min_clicked {
                            ui.ctx()
                                .send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        if button_rects.2.clicked() {
                            let maximized =
                                ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        }

                        // Drag region covers everything except the buttons
                        let title_bar_rect = ui.max_rect();
                        let buttons_left_x = button_rects.2.rect.left();
                        let drag_rect = egui::Rect::from_min_max(
                            title_bar_rect.left_top(),
                            egui::pos2(buttons_left_x - 4.0, title_bar_rect.bottom()),
                        );

                        let drag_id = ui.id().with("title_bar_drag");
                        let drag_response =
                            ui.interact(drag_rect, drag_id, egui::Sense::click_and_drag());
                        if drag_response.double_clicked() {
                            let maximized =
                                ctx.input(|input| input.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        } else if drag_response.drag_started() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                    });
                });

            if !ctx.input(|input| input.viewport().maximized.unwrap_or(false)) {
                egui::Area::new(egui::Id::new("settings_resize_grip"))
                    .order(egui::Order::Foreground)
                    .anchor(egui::Align2::RIGHT_BOTTOM, [-2.0, -2.0])
                    .movable(false)
                    .show(ctx, |ui| {
                        let (rect, response) =
                            ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::drag());
                        let response = response.on_hover_cursor(egui::CursorIcon::ResizeNwSe);
                        for offset in [4.0, 9.0, 14.0] {
                            ui.painter().line_segment(
                                [
                                    rect.right_bottom() - egui::vec2(offset, 0.0),
                                    rect.right_bottom() - egui::vec2(0.0, offset),
                                ],
                                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(150)),
                            );
                        }
                        if response.drag_started() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
                                egui::ResizeDirection::SouthEast,
                            ));
                        }
                    });
            }

            if show_settings {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(12.0))
                    .show(root_ui, |ui| {
                        self.render_settings_content(ui, ctx, is_launched);
                    });
            } else {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.inner_margin(20.0))
                    .show(root_ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(100.0);
                            ui.heading("RL Platform Overlay");
                            ui.add_space(20.0);
                            ui.label(if is_launched {
                                "The overlay is running. You can minimize this window."
                            } else {
                                "The overlay is currently stopped."
                            });
                            ui.add_space(20.0);
                            if ui
                                .button(egui::RichText::new("Open Settings").heading())
                                .clicked()
                            {
                                self.state
                                    .flags
                                    .is_settings_visible
                                    .store(true, Ordering::SeqCst);
                            }
                            ui.add_space(10.0);
                            if ui
                                .button(
                                    egui::RichText::new(if is_launched {
                                        "Stop Overlay"
                                    } else {
                                        "Launch Overlay"
                                    })
                                    .heading(),
                                )
                                .clicked()
                            {
                                if is_launched {
                                    self.state.flags.is_launched.store(false, Ordering::SeqCst);
                                } else if crate::input::try_launch_overlay(
                                    &self.state,
                                    "stopped_screen_button",
                                ) {
                                    if config.dashboard_open_with_overlay
                                        && !config.dashboard_enabled
                                    {
                                        self.state.update_config(|config| {
                                            config.dashboard_enabled = true
                                        });
                                    }
                                    self.state
                                        .flags
                                        .is_settings_visible
                                        .store(false, Ordering::SeqCst);
                                } else {
                                    self.settings_tab = SettingsTab::Setup;
                                }
                            }
                            ui.add_space(20.0);
                            if ui.button("Quit").clicked() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        });
                    });
            }
        }

        self.render_confirm_modal(ctx);

        super::settings::replay_viewer::show_window(ctx);
        let replay_feed = super::settings::replay_viewer::dashboard_feed(ctx);
        if show_dashboard || replay_feed.is_some() {
            render_dashboard_viewport(
                ctx,
                self.state.clone(),
                config.clone(),
                &mut self.dashboard_viewport_state,
                replay_feed,
            );
        } else {
            self.dashboard_viewport_state = DashboardViewportState::default();
        }

        schedule_repaint(ctx, &self.state, show_settings, config.layout_mode);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Err(error) = self.state.flush_config() {
            log::error!("Could not flush configuration during shutdown: {error}");
        }
    }
}

fn schedule_repaint(
    ctx: &egui::Context,
    state: &Arc<AppState>,
    show_settings: bool,
    layout_mode: bool,
) {
    let has_drag_input = layout_mode && ctx.input(|input| input.pointer.any_down());
    let has_spinner = show_settings
        && (state.mmr.local_mmr.load().fetching
            || state.diagnostics.debug_capture_status.load().running
            || boost_operation_running(state));
    ctx.request_repaint_after(repaint_delay(show_settings, has_drag_input, has_spinner));
}

fn repaint_delay(show_settings: bool, has_drag_input: bool, has_spinner: bool) -> Duration {
    if has_drag_input || has_spinner {
        Duration::from_millis(16)
    } else if show_settings {
        Duration::from_millis(250)
    } else {
        // Data publishers and global hotkeys wake the UI directly. Keep a slow
        // fallback for health checks, monitor changes, and other background work.
        Duration::from_secs(1)
    }
}

fn boost_operation_running(state: &Arc<AppState>) -> bool {
    let status = state
        .boost
        .boost_swap_status
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let status = status.as_str();
    !status.is_empty()
        && status != "Idle"
        && !status.starts_with("Error")
        && !status.starts_with("Download failed")
        && !status.starts_with("Backup failed")
        && !status.starts_with("Swap failed")
        && !status.starts_with("Restore failed")
        && !status.starts_with("Failed")
        && !status.starts_with("Blocked")
        && !status.starts_with("Success")
}

/// Configures window transparency on Windows using extended styling and Desktop Window Manager (DWM).
///
/// When `transparent` is true, this function turns the window into a layered window
/// (`WS_EX_LAYERED`) and extends the DWM glass frame margin completely into the client area (`-1`).
/// Any clear-color pixels (transparent black: `[0, 0, 0, 0]`) rendered by egui will show as
/// fully transparent, enabling the transparent overlay.
///
/// When `transparent` is false, it removes the layered window style and resets margins to `0`
/// to restore standard solid rendering.
#[cfg(target_os = "windows")]
fn set_window_transparency(hwnd: isize, transparent: bool) {
    use winapi::shared::windef::HWND;
    use winapi::um::dwmapi::DwmExtendFrameIntoClientArea;
    use winapi::um::uxtheme::MARGINS;
    use winapi::um::winuser::{
        GWL_EXSTYLE, GetWindowLongW, LWA_ALPHA, SetLayeredWindowAttributes, SetWindowLongW,
        WS_EX_LAYERED,
    };

    let hwnd = hwnd as HWND;
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        if transparent {
            if (ex_style & WS_EX_LAYERED as i32) == 0 {
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED as i32);
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            }
            let margins = MARGINS {
                cxLeftWidth: -1,
                cxRightWidth: -1,
                cyTopHeight: -1,
                cyBottomHeight: -1,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        } else {
            if (ex_style & WS_EX_LAYERED as i32) != 0 {
                SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style & !(WS_EX_LAYERED as i32));
            }
            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }
}

/// Keeps the custom title bar on Windows, while allowing native resize and
/// maximize behavior when the overlay is stopped. The launched HUD has no frame.
///
/// This is called on every frame update on Windows because window management updates inside `winit`'s
/// event loop (like resizing or repositioning) can asynchronously reset window styles and re-apply
/// native borders or accessibility buttons.
///
/// It checks if any of the target decoration styles (`WS_CAPTION`, `WS_SYSMENU`, `WS_THICKFRAME`,
/// `WS_MINIMIZEBOX`, `WS_MAXIMIZEBOX`) are set, strips them if present via `SetWindowLongW`,
/// and issues `SetWindowPos` with `SWP_FRAMECHANGED` to force Windows to re-evaluate the frame.
#[cfg(target_os = "windows")]
fn enforce_borderless_style(hwnd: isize, resizable: bool) {
    use winapi::shared::windef::HWND;
    use winapi::um::winuser::{
        GWL_STYLE, GetWindowLongW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongW, SetWindowPos, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
        WS_SYSMENU, WS_THICKFRAME,
    };

    let hwnd = hwnd as HWND;
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let mut target_style = style
            & !(WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX) as i32;
        if resizable {
            target_style |= (WS_THICKFRAME | WS_MAXIMIZEBOX | WS_MINIMIZEBOX) as i32;
        }
        if style != target_style {
            SetWindowLongW(hwnd, GWL_STYLE, target_style);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

impl MainApp {
    fn render_settings_content(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        is_launched: bool,
    ) {
        crate::ui::common::settings_style(ui);
        ui.add_space(5.0);

        self.refresh_rocket_league_process_detection();
        let mut config_session = self.state.begin_config_edit();
        let config = config_session.original_snapshot();
        let config_edit = config_session.config_mut();
        let mut changed = false;
        let mut account_selection = None;
        if !self.state.debug_enabled && self.settings_tab == SettingsTab::Debug {
            self.settings_tab = SettingsTab::Setup;
        }

        render_update_notice(ui, &self.state);
        #[cfg(target_os = "linux")]
        if let Some(overlay) = &self.wayland_overlay
            && !overlay.ready()
        {
            ui.small(
                "Wayland layer-shell HUD is starting or unavailable. See app.log for details.",
            );
        }
        render_settings_tabs(ui, &mut self.settings_tab, self.state.debug_enabled);
        if self.settings_tab == SettingsTab::Overlay {
            render_overlay_subtabs(ui, &mut self.overlay_subtab);
        }
        if self.settings_tab == SettingsTab::History && config_edit.history_enabled {
            crate::history::request_all_player_history_refresh(&self.state, false);
        }

        // Lay out the footer from the bottom first, then give the page exactly
        // the space left above it. Estimating the footer height can cause a
        // floating Window to grow every frame when controls wrap or scale.
        let mut footer_bounds = ui.available_rect_before_wrap();
        // Leave a small inset for Window's frame/resize rounding, including
        // fractional display scaling, so rounding cannot accumulate each frame.
        footer_bounds.max.y -= 2.0;
        let mut footer_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("settings_footer")
                .max_rect(footer_bounds)
                .layout(egui::Layout::bottom_up(egui::Align::Min)),
        );
        let arrange_action = render_launch_controls(
            &mut footer_ui,
            ctx,
            &self.state,
            is_launched,
            config_edit,
            &mut changed,
            &mut self.confirm_modal,
        );
        footer_ui.add_space(4.0);
        footer_ui.separator();
        footer_ui.add_space(8.0);
        let footer_rect = footer_ui.min_rect();
        let content_height =
            (footer_rect.top() - ui.cursor().top() - ui.spacing().item_spacing.y).max(0.0);
        let overlay_page_id = if self.settings_tab == SettingsTab::Overlay {
            self.overlay_subtab as u8
        } else {
            0
        };
        let page = egui::ScrollArea::vertical()
            .id_salt(("settings_page", self.settings_tab as u8, overlay_page_id))
            .auto_shrink([false, false])
            .max_height(content_height)
            .show(ui, |ui| match self.settings_tab {
                SettingsTab::Setup => {
                    account_selection = render_setup_settings_tab(
                        ui,
                        ctx,
                        &self.state,
                        config_edit,
                        &mut changed,
                        self.is_rl_running,
                    );
                }
                SettingsTab::Overlay => match self.overlay_subtab {
                    OverlaySubtab::Lobby => render_overlay_settings_tab(
                        ui,
                        ctx,
                        &self.state,
                        &config,
                        config_edit,
                        &mut changed,
                        is_launched,
                    ),
                    OverlaySubtab::Session => {
                        render_session_settings_tab(ui, &self.state, config_edit, &mut changed)
                    }
                    OverlaySubtab::Boost => render_boost_settings_tab(
                        ui,
                        &self.state,
                        config_edit,
                        &mut changed,
                        self.is_rl_running,
                        &mut self.confirm_modal,
                    ),
                },
                SettingsTab::Tournaments => super::tournaments::render(ui, &self.state, config_edit, &mut changed),
                SettingsTab::Session => super::settings::session_insights::render(ui,&self.state),
                SettingsTab::Dashboard => super::settings::render_dashboard_settings_tab(
                    ui,
                    ctx,
                    &self.state,
                    config_edit,
                    &mut changed,
                ),
                #[cfg(not(feature = "microsoft-store"))]
                SettingsTab::ItemSwapper => {
                    if let Some(ItemSwapperAction::Apply { donor, target, sound }) =
                        render_item_swapper_settings_tab(
                            ui,
                            &self.state,
                            &mut self.item_swapper_ui,
                            &config_edit.rocket_league_path,
                            self.is_rl_running,
                        )
                    {
                        self.pending_item_swap = Some((donor, target, sound));
                        if self.item_swap_risk_accepted {
                            if let Some((donor, target, sound)) = self.pending_item_swap.take() {
                                crate::item_swapper::start_apply(
                                    self.state.clone(),
                                    config_edit.rocket_league_path.clone(),
                                    donor,
                                    target,
                                    sound,
                                );
                            }
                        } else {
                            self.confirm_modal = Some(ConfirmAction::ItemSwapApply);
                        }
                    }
                }
                SettingsTab::Replays => render_replays_settings_tab(
                    ui,
                    &self.state,
                    config_edit,
                    &mut changed,
                    &mut self.confirm_modal,
                ),
                SettingsTab::History => render_history_settings_tab(
                    ui,
                    &self.state,
                    config_edit,
                    &mut changed,
                    &mut self.confirm_modal,
                    &mut self.history_search_query,
                ),
                SettingsTab::Support => { render_support_settings_tab(
                    ui,
                    &self.state,
                    config_edit,
                    &mut changed,
                    self.is_rl_running,
                    &self.rl_process_detection_detail,
                );
                    ui.add_space(12.0);
                    ui.collapsing("Maintenance", |ui| {
                        ui.label("Reset all settings, including credentials and HUD positions, to their defaults.");
                        if ui.button("Reset Config…").clicked() {
                            self.confirm_modal = Some(ConfirmAction::ResetConfig);
                        }
                    });
                },
                SettingsTab::Debug => render_debug_settings_tab(
                    ui,
                    &self.state,
                    is_launched,
                    self.is_rl_running,
                    &self.rl_process_detection_detail,
                ),
            });
        self.settings_content_overflow = page.content_size.y > page.inner_rect.height() + 1.0;

        ui.advance_cursor_after_rect(footer_rect);

        match arrange_action {
            Some(ArrangeHudAction::Start) => {
                self.hud_position_snapshot = Some(HudPositionSnapshot::from_config(&config));
            }
            Some(ArrangeHudAction::Done) => {
                self.hud_position_snapshot = None;
            }
            Some(ArrangeHudAction::Cancel) => {
                if let Some(snapshot) = self.hud_position_snapshot.take() {
                    snapshot.restore(config_edit);
                }
            }
            None => {}
        }

        if changed {
            // Auto-enable launch when drag positioning is turned on
            if config_edit.layout_mode && !config.layout_mode {
                if !is_launched {
                    if crate::input::try_launch_overlay_at_path(
                        &self.state,
                        &config_edit.rocket_league_path,
                        "layout_mode",
                    ) {
                        self.launched_by_layout_mode = true;
                    } else {
                        config_edit.layout_mode = false;
                        self.hud_position_snapshot = None;
                        self.settings_tab = SettingsTab::Setup;
                    }
                }
            }
            // Auto-disable launch when drag positioning is turned off, if it was launched by layout mode
            else if !config_edit.layout_mode
                && config.layout_mode
                && is_launched
                && self.launched_by_layout_mode
            {
                self.state.flags.is_launched.store(false, Ordering::SeqCst);
                self.launched_by_layout_mode = false;
            }
            let history_changed = config_edit.history_enabled != config.history_enabled
                || config_edit.encounter_notices_enabled != config.encounter_notices_enabled
                || config_edit.lobby_history_indicators_enabled
                    != config.lobby_history_indicators_enabled;
            let history_enabled = config_edit.history_enabled;
            let history_indicators_enabled = config_edit.lobby_history_indicators_enabled
                || config_edit.encounter_notices_enabled;
            config_session.commit();
            if history_changed && history_enabled {
                crate::history::request_all_player_history_refresh(&self.state, true);
                crate::history::refresh_totals(&self.state);
                if history_indicators_enabled {
                    crate::history::refresh_lobby_history(&self.state);
                }
            } else if history_changed {
                self.state
                    .history
                    .player_summaries
                    .store(Arc::new(Default::default()));
            }
        } else {
            drop(config_session);
        }
        // Account selection updates persistent config; release the edit guard first.
        if let Some(selection) = account_selection {
            selection.apply(&self.state);
        }
    }

    fn render_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm_modal else {
            return;
        };

        let mut open = true;
        let mut close_modal = false;
        let mut proceed = false;

        egui::Window::new("Confirm Action")
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .collapsible(false)
            .resizable(false)
            .movable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                self.render_confirm_modal_body(ui, action);

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let confirm_enabled = match action {
                        #[cfg(not(feature = "microsoft-store"))]
                        ConfirmAction::AlphaBoostApply | ConfirmAction::ItemSwapApply => {
                            self.tos_accepted
                        }
                        _ => true,
                    };

                    if ui
                        .add_enabled(confirm_enabled, egui::Button::new("Yes, Proceed"))
                        .clicked()
                    {
                        proceed = true;
                        close_modal = true;
                    }
                    if ui.button("Cancel").clicked() {
                        close_modal = true;
                    }
                });
            });

        if !open || close_modal {
            self.confirm_modal = None;
            self.tos_accepted = false;
            #[cfg(not(feature = "microsoft-store"))]
            if !proceed && action == ConfirmAction::ItemSwapApply {
                self.pending_item_swap = None;
            }
        }

        if proceed {
            self.perform_confirm_action(action);
        }
    }

    fn render_confirm_modal_body(&mut self, ui: &mut egui::Ui, action: ConfirmAction) {
        match action {
            ConfirmAction::ResetConfig => {
                ui.label("Are you sure you want to reset all settings to default?");
                ui.label(
                    "This will revert your customized hotkeys, HUD scales, opacity, and other settings.",
                );
            }
            ConfirmAction::ClearUploadCache => {
                ui.label("Are you sure you want to clear your uploaded replays cache?");
                ui.label(
                    "This will cause the auto-uploader to re-check and potentially re-upload local replays.",
                );
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::AlphaBoostApply => {
                ui.heading("⚠️ Terms of Service Acknowledgment");
                ui.label("Applying Alpha Boost modifications edits local game files.");
                ui.label("Under Psyonix / Rocket League Terms of Service (ToS), modifying game files or cosmetics can technically be considered a violation and carries a risk of account suspension.");
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.tos_accepted,
                    "I read, understand, and accept the risks associated with this action.",
                );
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::AlphaBoostRestore => {
                ui.label("Are you sure you want to restore original Rocket League boost files?");
                ui.label("This will revert any local file modifications made by Alpha Boost.");
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::ItemSwapApply => {
                ui.heading("⚠️ Terms of Service Acknowledgment");
                ui.label("Applying an item swap edits local Rocket League game files and can carry a risk of account suspension.");
                ui.checkbox(
                    &mut self.tos_accepted,
                    "I read, understand, and accept the risks for this app session.",
                );
            }
            ConfirmAction::DeleteBackups => {
                ui.label(
                    "Are you sure you want to permanently delete all hoops replay backup (.replay.bak) files?",
                );
                ui.colored_label(
                    egui::Color32::from_rgb(230, 80, 80),
                    "⚠️ This action is irreversible!",
                );
            }
            ConfirmAction::ClearHistory => {
                ui.label("Are you sure you want to clear local player history?");
                ui.label("This permanently deletes stored matches, player records, and all player notes from this device.");
            }
        }
    }

    fn perform_confirm_action(&mut self, action: ConfirmAction) {
        match action {
            ConfirmAction::ResetConfig => {
                let default_config = crate::state::Config::default();
                self.state.replace_config(default_config);
            }
            ConfirmAction::ClearUploadCache => {
                crate::replays::start_clear_upload_ledger(self.state.clone());
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::AlphaBoostApply => {
                let rl_path = self.state.system.config.load().rocket_league_path.clone();
                crate::assets::start_apply_alpha_boost(self.state.clone(), rl_path);
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::AlphaBoostRestore => {
                let rl_path = self.state.system.config.load().rocket_league_path.clone();
                crate::assets::start_restore_standard_boost(self.state.clone(), rl_path);
            }
            #[cfg(not(feature = "microsoft-store"))]
            ConfirmAction::ItemSwapApply => {
                self.item_swap_risk_accepted = true;
                self.perform_pending_item_swap();
            }
            ConfirmAction::DeleteBackups => {
                crate::hoops_fixer::start_delete_backups_task(self.state.clone());
            }
            ConfirmAction::ClearHistory => crate::history::start_clear_history(self.state.clone()),
        }
    }

    #[cfg(not(feature = "microsoft-store"))]
    fn perform_pending_item_swap(&mut self) {
        if let Some((donor, target, sound)) = self.pending_item_swap.take() {
            let install = self.state.system.config.load().rocket_league_path.clone();
            crate::item_swapper::start_apply(self.state.clone(), install, donor, target, sound);
        }
    }
}
