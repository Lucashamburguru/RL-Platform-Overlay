use super::*;
pub(crate) fn render_dashboard_viewport(
    ctx: &egui::Context,
    state: Arc<AppState>,
    config: Arc<Config>,
    viewport_state: &mut DashboardViewportState,
    replay: Option<ReplayFeed>,
) {
    let placement = monitor::dashboard_placement(
        ctx,
        config.dashboard_monitor_index,
        config.dashboard_enabled && config.dashboard_fullscreen,
    );
    let pending_fullscreen_restore = viewport_state.pending_fullscreen_restore == Some(placement);
    if viewport_state.pending_fullscreen_restore.is_some() && !pending_fullscreen_restore {
        viewport_state.pending_fullscreen_restore = None;
    }

    let reset_fullscreen_for_monitor_change = cfg!(target_os = "windows")
        && placement.fullscreen
        && viewport_state.pending_fullscreen_restore.is_none()
        && viewport_state
            .placement
            .is_some_and(|previous| previous.fullscreen && previous != placement);

    let builder_fullscreen = placement.fullscreen && !reset_fullscreen_for_monitor_change;
    let viewport = egui::ViewportBuilder::default()
        .with_title("RL Second Screen Dashboard")
        .with_decorations(true)
        .with_resizable(true)
        .with_transparent(false)
        .with_mouse_passthrough(false)
        .with_fullscreen(builder_fullscreen)
        .with_position(placement.position)
        .with_inner_size(placement.size)
        .with_min_inner_size([960.0, 540.0]);

    if reset_fullscreen_for_monitor_change {
        viewport_state.pending_fullscreen_restore = Some(placement);
    } else if pending_fullscreen_restore {
        viewport_state.pending_fullscreen_restore = None;
    }
    viewport_state.placement = Some(placement);

    ctx.show_viewport_deferred(
        crate::ui_repaint::dashboard_viewport_id(),
        viewport,
        move |root_ui, _class| {
            let ctx = &root_ui.ctx().clone();
            let config = state.system.config.load();
            if ctx.input(|input| input.viewport().close_requested()) {
                if replay.is_some() {
                    crate::ui::settings::replay_viewer::stop_dashboard(ctx);
                }
                if config.dashboard_enabled {
                    state.update_config(|config| config.dashboard_enabled = false);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                return;
            }

            if reset_fullscreen_for_monitor_change {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(placement.position));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(placement.size.into()));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
                ctx.request_repaint();
            } else if pending_fullscreen_restore {
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(placement.position));
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(placement.size.into()));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
                ctx.request_repaint();
            }

            egui::CentralPanel::default()
                .frame(
                    egui::Frame::NONE
                        .fill(egui::Color32::from_rgb(10, 12, 16))
                        .inner_margin(egui::Margin::same(18)),
                )
                .show(root_ui, |ui| {
                    if let Some(feed) = &replay {
                        render_replay_dashboard(ui, feed, &config);
                    } else {
                        render_dashboard(ui, &state, config.as_ref());
                    }
                });
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        },
    );
}
