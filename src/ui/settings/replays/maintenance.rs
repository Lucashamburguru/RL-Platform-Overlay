use super::*;

pub(super) fn render(
    ui: &mut egui::Ui,
    state: &Arc<AppState>,
    config_edit: &Config,
    confirm_modal: &mut Option<crate::ui::app::ConfirmAction>,
) {
    settings_section(ui, "Tools & Maintenance", |ui| {
        ui.label("Clearing upload membership keeps replay files, but future scans may upload them again.");
        let can_clear = crate::replays::can_clear_upload_ledger(state);
        if ui
            .add_enabled(can_clear, egui::Button::new("Clear Upload Cache…"))
            .clicked()
        {
            *confirm_modal = Some(crate::ui::app::ConfirmAction::ClearUploadCache);
        }
        if !can_clear {
            ui.label(
                "Wait for uploads, downloads and sync to finish. You can stop bulk uploads above.",
            );
        }
        crate::ui::common::maintenance_status(ui, &state.replays.clear_status.load());
        ui.separator();
        ui.heading("Hoops Replay Fixer");
        ui.label("Fixes legacy/broken Rocket League Hoops replays in your folder by patching old mutator, stadium, and goal volume tags. Backups (.replay.bak) are automatically saved before patching.");

        ui.add_space(8.0);

        // Path validation feedback
        let path_valid = check_folder(ui, &config_edit.replays_folder);
        ui.horizontal_wrapped(|ui| {
            let scan_btn = ui.add_enabled(
                path_valid == Some(true),
                egui::Button::new("Scan & Fix Replays Folder"),
            );
            if scan_btn.clicked() {
                crate::hoops_fixer::start_folder_fix_task(state.clone());
            }

            let restore_btn = ui.add_enabled(
                path_valid == Some(true),
                egui::Button::new("Restore Backups"),
            );
            if restore_btn.clicked() {
                crate::hoops_fixer::start_restore_backups_task(state.clone());
            }

            let delete_btn = ui.add_enabled(
                path_valid == Some(true),
                egui::Button::new("Delete Backups"),
            );
            if delete_btn.clicked() {
                *confirm_modal = Some(crate::ui::app::ConfirmAction::DeleteBackups);
            }
        });

        // Status Indicator
        let fixer_status = if let Ok(status) = state.hoops_fixer.hoops_fixer_status.lock() {
            status.clone()
        } else {
            "Idle".to_string()
        };

        ui.add_space(6.0);
        setting_row(ui, "Fixer Status", |ui| {
            let tone = if fixer_status.starts_with("Success") {
                StatusTone::Success
            } else if fixer_status.starts_with("Error") {
                StatusTone::Error
            } else if fixer_status.contains("Scanning") || fixer_status.contains("Checking") {
                StatusTone::Warning
            } else {
                StatusTone::Neutral
            };
            status_text(ui, tone, &fixer_status);
        });

        // Output Logs Box
        let logs = if let Ok(l) = state.hoops_fixer.hoops_fixer_logs.lock() {
            l.clone()
        } else {
            Vec::new()
        };

        if !logs.is_empty() {
            ui.add_space(8.0);
            ui.label("Fixer Logs:");
            egui::ScrollArea::vertical()
                .max_height(120.0)
                .show(ui, |ui| {
                    for log_line in &logs {
                        ui.label(
                            egui::RichText::new(log_line)
                                .font(egui::FontId::monospace(10.0))
                                .color(if log_line.starts_with("✔") {
                                    egui::Color32::from_rgb(120, 220, 120)
                                } else if log_line.contains("❌") {
                                    egui::Color32::from_rgb(220, 120, 120)
                                } else {
                                    egui::Color32::from_gray(170)
                                }),
                        );
                    }
                });
        }
    });
}
