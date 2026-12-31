use super::*;

pub(super) fn render(
    ui: &mut egui::Ui,
    state: &Arc<AppState>,
    config_edit: &mut Config,
    changed: &mut bool,
) -> bool {
    let mut editing_key = false;
    settings_section(ui, "Ballchasing.com Replay Uploader", |ui| {
        if ui
            .checkbox(&mut config_edit.ballchasing_enabled, "Enable Auto-Upload")
            .changed()
        {
            *changed = true;
        }
        ui.label(helper_text(
                "Auto-upload checks replays modified in the last 15 minutes. Use bulk upload for older files.",
            ));

        ui.add_space(6.0);

        // API Key Section
        setting_row(ui, "API Key", |ui| {
            let show_key_id = ui.make_persistent_id("show_bc_api_key");
            let mut show_key = ui.data(|d| d.get_temp::<bool>(show_key_id).unwrap_or(false));

            let input_width = (ui.available_width() - 58.0).max(160.0);
            let response = if show_key {
                ui.add_sized(
                    [input_width, 22.0],
                    egui::TextEdit::singleline(&mut config_edit.ballchasing_api_key),
                )
            } else {
                ui.add_sized(
                    [input_width, 22.0],
                    egui::TextEdit::singleline(&mut config_edit.ballchasing_api_key).password(true),
                )
            };

            editing_key = response.has_focus() || response.changed();
            if response.changed() {
                *changed = true;
            }

            if ui.checkbox(&mut show_key, "Show").changed() {
                ui.data_mut(|d| d.insert_temp(show_key_id, show_key));
            }
        });

        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(helper_text("Get your API key at:"));
            ui.hyperlink_to("ballchasing.com/upload", "https://ballchasing.com/upload");
        });

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(helper_text(
                "Free tier quotas: 20 uploads/day, 70/week. To get higher limits, support them on:",
            ));
            ui.hyperlink_to("Patreon", "https://www.patreon.com/ballchasing");
        });

        ui.add_space(8.0);

        // Verify key button
        let verify_status_id = ui.make_persistent_id("bc_verify_status");
        let mut verification = ui
            .data(|d| d.get_temp::<TokenVerification>(verify_status_id))
            .unwrap_or_default();
        verification.update_input(config_edit.ballchasing_api_key.trim());
        ui.data_mut(|d| d.insert_temp(verify_status_id, verification.clone()));

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    !config_edit.ballchasing_api_key.trim().is_empty()
                        && !matches!(verification.result, VerificationResult::Checking),
                    egui::Button::new("Verify Token"),
                )
                .clicked()
            {
                let api_key = config_edit.ballchasing_api_key.trim().to_string();
                let ui_ctx = ui.ctx().clone();

                verification.revision = verification.revision.wrapping_add(1);
                let revision = verification.revision;
                verification.result = VerificationResult::Checking;
                ui.data_mut(|d| d.insert_temp(verify_status_id, verification.clone()));

                let client = state.system.ballchasing_client.clone();
                tokio::spawn(async move {
                    let result = crate::replays::verify_token(&client, &api_key).await;
                    ui_ctx.data_mut(|d| {
                        if let Some(mut current) = d.get_temp::<TokenVerification>(verify_status_id)
                        {
                            current.complete(revision, result);
                            d.insert_temp(verify_status_id, current);
                        }
                    });
                    ui_ctx.request_repaint();
                });
            }

            match &verification.result {
                VerificationResult::Unverified => {
                    ui.label("Not verified");
                }
                VerificationResult::Checking => {
                    ui.spinner();
                    ui.label("Checking…");
                }
                VerificationResult::Valid => status_text(ui, StatusTone::Success, "Token valid"),
                VerificationResult::Failed(error) => status_text(ui, StatusTone::Error, error),
            }
        });

        ui.add_space(10.0);

        // Visibility Preference
        setting_row(ui, "Replay Visibility", |ui| {
            egui::ComboBox::new("bc_visibility", "")
                .selected_text(match config_edit.ballchasing_visibility.as_str() {
                    "public" => "Public",
                    "unlisted" => "Unlisted",
                    "private" => "Private",
                    _ => "Public",
                })
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_value(
                            &mut config_edit.ballchasing_visibility,
                            "public".to_string(),
                            "Public",
                        )
                        .clicked()
                    {
                        *changed = true;
                    }
                    if ui
                        .selectable_value(
                            &mut config_edit.ballchasing_visibility,
                            "unlisted".to_string(),
                            "Unlisted",
                        )
                        .clicked()
                    {
                        *changed = true;
                    }
                    if ui
                        .selectable_value(
                            &mut config_edit.ballchasing_visibility,
                            "private".to_string(),
                            "Private",
                        )
                        .clicked()
                    {
                        *changed = true;
                    }
                });
        });

        // Replays Directory
        setting_row(ui, "Replay Folder", |ui| {
            ui.horizontal(|ui| {
                let input_width = (ui.available_width() - 120.0).max(80.0);
                if ui
                    .add_sized(
                        [input_width, 22.0],
                        egui::TextEdit::singleline(&mut config_edit.replays_folder),
                    )
                    .changed()
                {
                    *changed = true;
                }
                let auto_detect_btn = ui.button("Auto-detect");
                if auto_detect_btn.clicked() {
                    let paths = state.system.game_paths.load();
                    if paths.replay_dirs.len() == 1 {
                        config_edit.replays_folder =
                            paths.replay_dirs[0].to_string_lossy().into_owned();
                        *changed = true;
                        ui.data_mut(|d| {
                            d.insert_temp(
                                ui.make_persistent_id("replay_path_autodetect_failed"),
                                false,
                            )
                        });
                    } else {
                        ui.data_mut(|d| {
                            d.insert_temp(
                                ui.make_persistent_id("replay_path_autodetect_failed"),
                                true,
                            )
                        });
                    }
                }
            });
        });

        let paths = state.system.game_paths.load();
        if paths.replay_dirs.len() > 1 {
            egui::ComboBox::from_id_salt("replay_folder_candidates")
                .selected_text("Choose a detected replay folder")
                .show_ui(ui, |ui| {
                    for path in &paths.replay_dirs {
                        if ui
                            .selectable_label(
                                config_edit.replays_folder == path.to_string_lossy(),
                                path.to_string_lossy(),
                            )
                            .clicked()
                        {
                            config_edit.replays_folder = path.to_string_lossy().into_owned();
                            *changed = true;
                        }
                    }
                });
        }

        // Folder Path Validation
        let path_valid = check_folder(ui, &config_edit.replays_folder);
        if path_valid == Some(true) {
            maybe_start_metadata_scan(state, &config_edit.replays_folder);
        }

        match path_valid {
            Some(true) => {
                status_text(ui, StatusTone::Success, "✔ Valid replay directory.");
            }
            Some(false) => {
                status_text(ui, StatusTone::Error, "❌ Directory not found.");
            }
            None if !config_edit.replays_folder.trim().is_empty() => {
                ui.label("Checking replay folder…");
            }
            None => {
                status_text(
                    ui,
                    StatusTone::Warning,
                    "⚠ Path unconfigured. Click Auto-detect.",
                );
            }
        }

        if ui.data(|d| {
            d.get_temp::<bool>(ui.make_persistent_id("replay_path_autodetect_failed"))
                .unwrap_or(false)
        }) {
            status_text(
                ui,
                StatusTone::Error,
                "❌ Auto-detection failed. Could not locate Rocket League replays folder. Please specify it manually.",
            );
        }

        ui.add_space(6.0);
        status_text(
            ui,
            StatusTone::Warning,
            "⚠ Note: Bulk uploading waits 30s between files to respect Ballchasing.com limits.",
        );
        ui.add_space(6.0);

        ui.separator();
        ui.heading("Upload and download operations");
        // Sync and Upload buttons
        ui.horizontal_wrapped(|ui| {
            let api_key_empty = config_edit.ballchasing_api_key.trim().is_empty();
            let path_invalid = path_valid != Some(true);
            let progress = state.replays.upload_progress.load();
            let bulk_running = progress.running;
            let bulk_paused = progress.paused;
            let sync_running = state.replays.sync_running.load(Ordering::SeqCst);

            // Upload Existing
            let upload_btn = ui.add_enabled(
                !api_key_empty && !path_invalid && !bulk_running,
                egui::Button::new("Upload Existing Replays"),
            );
            if upload_btn.clicked() {
                crate::replays::start_bulk_upload_task(state.clone());
            }

            if bulk_running {
                let pause_label = if bulk_paused { "Resume" } else { "Pause" };
                if ui.button(pause_label).clicked() {
                    crate::replays::set_bulk_upload_paused(state, !bulk_paused);
                }
                if ui
                    .add_enabled(
                        !progress.stop_requested,
                        egui::Button::new(if progress.stop_requested {
                            "Stopping…"
                        } else {
                            "Stop"
                        }),
                    )
                    .clicked()
                {
                    crate::replays::stop_bulk_upload(state);
                }
            }

            // Sync Cache
            let sync_btn = ui.add_enabled(
                !api_key_empty && !bulk_running && !sync_running,
                egui::Button::new(if sync_running {
                    "Syncing Uploaded Cache..."
                } else {
                    "Sync Uploaded Cache"
                }),
            );
            if sync_btn.clicked() {
                crate::replays::start_sync_replays_task(state.clone());
            }
        });

        ui.add_space(8.0);

        ui.label("Download replays by Ballchasing ID or link (one per line or comma-separated)");
        ui.horizontal(|ui| {
            let download_id_id = ui.make_persistent_id("bc_download_id");
            let mut download_id =
                ui.data(|d| d.get_temp::<String>(download_id_id).unwrap_or_default());

            let response = ui.add_sized(
                [(ui.available_width() - 104.0).max(100.0), 52.0],
                egui::TextEdit::multiline(&mut download_id)
                    .desired_rows(2)
                    .hint_text("Paste replay IDs or https://ballchasing.com/replay/..."),
            );
            if response.changed() {
                ui.data_mut(|d| d.insert_temp(download_id_id, download_id.clone()));
            }

            let download_active = !downloads_available(state);
            let api_key_empty = config_edit.ballchasing_api_key.trim().is_empty();
            let path_invalid = path_valid != Some(true);

            let btn = ui.add_enabled(
                !download_active
                    && !api_key_empty
                    && !path_invalid
                    && !download_id.trim().is_empty(),
                egui::Button::new("Download"),
            );
            if btn.clicked() {
                let id_clean = download_id.trim().to_string();
                crate::replays::start_download_replay_task(state.clone(), id_clean);
            }
        });

        ui.add_space(8.0);

        render_download_progress(ui, state);
        render_upload_progress(ui, state);

        ui.separator();
        ui.add_space(6.0);

        // Status Indicator
        let current_status = if let Ok(status) = state.replays.ballchasing_status.lock() {
            status.clone()
        } else {
            "Idle".to_string()
        };

        setting_row(ui, "Uploader Status", |ui| {
            let tone = if current_status.starts_with("Success") {
                StatusTone::Success
            } else if current_status.starts_with("Error") {
                StatusTone::Error
            } else if current_status.starts_with("Partial failure")
                || current_status.contains("Uploading")
                || current_status.contains("Checking")
                || current_status.contains("Downloading")
            {
                StatusTone::Warning
            } else {
                StatusTone::Neutral
            };
            status_text(ui, tone, &current_status);
        });
    });
    editing_key
}

