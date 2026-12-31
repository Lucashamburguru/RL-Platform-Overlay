use crate::state::{AppState, config_dir};
use gilrs::{Event, Gilrs};
use rdev::{EventType, listen};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const SETTINGS_TOGGLE_DEBOUNCE_MS: u128 = 200;
const LAUNCH_TOGGLE_DEBOUNCE_MS: u128 = 200;

pub fn hotkey_debug_log_path() -> PathBuf {
    config_dir()
        .map(|dir| dir.join("hotkey_debug.log"))
        .unwrap_or_else(|| PathBuf::from("hotkey_debug.log"))
}

pub fn append_hotkey_debug_log(debug_enabled: bool, message: impl AsRef<str>) {
    if !debug_enabled {
        return;
    }
    let path = hotkey_debug_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    let now_ms = crate::stats_api::now_ms();
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{now_ms} {}", message.as_ref());
    }
}

fn hotkey_debug_logging_enabled(state: &AppState) -> bool {
    state.debug_logging_enabled.load(Ordering::SeqCst)
}

pub fn toggle_settings_hotkey(state: &Arc<AppState>, source: &str) {
    let event_ms = crate::stats_api::now_ms();
    let last = state
        .hotkeys
        .last_settings_hotkey_unix_ms
        .load(Ordering::SeqCst) as u128;
    let elapsed = event_ms.saturating_sub(last);
    if elapsed < SETTINGS_TOGGLE_DEBOUNCE_MS {
        append_hotkey_debug_log(
            state.debug_logging_enabled.load(Ordering::SeqCst),
            format!("settings_toggle_ignored_duplicate source={source} elapsed_ms={elapsed}"),
        );
        return;
    }

    state
        .hotkeys
        .last_settings_hotkey_unix_ms
        .store(event_ms as u64, Ordering::SeqCst);
    let current = state.flags.is_settings_visible.load(Ordering::SeqCst);
    state
        .flags
        .is_settings_visible
        .store(!current, Ordering::SeqCst);
    append_hotkey_debug_log(
        state.debug_logging_enabled.load(Ordering::SeqCst),
        format!(
            "settings_toggle source={source} current={current} new={}",
            !current
        ),
    );
    log::info!("Settings menu visibility toggled to: {}", !current);
    state.request_ui_repaint();
}

pub fn try_launch_overlay_at_path(
    state: &Arc<AppState>,
    rocket_league_path: &str,
    source: &str,
) -> bool {
    let status = crate::setup::inspect_stats_api_setup(rocket_league_path);
    let configured = status.configured;
    let detail = status.message.clone();
    state.system.stats_api_setup_status.store(Arc::new(status));

    if !configured {
        state.flags.is_launched.store(false, Ordering::SeqCst);
        state
            .flags
            .is_settings_visible
            .store(true, Ordering::SeqCst);
        state
            .system
            .stats_api_setup_attention_requested
            .store(true, Ordering::SeqCst);
        state
            .system
            .stats_api_setup_result
            .store(Arc::new(crate::setup::StatsApiSetupResult {
                message: format!(
                    "Overlay was not launched. Enable the Stats API below, then try again. {detail}"
                ),
                ..Default::default()
            }));
        append_hotkey_debug_log(
            hotkey_debug_logging_enabled(state),
            format!("overlay_launch_blocked source={source} reason={detail}"),
        );
        log::warn!("Overlay launch blocked ({source}): {detail}");
        state.request_ui_repaint();
        return false;
    }

    state.flags.is_launched.store(true, Ordering::SeqCst);
    state.request_ui_repaint();
    true
}

pub fn try_launch_overlay(state: &Arc<AppState>, source: &str) -> bool {
    let rocket_league_path = state.system.config.load().rocket_league_path.clone();
    try_launch_overlay_at_path(state, &rocket_league_path, source)
}

