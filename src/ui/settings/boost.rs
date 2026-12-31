use crate::state::{AppState, Config, TeammateBoostDisplay};
use crate::ui::boost_hud::{
    draw_teammate_boost_panel, preview_teammates, teammate_boost_display_label,
};
#[cfg(not(feature = "microsoft-store"))]
use crate::ui::common::{StatusTone, debug_status_row, status_text};
use crate::ui::common::{helper_text, setting_row, settings_section};
use eframe::egui;
use std::sync::Arc;

pub(crate) fn render_boost_settings_tab(
    ui: &mut egui::Ui,
    state: &Arc<AppState>,
    config_edit: &mut Config,
    changed: &mut bool,
    is_rl_running: bool,
    confirm_modal: &mut Option<crate::ui::app::ConfirmAction>,
) {
    #[cfg(feature = "microsoft-store")]
    let _ = (is_rl_running, confirm_modal);

    settings_section(ui, "Teammate Boost HUD", |ui| {
        if ui
            .checkbox(
                &mut config_edit.show_teammate_boost,
                "Always-on Teammate Boost HUD",
            )
            .changed()
        {
            *changed = true;
        }

        ui.add_space(8.0);
        setting_row(ui, "Display", |ui| {
            egui::ComboBox::new("teammate_boost_display", "")
                .selected_text(teammate_boost_display_label(
                    config_edit.teammate_boost_display,
                ))
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut config_edit.teammate_boost_display,
                        TeammateBoostDisplay::Bars,
                        "Bars",
                    );
                    ui.selectable_value(
                        &mut config_edit.teammate_boost_display,
                        TeammateBoostDisplay::Circles,
                        "Circles",
                    );
                    ui.selectable_value(
                        &mut config_edit.teammate_boost_display,
                        TeammateBoostDisplay::Compact,
                        "Compact",
                    );
                    ui.selectable_value(
                        &mut config_edit.teammate_boost_display,
                        TeammateBoostDisplay::Numbers,
                        "Numbers",
                    );
                });
            if config_edit.teammate_boost_display
                != state.system.config.load().teammate_boost_display
            {
                *changed = true;
            }
        });

        ui.add_space(8.0);
        setting_row(ui, "HUD Scale", |ui| {
            if crate::ui::common::scale_slider(ui, &mut config_edit.teammate_hud_scale, 0.5, 2.5)
                .on_hover_text("Adjust the sizing scale of the teammate boost HUD (0.5x to 2.5x)")
                .changed()
            {
                *changed = true;
            }
        });

        if config_edit.teammate_boost_manual_position.is_some() {
            ui.add_space(8.0);
            if ui.button("Reset Boost HUD Position").clicked() {
                config_edit.teammate_boost_manual_position = None;
                *changed = true;
            }
        }
    });

    ui.add_space(10.0);
    settings_section(ui, "Preview", |ui| {
        ui.label(helper_text(
            "Sample layout with available teammate data • reduced to fit.",
        ));
        let preview = preview_teammates(state);
        draw_teammate_boost_panel(
            ui,
            &preview,
            0,
            config_edit.teammate_hud_scale.min(1.4),
            config_edit.teammate_boost_display,
        );
        ui.add_space(6.0);
        ui.label(helper_text(
            "Placement preview is only accurate while the overlay is launched.",
        ));
    });

    #[cfg(not(feature = "microsoft-store"))]
    ui.add_space(12.0);
    #[cfg(not(feature = "microsoft-store"))]
    ui.collapsing("Advanced — Alpha Boost (Gold Rush) game files", |ui| {
        // 1. Rocket League Folder Path (Read-only)
        setting_row(ui, "Rocket League Folder", |ui| {
            ui.label(
                egui::RichText::new(&config_edit.rocket_league_path)
                    .monospace()
                    .color(egui::Color32::from_gray(140)),
            );
        });
        ui.add_space(2.0);
        ui.label(helper_text(
            "This folder path is configured in the Setup tab.",
        ));

        // Path validation feedback
        let path_valid = if config_edit.rocket_league_path.trim().is_empty() {
            None
        } else {
            let path = std::path::Path::new(&config_edit.rocket_league_path);
            super::path_check::directory(ui.ctx(), "boost", path.join("TAGame").join("CookedPCConsole"))
        };

        match path_valid {
            Some(true) => {
                status_text(
                    ui,
                    StatusTone::Success,
                    "✔ Valid Rocket League installation found.",
                );
            }
            Some(false) => {
                status_text(
                    ui,
                    StatusTone::Error,
                    "❌ Invalid folder (TAGame/CookedPCConsole not found).",
                );
            }
            None if !config_edit.rocket_league_path.trim().is_empty() => {
                ui.label("Checking Rocket League folder…");
            }
            None => {
                status_text(
                    ui,
                    StatusTone::Warning,
                    "⚠ Path unconfigured. Paste path or click Auto-detect.",
                );
            }
        }

        ui.add_space(8.0);

        crate::assets::request_boost_swap_inspection(
            state,
            config_edit.rocket_league_path.clone(),
            false,
        );
        let inspection_snapshot = state.boost.boost_swap_inspection.load();
        let inspection = &inspection_snapshot.inspection;
        debug_status_row(
            ui,
            "Backup Metadata",
            if inspection.metadata_exists {
                "yes"
            } else {
                "no"
            },
        );
        debug_status_row(
            ui,
            "Installed Audio",
            if inspection.cache_verified {
                "ready"
            } else {
                "not verified"
            },
        );
        debug_status_row(ui, "Game Files", inspection.game_file_state.label());
        if inspection_snapshot.refreshing {
            ui.label(helper_text("Inspecting Alpha Boost files..."));
        }
        ui.label(helper_text(&inspection.message));
        ui.add_space(8.0);

        // Warning message required by user
        status_text(
            ui,
            StatusTone::Warning,
            "⚠ Warning: Editing game files can technically be bannable (violates ToS). Use at your own risk.",
        );

        ui.add_space(8.0);

        let mut enabled = inspection.game_file_state == crate::assets::BoostGameFileState::Alpha;
        let can_toggle = matches!(
            inspection.game_file_state,
            crate::assets::BoostGameFileState::Original
                | crate::assets::BoostGameFileState::Alpha
                | crate::assets::BoostGameFileState::Custom
                | crate::assets::BoostGameFileState::Unbacked
                | crate::assets::BoostGameFileState::Unknown
        );
        let checkbox_resp = ui.add_enabled(
            can_toggle,
            egui::Checkbox::new(
                &mut enabled,
                "Replace Standard Boost with Alpha Boost (Gold Rush)",
            ),
        );
        if checkbox_resp.changed() {
            if config_edit.rocket_league_path.trim().is_empty() {
                let mut status = state
                    .boost
                    .boost_swap_status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *status = "Error: Configure your Rocket League path first in Setup.".to_string();
            } else if path_valid != Some(true) {
                let mut status = state
                    .boost
                    .boost_swap_status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *status = "Error: Invalid Rocket League directory. Check the path in Setup and try again."
                    .to_string();
            } else {
                if enabled {
                    *confirm_modal = Some(crate::ui::app::ConfirmAction::AlphaBoostApply);
                } else {
                    *confirm_modal = Some(crate::ui::app::ConfirmAction::AlphaBoostRestore);
                }
            }
        }

        if inspection.game_file_state == crate::assets::BoostGameFileState::Unbacked {
            status_text(
                ui,
                StatusTone::Warning,
                "No backup metadata yet. First apply will back up the current game files as originals.",
            );
        } else if inspection.game_file_state == crate::assets::BoostGameFileState::Unknown {
            status_text(
                ui,
                StatusTone::Warning,
                "Installed boost files differ from the saved metadata. Apply will validate the current UPKs and refresh the pristine backup before changing game files.",
            );
        } else if !can_toggle && path_valid == Some(true) {
            status_text(
                ui,
                StatusTone::Warning,
                "Current boost files are not a clean original/Alpha pair. Restore originals before applying.",
            );
        }

        if inspection.metadata_exists && ui.button("Restore Original Boost").clicked() {
            if config_edit.rocket_league_path.trim().is_empty() {
                let mut status = state
                    .boost
                    .boost_swap_status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *status = "Error: Configure your Rocket League path first in Setup.".to_string();
            } else if path_valid != Some(true) {
                let mut status = state
                    .boost
                    .boost_swap_status
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *status = "Error: Invalid Rocket League directory. Check the path in Setup and try again."
                    .to_string();
            } else {
                *confirm_modal = Some(crate::ui::app::ConfirmAction::AlphaBoostRestore);
            }
        }

        // Render swap operation feedback
        let status = state
            .boost
            .boost_swap_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if status != "Idle" {
            ui.add_space(6.0);
            let swap_running = state.item_swapper.snapshot.load().running;
            if status.starts_with("Error")
                || status.starts_with("Download failed")
                || status.starts_with("Backup failed")
                || status.starts_with("Swap failed")
                || status.starts_with("Restore failed")
                || status.starts_with("Failed")
                || status.starts_with("Blocked")
            {
                status_text(ui, StatusTone::Error, format!("❌ {status}"));
            } else if status.starts_with("Success")
                || status.starts_with("Applied:")
                || status.starts_with("Restored ")
            {
                status_text(ui, StatusTone::Success, format!("✔ {status}"));
            } else if swap_running {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(&status);
                });
            } else {
                ui.label(&status);
            }
        }

        // Game running warning
        if is_rl_running {
            ui.add_space(6.0);
            status_text(
                ui,
                StatusTone::Warning,
                "ℹ Rocket League is currently running. You must restart the game once to see boost changes.",
            );
        }
    });
}
