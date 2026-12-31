use super::*;
impl MainApp {
    pub(super) fn render_settings_content(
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
                SettingsTab::Tournaments => crate::ui::tournaments::render(ui, &self.state, config_edit, &mut changed),
                SettingsTab::Session => crate::ui::settings::session_insights::render(ui,&self.state),
                SettingsTab::Dashboard => crate::ui::settings::render_dashboard_settings_tab(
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
                || config_edit.lobby_notes_enabled != config.lobby_notes_enabled
                || config_edit.lobby_history_indicators_enabled
                    != config.lobby_history_indicators_enabled;
            let history_enabled = config_edit.history_enabled;
            let history_indicators_enabled = config_edit.lobby_history_indicators_enabled
                || config_edit.lobby_notes_enabled
                || config_edit.encounter_notices_enabled;
            config_session.commit();
            if history_changed && history_enabled {
                crate::history::request_all_player_history_refresh(&self.state, true);
                crate::history::refresh_totals(&self.state);
                if history_indicators_enabled {
                    crate::history::refresh_lobby_history(&self.state);
                }
            }
        } else {
            drop(config_session);
        }
        // Apply account selection after committing any changes to the account lock.
        if let Some(selection) = account_selection {
            selection.apply(&self.state);
        }
    }

    pub(super) fn render_confirm_modal(&mut self, ctx: &egui::Context) {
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