pub fn toggle_launch_hotkey(state: &Arc<AppState>, source: &str) {
    let event_ms = crate::stats_api::now_ms();
    let last = state
        .hotkeys
        .last_launch_hotkey_unix_ms
        .load(Ordering::SeqCst) as u128;
    let elapsed = event_ms.saturating_sub(last);
    if elapsed < LAUNCH_TOGGLE_DEBOUNCE_MS {
        append_hotkey_debug_log(
            state.debug_logging_enabled.load(Ordering::SeqCst),
            format!("launch_toggle_ignored_duplicate source={source} elapsed_ms={elapsed}"),
        );
        return;
    }

    state
        .hotkeys
        .last_launch_hotkey_unix_ms
        .store(event_ms as u64, Ordering::SeqCst);
    let current = state.flags.is_launched.load(Ordering::SeqCst);
    let new = !current;
    if new {
        if !try_launch_overlay(state, source) {
            return;
        }
        let config = state.system.config.load();
        if config.dashboard_open_with_overlay && !config.dashboard_enabled {
            drop(config);
            state.update_config(|config| config.dashboard_enabled = true);
        }
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);
    } else {
        state.flags.is_launched.store(false, Ordering::SeqCst);
    }
    append_hotkey_debug_log(
        state.debug_logging_enabled.load(Ordering::SeqCst),
        format!("launch_toggle source={source} current={current} new={new}"),
    );
    log::info!("Overlay launched toggled to: {new}");
    state.request_ui_repaint();
}

pub fn handle_hud_hotkey_event(state: &Arc<AppState>, pressed: bool, source: &str) {
    if pressed {
        if state
            .hotkeys
            .hud_keyboard_down
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            append_hotkey_debug_log(
                hotkey_debug_logging_enabled(state),
                format!("hud_keypress_ignored_duplicate source={source}"),
            );
            return;
        }

        if state.system.config.load().hotkey_toggle {
            let previous = state.flags.is_visible.fetch_xor(true, Ordering::SeqCst);
            append_hotkey_debug_log(
                hotkey_debug_logging_enabled(state),
                format!(
                    "hud_toggle source={source} current={previous} new={}",
                    !previous
                ),
            );
        } else {
            state.flags.is_visible.store(true, Ordering::SeqCst);
            append_hotkey_debug_log(
                hotkey_debug_logging_enabled(state),
                format!("hud_hold_visible source={source} visible=true"),
            );
        }
    } else {
        if state
            .hotkeys
            .hud_keyboard_down
            .compare_exchange(true, false, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        if !state.system.config.load().hotkey_toggle {
            state.flags.is_visible.store(false, Ordering::SeqCst);
            append_hotkey_debug_log(
                hotkey_debug_logging_enabled(state),
                format!("hud_hold_visible source={source} visible=false"),
            );
        }
    }
    #[cfg(target_os = "linux")]
    state.ui_repaint.wake_wayland_hud();
    state.request_ui_repaint();
}

pub fn start_input_tasks(state: Arc<AppState>) {
    start_controller_listener(state.clone());
    start_keyboard_listener(state);
}