fn render_upload_progress(ui: &mut egui::Ui, state: &Arc<AppState>) {
    let progress = state.replays.upload_progress.load();
    if !progress.running && progress.total == 0 && progress.recent_events.is_empty() {
        return;
    }

    ui.add_space(4.0);
    let fraction = if progress.total == 0 {
        0.0
    } else {
        (progress.processed as f32 / progress.total as f32).clamp(0.0, 1.0)
    };
    ui.add(egui::ProgressBar::new(fraction).text(format!(
        "{}/{} processed | {} uploaded | {} skipped | {} failed",
        progress.processed, progress.total, progress.uploaded, progress.skipped, progress.failed
    )));

    if progress.running {
        if progress.paused {
            status_text(ui, StatusTone::Warning, "Paused");
        } else if !progress.current_file.is_empty() {
            ui.label(helper_text(format!(
                "Current file: {}",
                progress.current_file
            )));
        }
    }

    if !progress.last_error.is_empty() {
        status_text(
            ui,
            StatusTone::Error,
            format!("Last error: {}", progress.last_error),
        );
    }

    if !progress.recent_events.is_empty() {
        egui::CollapsingHeader::new("Recent Upload Events")
            .default_open(progress.running)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(96.0)
                    .show(ui, |ui| {
                        for event in progress.recent_events.iter().rev() {
                            ui.label(
                                egui::RichText::new(event)
                                    .font(egui::FontId::monospace(10.0))
                                    .color(
                                        if event.starts_with("Failed")
                                            || event.starts_with("Stopped")
                                        {
                                            egui::Color32::from_rgb(230, 120, 100)
                                        } else if event.starts_with("Skipped") {
                                            egui::Color32::from_rgb(225, 190, 90)
                                        } else {
                                            egui::Color32::from_gray(180)
                                        },
                                    ),
                            );
                        }
                    });
            });
    }

    ui.add_space(4.0);
}
