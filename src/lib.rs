pub mod automation;
pub mod game_paths;
pub mod history;
pub mod hoops_fixer;
pub mod hud_profiles;
pub mod json_utils;
pub mod launch_log;
pub mod replay_ledger;
pub mod replay_metadata;
pub mod replays;
pub mod stats_api;
pub mod stats_api_parser;

mod assets;
#[cfg(not(feature = "microsoft-store"))]
mod boost_audio;
pub mod crash_logging;
mod diagnostics;
mod input;
#[cfg(not(feature = "microsoft-store"))]
mod item_swapper;
#[cfg(not(feature = "microsoft-store"))]
mod item_thumbnails;
pub mod match_events;
mod mmr;
mod mmr_service;
pub mod network;
mod rank_playlists;
pub mod session;
mod setup;
pub mod state;
mod tournaments;
mod ui;
mod ui_repaint;
#[cfg(not(feature = "microsoft-store"))]
pub mod update;
mod upk_swap;

use eframe::egui;
use state::AppState;

pub fn app_version() -> String {
    env!("CARGO_PKG_VERSION").replacen('+', ".", 1)
}

pub async fn run(debug_enabled: bool) -> eframe::Result<()> {
    crash_logging::init(debug_enabled);

    let state = AppState::new_with_debug(debug_enabled);
    log::info!("Application state initialized.");

    refresh_stats_api_setup_on_startup(&state);

    history::refresh_totals(&state);

    if state.game.local_player_identity.load().is_known() {
        mmr::start_local_mmr_refresh(state.clone());
    }

    let net_state = state.clone();
    tokio::spawn(async move {
        network::start_network_task(net_state).await;
        log::error!("Network task exited unexpectedly.");
    });

    mmr::start_mmr_fetch_task(state.clone());
    tournaments::start(state.clone());
    launch_log::start(&state);
    input::start_input_tasks(state.clone());
    #[cfg(not(feature = "microsoft-store"))]
    update::start_version_check(state.clone());
    replays::trigger_replay_upload(state.clone(), true);

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([760.0, 820.0])
            .with_min_inner_size([640.0, 600.0])
            .with_resizable(true)
            .with_transparent(true)
            .with_decorations(false)
            .with_title("RL Overlay Settings"),
        depth_buffer: 0,
        stencil_buffer: 0,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    log::info!("Starting native window and Glow renderer.");
    let result = eframe::run_native(
        "RL Overlay Settings",
        options,
        Box::new(|cc| {
            #[allow(unused_mut)]
            let mut hwnd = None;
            #[cfg(target_os = "windows")]
            {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                use winit::platform::windows::WindowExtWindows;

                // egui-winit 0.36 enables a drop shadow on undecorated Windows
                // windows. It also draws a 1px top border, visible over the game.
                // Disable it through winit so later window updates retain this
                // setting. ViewportBuilder::with_has_shadow only affects macOS.
                if let Some(window) = cc.winit_window() {
                    window.set_undecorated_shadow(false);
                }

                if let Ok(handle) = cc.window_handle()
                    && let RawWindowHandle::Win32(win32_handle) = handle.as_raw()
                {
                    hwnd = Some(win32_handle.hwnd.get());
                }
            }

            egui_extras::install_image_loaders(&cc.egui_ctx);
            ui::fonts::install_fallbacks(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            #[allow(unused_mut)]
            let mut app = ui::MainApp::new(state, hwnd);
            #[cfg(target_os = "linux")]
            app.start_wayland_overlay();
            Ok(Box::new(app))
        }),
    );
    match &result {
        Ok(()) => log::info!("Native UI closed normally."),
        Err(error) => log::error!("Native UI failed: {error}"),
    }
    result
}

fn refresh_stats_api_setup_on_startup(state: &std::sync::Arc<AppState>) {
    let config = state.system.config.load();
    let rocket_league_path = config.rocket_league_path.clone();
    let packet_send_rate = config.stats_api_packet_send_rate;
    drop(config);

    match setup::ensure_stats_api_enabled_on_startup(&rocket_league_path, packet_send_rate) {
        Ok(result) => {
            if result.changed {
                log::info!("{}", result.message);
            }
            state
                .system
                .stats_api_setup_result
                .store(std::sync::Arc::new(result));
        }
        Err(error) => {
            log::warn!("Could not verify Stats API config at startup: {error}");
            state
                .system
                .stats_api_setup_result
                .store(std::sync::Arc::new(setup::StatsApiSetupResult {
                    message: error,
                    ..Default::default()
                }));
        }
    }

    state
        .system
        .stats_api_setup_status
        .store(std::sync::Arc::new(setup::inspect_stats_api_setup(
            &rocket_league_path,
        )));
}