fn start_controller_listener(state_ctrl: Arc<AppState>) {
    std::thread::spawn(move || match Gilrs::new() {
        Ok(mut gilrs) => {
            log::info!("Gamepad listener started.");
            let mut pressed_controller_hotkeys = HashSet::new();

            while !state_ctrl.flags.should_exit.load(Ordering::SeqCst) {
                // XInput polls on its own backend thread. Wait on its event
                // channel (epoll on Linux) instead of waking every 5 ms here.
                // The timeout only lets us notice shutdown; arriving input wakes
                // this wait immediately, including connect/disconnect events.
                if let Some(Event { id, event, .. }) =
                    gilrs.next_event_blocking(Some(std::time::Duration::from_secs(1)))
                {
                    match event {
                        gilrs::EventType::Connected => {
                            let pad = gilrs.gamepad(id);
                            log::info!("Controller Connected: {} (ID: {:?})", pad.name(), id);
                        }
                        gilrs::EventType::Disconnected => {
                            log::info!("Controller Disconnected (ID: {:?})", id);
                        }
                        gilrs::EventType::ButtonPressed(button, _) => {
                            let button_str = format!("{:?}", button);

                            if state_ctrl.hotkeys.is_recording_ctrl.load(Ordering::SeqCst) {
                                record_controller_hotkey(&state_ctrl, id, &button_str);
                            } else {
                                handle_controller_hotkey(
                                    &state_ctrl,
                                    &mut pressed_controller_hotkeys,
                                    id,
                                    button_str,
                                    true,
                                );
                            }
                        }
                        gilrs::EventType::ButtonReleased(button, _) => {
                            handle_controller_hotkey(
                                &state_ctrl,
                                &mut pressed_controller_hotkeys,
                                id,
                                format!("{:?}", button),
                                false,
                            );
                        }
                        gilrs::EventType::ButtonChanged(button, value, _) => {
                            let button_str = format!("{:?}", button);

                            if state_ctrl.hotkeys.is_recording_ctrl.load(Ordering::SeqCst)
                                && value >= 0.5
                            {
                                record_controller_hotkey(&state_ctrl, id, &button_str);
                            } else {
                                handle_controller_hotkey(
                                    &state_ctrl,
                                    &mut pressed_controller_hotkeys,
                                    id,
                                    button_str,
                                    value >= 0.5,
                                );
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Err(error) => {
            log::error!("Failed to initialize Gamepad listener: {error}");
        }
    });
}

fn start_keyboard_listener(state_kb: Arc<AppState>) {
    std::thread::spawn(move || {
        log::info!("Keyboard listener thread started.");
        append_hotkey_debug_log(
            hotkey_debug_logging_enabled(&state_kb),
            "keyboard_listener_started",
        );
        let mut pressed_keyboard_hotkeys = HashSet::new();
        let callback = move |event: rdev::Event| match event.event_type {
            EventType::KeyPress(key) => {
                let key_debug = format!("{:?}", key);
                if state_kb.hotkeys.is_recording_kb.load(Ordering::SeqCst) {
                    state_kb.update_config(|config| config.hotkey_kb = key_debug.clone());
                    state_kb
                        .hotkeys
                        .is_recording_kb
                        .store(false, Ordering::SeqCst);
                    log::info!("Keyboard hotkey updated to: {:?}", key);
                    state_kb.request_ui_repaint();
                    append_hotkey_debug_log(
                        hotkey_debug_logging_enabled(&state_kb),
                        format!("record_keyboard_hotkey key={key_debug}"),
                    );
                } else if state_kb
                    .hotkeys
                    .is_recording_settings
                    .load(Ordering::SeqCst)
                {
                    state_kb.update_config(|config| config.hotkey_settings = key_debug.clone());
                    state_kb
                        .hotkeys
                        .is_recording_settings
                        .store(false, Ordering::SeqCst);
                    log::info!("Settings hotkey updated to: {:?}", key);
                    state_kb.request_ui_repaint();
                    append_hotkey_debug_log(
                        hotkey_debug_logging_enabled(&state_kb),
                        format!("record_settings_hotkey key={key_debug}"),
                    );
                } else if state_kb.hotkeys.is_recording_launch.load(Ordering::SeqCst) {
                    state_kb.update_config(|config| config.hotkey_launch = key_debug.clone());
                    state_kb
                        .hotkeys
                        .is_recording_launch
                        .store(false, Ordering::SeqCst);
                    log::info!("Launch hotkey updated to: {:?}", key);
                    state_kb.request_ui_repaint();
                    append_hotkey_debug_log(
                        hotkey_debug_logging_enabled(&state_kb),
                        format!("record_launch_hotkey key={key_debug}"),
                    );
                } else {
                    let config = state_kb.system.config.load();
                    let key_str = key_debug;
                    let first_press = pressed_keyboard_hotkeys.insert(key_str.clone());
                    let is_match = keyboard_hotkey_matches(&key_str, &config.hotkey_kb);
                    let settings_before = state_kb.flags.is_settings_visible.load(Ordering::SeqCst);
                    let hud_before = state_kb.flags.is_visible.load(Ordering::SeqCst);
                    append_hotkey_debug_log(
                        hotkey_debug_logging_enabled(&state_kb),
                        format!(
                            "keypress key={key_str} first_press={first_press} hud_match={is_match} settings_match={} settings_before={settings_before} hud_before={hud_before}",
                            key_str == config.hotkey_settings
                        ),
                    );

                    if first_press && is_match {
                        handle_hud_hotkey_event(&state_kb, true, "rdev");
                    }

                    // Handle Settings Toggle Hotkey
                    if first_press && key_str == config.hotkey_settings {
                        toggle_settings_hotkey(&state_kb, "rdev");
                    }

                    if first_press && key_str == config.hotkey_launch {
                        toggle_launch_hotkey(&state_kb, "rdev");
                    }
                }
            }
            EventType::KeyRelease(key) => {
                let config = state_kb.system.config.load();
                let key_str = format!("{:?}", key);
                let was_pressed = pressed_keyboard_hotkeys.remove(&key_str);
                let is_match = keyboard_hotkey_matches(&key_str, &config.hotkey_kb);
                append_hotkey_debug_log(
                    hotkey_debug_logging_enabled(&state_kb),
                    format!(
                        "keyrelease key={key_str} was_pressed={was_pressed} hud_match={is_match} settings_match={}",
                        key_str == config.hotkey_settings
                    ),
                );

                if was_pressed && is_match {
                    handle_hud_hotkey_event(&state_kb, false, "rdev");
                }
            }
            _ => {}
        };

        if let Err(e) = listen(callback) {
            log::error!("Failed to initialize Keyboard listener: {:?}", e);
        }
    });
}

fn record_controller_hotkey(state: &Arc<AppState>, id: gilrs::GamepadId, button_str: &str) {
    log::info!(
        "Hotkey Record detected: {} on Controller {:?}",
        button_str,
        id
    );
    state.update_config(|config| config.hotkey_ctrl = button_str.to_string());
    state
        .hotkeys
        .is_recording_ctrl
        .store(false, Ordering::SeqCst);
    log::info!("Controller hotkey updated: {}", button_str);
    state.request_ui_repaint();
}

pub(crate) fn keyboard_hotkey_matches(key_str: &str, configured_hotkey: &str) -> bool {
    if key_str == configured_hotkey {
        true
    } else if key_str.starts_with("Kp") && configured_hotkey.starts_with("Num") {
        key_str.len() == 3 && configured_hotkey.len() == 4 && key_str[2..] == configured_hotkey[3..]
    } else {
        false
    }
}

fn handle_controller_hotkey(
    state: &Arc<AppState>,
    pressed_controller_hotkeys: &mut HashSet<(gilrs::GamepadId, String)>,
    id: gilrs::GamepadId,
    button_str: String,
    pressed: bool,
) {
    let config = state.system.config.load();
    if button_str != config.hotkey_ctrl {
        return;
    }

    let key = (id, button_str);
    if pressed {
        if !pressed_controller_hotkeys.insert(key) {
            return;
        }

        if config.hotkey_toggle {
            let current = state.flags.is_visible.load(Ordering::SeqCst);
            state.flags.is_visible.store(!current, Ordering::SeqCst);
        } else {
            state.flags.is_visible.store(true, Ordering::SeqCst);
        }
    } else if pressed_controller_hotkeys.remove(&key) && !config.hotkey_toggle {
        state.flags.is_visible.store(false, Ordering::SeqCst);
    }
    #[cfg(target_os = "linux")]
    state.ui_repaint.wake_wayland_hud();
    state.request_ui_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_hotkeys_wake_a_sleeping_root_on_press_and_release() {
        let state = AppState::new();
        state.update_config(|config| config.hotkey_toggle = false);
        let context = eframe::egui::Context::default();
        let _handle = state.ui_repaint.bind(&context);
        for pressed in [true, false] {
            let requests = crate::ui_repaint::observe_repaints(&context);
            handle_hud_hotkey_event(&state, pressed, "test");
            assert_eq!(state.flags.is_visible.load(Ordering::SeqCst), pressed);
            assert!(
                requests
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|info| info.viewport_id == eframe::egui::ViewportId::ROOT
                        && info.delay == std::time::Duration::ZERO)
            );
        }
        let requests = crate::ui_repaint::observe_repaints(&context);
        toggle_settings_hotkey(&state, "test");
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .any(|info| info.viewport_id == eframe::egui::ViewportId::ROOT
                    && info.delay == std::time::Duration::ZERO)
        );
    }

    #[test]
    fn overlay_launch_is_blocked_when_stats_api_file_is_not_enabled() {
        let state = AppState::new();
        state
            .flags
            .is_settings_visible
            .store(false, Ordering::SeqCst);

        assert!(!try_launch_overlay_at_path(&state, "", "test"));
        assert!(!state.flags.is_launched.load(Ordering::SeqCst));
        assert!(state.flags.is_settings_visible.load(Ordering::SeqCst));
        assert!(
            state
                .system
                .stats_api_setup_attention_requested
                .load(Ordering::SeqCst)
        );
        assert!(
            state
                .system
                .stats_api_setup_result
                .load()
                .message
                .contains("Overlay was not launched")
        );
    }

    #[test]
    fn overlay_launch_succeeds_when_stats_api_file_is_enabled() {
        let state = AppState::new();
        let root = std::env::temp_dir().join(format!(
            "rl_overlay_launch_ready_{}",
            crate::stats_api::now_ms()
        ));
        let config_dir = root.join("TAGame").join("Config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("DefaultStatsAPI.ini"),
            "[TAGame.MatchStatsExporter_TA]\nPacketSendRate=30\nPort=49123\n",
        )
        .unwrap();

        assert!(try_launch_overlay_at_path(
            &state,
            &root.to_string_lossy(),
            "test"
        ));
        assert!(state.flags.is_launched.load(Ordering::SeqCst));
        assert!(state.system.stats_api_setup_status.load().configured);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn duplicate_keyboard_sources_toggle_hud_once() {
        let state = AppState::new();
        let mut config = (**state.system.config.load()).clone();
        config.hotkey_toggle = true;
        state.system.config.store(Arc::new(config));

        handle_hud_hotkey_event(&state, true, "rdev");
        handle_hud_hotkey_event(&state, true, "egui");
        assert!(state.flags.is_visible.load(Ordering::SeqCst));

        handle_hud_hotkey_event(&state, false, "rdev");
        handle_hud_hotkey_event(&state, false, "egui");
        handle_hud_hotkey_event(&state, true, "egui");
        assert!(!state.flags.is_visible.load(Ordering::SeqCst));
    }

    #[test]
    fn hold_mode_stays_visible_until_first_release() {
        let state = AppState::new();
        let mut config = (**state.system.config.load()).clone();
        config.hotkey_toggle = false;
        state.system.config.store(Arc::new(config));

        handle_hud_hotkey_event(&state, true, "rdev");
        handle_hud_hotkey_event(&state, true, "egui");
        assert!(state.flags.is_visible.load(Ordering::SeqCst));

        handle_hud_hotkey_event(&state, false, "egui");
        handle_hud_hotkey_event(&state, false, "rdev");
        assert!(!state.flags.is_visible.load(Ordering::SeqCst));
    }
}
