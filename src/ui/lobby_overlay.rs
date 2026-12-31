use crate::mmr::MmrSnapshot;
use crate::session::SessionMode;
use crate::state::{
    AppState, LocalMmrState, LocalPlayerIdentity, MmrState, PlayerInfo, standard_team,
};
use eframe::egui;
use std::borrow::Borrow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use super::common::{
    overlay_boost_color, overlay_disconnected_color, overlay_local_text_color, overlay_muted_color,
    overlay_panel_fill, overlay_panel_stroke, overlay_player_text_color, overlay_subtle_color,
    overlay_success_color, overlay_team_color, overlay_title_color,
};
use super::layout::{
    active_layout_drag_position, normalized_to_pos, persist_dragged_position,
    render_drag_position_handle,
};

pub(super) fn preview_lobby_players(state: &Arc<AppState>) -> Vec<PlayerInfo> {
    let players = state.game.players.load();
    let mut lobby_players: Vec<PlayerInfo> = players.values().cloned().collect();

    if lobby_players.is_empty() {
        let local_identity = state.game.local_player_identity.load();
        let local_mmr = state.mmr.local_mmr.load();
        let session = state.game.session.load();
        let local_team = session
            .local_team
            .or_else(|| {
                let team = state.game.local_team.load(Ordering::SeqCst);
                standard_team(team)
            })
            .unwrap_or(0);
        let opponent_team = if local_team == 0 { 1 } else { 0 };
        let (local_name, local_platform, local_primary_id) = if local_identity.is_known() {
            (
                local_identity.name.clone(),
                local_identity.platform.clone(),
                local_identity.primary_id.clone(),
            )
        } else {
            (
                "You (Local)".to_string(),
                "steam".to_string(),
                "Steam|preview|0".to_string(),
            )
        };

        lobby_players = vec![
            PlayerInfo {
                name: local_name,
                primary_id: local_primary_id,
                platform: local_platform,
                team: local_team,
                is_bot: false,
                is_local: true,
                boost: 100,
                boost_known: true,
                score: 350,
                goals: 1,
                assists: 1,
                saves: 1,
                shots: 3,
                dropshot_damage: None,
                touches: 14,
                car_touches: 3,
                demos: 2,
                mmr: local_mmr
                    .current
                    .clone()
                    .or_else(|| Some(preview_mmr(1150, "Champion I Div II"))),
            },
            PlayerInfo {
                name: "OpponentOne".to_string(),
                primary_id: "Epic|preview|0".to_string(),
                platform: "epic".to_string(),
                team: opponent_team,
                is_bot: false,
                is_local: false,
                boost: 45,
                boost_known: true,
                score: 210,
                goals: 0,
                assists: 0,
                saves: 2,
                shots: 2,
                dropshot_damage: None,
                touches: 8,
                car_touches: 1,
                demos: 0,
                mmr: Some(preview_mmr(1045, "Diamond II Div IV")),
            },
        ];
    }

    lobby_players
}

fn preview_mmr(rating: i32, tier_name: &str) -> MmrSnapshot {
    let mut playlists = HashMap::new();

    // Dynamic mapping for 1v1 tier name based on its rating
    let one_v_one_rating = rating - 150;
    let one_v_one_tier = if one_v_one_rating >= 1400 {
        "Grand Champion I"
    } else if one_v_one_rating >= 1200 {
        "Champion I"
    } else if one_v_one_rating >= 1000 {
        "Diamond II"
    } else if one_v_one_rating >= 800 {
        "Platinum III"
    } else if one_v_one_rating >= 600 {
        "Gold III"
    } else {
        "Silver III"
    };

    playlists.insert(
        10,
        crate::mmr::MmrPlaylistSnapshot {
            name: "Ranked Duel 1v1".to_string(),
            rating: one_v_one_rating,
            matches: Some(30),
            tier_name: one_v_one_tier.to_string(),
        },
    );
    playlists.insert(
        11,
        crate::mmr::MmrPlaylistSnapshot {
            name: "Ranked Doubles 2v2".to_string(),
            rating,
            matches: Some(120),
            tier_name: tier_name.to_string(),
        },
    );
    playlists.insert(
        13,
        crate::mmr::MmrPlaylistSnapshot {
            name: "Ranked Standard 3v3".to_string(),
            rating: rating - 80,
            matches: Some(50),
            tier_name: tier_name.to_string(),
        },
    );
    playlists.insert(
        27,
        crate::mmr::MmrPlaylistSnapshot {
            name: "Ranked Hoops".to_string(),
            rating: rating - 35,
            matches: Some(40),
            tier_name: tier_name.to_string(),
        },
    );
    playlists.insert(
        29,
        crate::mmr::MmrPlaylistSnapshot {
            name: "Ranked Dropshot".to_string(),
            rating: rating - 55,
            matches: Some(25),
            tier_name: tier_name.to_string(),
        },
    );
    MmrSnapshot {
        playlists,
        peak_rating: None,
        last_updated: None,
        ..Default::default()
    }
}

pub(super) fn lobby_theme_label(theme: crate::state::LobbyTheme) -> &'static str {
    match theme {
        crate::state::LobbyTheme::Glass => "Glassmorphism",
        crate::state::LobbyTheme::Solid => "High-Contrast Solid",
        crate::state::LobbyTheme::Modern => "Modern Cyber",
        crate::state::LobbyTheme::Minimalist => "Minimalist Floating",
    }
}

pub(super) fn lobby_display_mode_label(mode: crate::state::LobbyDisplayMode) -> &'static str {
    match mode {
        crate::state::LobbyDisplayMode::Compact => "Compact",
        crate::state::LobbyDisplayMode::Expanded => "Expanded",
    }
}

pub(super) fn render_overlay(ctx: &egui::Context, state: &Arc<AppState>) {
    let config = state.system.config.load();
    let players = state.game.players.load();

    let area = egui::Area::new("overlay_area".into()).order(egui::Order::Foreground);
    let area = if let Some(position) = active_layout_drag_position(ctx, "lobby") {
        area.fixed_pos(position)
    } else if let Some(position) = config.lobby_manual_position {
        area.fixed_pos(normalized_to_pos(ctx, position))
    } else {
        // Fallback default: Center Right
        area.anchor(
            egui::Align2::RIGHT_CENTER,
            egui::vec2(-20.0, 0.0) * config.ui_scale,
        )
    };

    let area_response = area.show(ctx, |ui| {
        let preview;
        let players_vec: Vec<&PlayerInfo> = if config.layout_mode {
            preview = preview_lobby_players(state);
            preview.iter().collect()
        } else {
            players.values().collect()
        };
        let local_identity = state.game.local_player_identity.load();
        let local_player_name = state.game.local_player_name.load();
        let session = state.game.session.load();
        let history_summaries = state.history.player_summaries.load();
        draw_lobby_panel(
            ui,
            &players_vec,
            &config,
            state.flags.is_connected.load(Ordering::SeqCst),
            Some(&local_identity),
            Some(local_player_name.as_str()),
            &state.mmr,
            session.active_mode,
            Some(&history_summaries),
            None,
        );
        render_drag_position_handle(ui, config.layout_mode, config.ui_scale)
    });

    if let Some(drag_response) = area_response.inner {
        persist_dragged_position(
            ctx,
            state,
            area_response.response.rect.min,
            "lobby",
            &drag_response,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_lobby_panel(
    ui: &mut egui::Ui,
    players: &[impl Borrow<PlayerInfo>],
    config: &crate::state::Config,
    is_connected: bool,
    local_identity: Option<&LocalPlayerIdentity>,
    local_player_name: Option<&str>,
    mmr_state: &MmrState,
    session_mode: SessionMode,
    history_summaries: Option<&HashMap<String, crate::history::PlayerHistorySummary>>,
    scale_override: Option<f32>,
) {
    let local_mmr = mmr_state.local_mmr.load();
    let failed_lookups = mmr_state.failed_lobby_lookups.load();
    let scale = scale_override.unwrap_or(config.ui_scale);
    let (fill, stroke) = match config.lobby_theme {
        crate::state::LobbyTheme::Glass => (
            overlay_panel_fill(config.transparency),
            overlay_panel_stroke(),
        ),
        crate::state::LobbyTheme::Solid => (
            egui::Color32::from_rgba_unmultiplied(10, 10, 12, 255),
            egui::Stroke::new(1.0_f32, egui::Color32::from_gray(50)),
        ),
        crate::state::LobbyTheme::Modern => (
            egui::Color32::from_rgba_unmultiplied(12, 14, 18, config.transparency.max(220)),
            egui::Stroke::new(
                1.2_f32,
                egui::Color32::from_rgba_unmultiplied(0, 176, 255, 140),
            ),
        ),
        crate::state::LobbyTheme::Minimalist => (egui::Color32::TRANSPARENT, egui::Stroke::NONE),
    };

    let frame = egui::Frame::default()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(6.0 * scale)
        .inner_margin(8.0 * scale);

    frame.show(ui, |ui| {
        let content_width = match config.lobby_display_mode {
            crate::state::LobbyDisplayMode::Compact => 270.0 * scale,
            crate::state::LobbyDisplayMode::Expanded => 315.0 * scale,
        };
        ui.set_min_width(content_width);
        ui.set_max_width(content_width);

        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("LOBBY")
                        .size(10.0 * scale)
                        .color(overlay_title_color())
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let status_color = if is_connected {
                        overlay_success_color()
                    } else {
                        overlay_disconnected_color()
                    };
                    ui.label(
                        egui::RichText::new("●")
                            .color(status_color)
                            .size(7.0 * scale),
                    );
                    ui.label(
                        egui::RichText::new(session_mode.label())
                            .size(8.5 * scale)
                            .color(overlay_muted_color()),
                    );
                });
            });

            ui.add_space(4.0 * scale);

            let player_count = players.len();
            let mut sorted_players: Vec<_> = players
                .iter()
                .map(Borrow::borrow)
                .filter(|p| config.show_bots || !p.is_bot)
                .collect();
            sorted_players.sort_by(|a, b| {
                let a_local =
                    is_local_lobby_player(a, local_identity, local_player_name, player_count);
                let b_local =
                    is_local_lobby_player(b, local_identity, local_player_name, player_count);
                a.team
                    .cmp(&b.team)
                    .then_with(|| b_local.cmp(&a_local))
                    // ⚡ Bolt: Use zero-allocation iterator for case-insensitive sort to prevent heap allocations in render loop
                    .then_with(|| {
                        a.name
                            .bytes()
                            .map(|b| b.to_ascii_lowercase())
                            .cmp(b.name.bytes().map(|b| b.to_ascii_lowercase()))
                    })
            });

            if sorted_players.is_empty() {
                ui.label(
                    egui::RichText::new("Waiting...")
                        .size(11.0 * scale)
                        .italics()
                        .color(overlay_subtle_color()),
                );
            } else {
                let leader = mmr_leader(
                    config,
                    session_mode,
                    sorted_players.iter().filter(|p| !p.is_bot).filter_map(|p| {
                        p.mmr.as_ref().or_else(|| {
                            is_local_lobby_player(
                                p,
                                local_identity,
                                local_player_name,
                                player_count,
                            )
                            .then_some(local_mmr.current.as_ref())
                            .flatten()
                        })
                    }),
                );
                let mut previous_team = None;
                for p in sorted_players {
                    if previous_team != Some(p.team) {
                        if previous_team.is_some() {
                            ui.add_space(4.0 * scale);
                        }
                        render_team_header(ui, p.team, scale);
                        ui.add_space(2.0 * scale);
                        previous_team = Some(p.team);
                    }

                    render_lobby_player_row(
                        ui,
                        p,
                        config,
                        scale,
                        content_width,
                        local_identity,
                        local_player_name,
                        &local_mmr,
                        leader,
                        &failed_lookups,
                        player_count,
                        session_mode,
                        history_summaries,
                    );
                    ui.add_space(2.0 * scale);
                }
            }
        });
    });
}

fn render_team_header(ui: &mut egui::Ui, team: u8, scale: f32) {
    let color = team_color(team);
    let label = team_label(team);
    ui.horizontal(|ui| {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(18.0 * scale, 2.0 * scale), egui::Sense::hover());
        ui.painter().rect_filled(rect, 1.0 * scale, color);
        ui.label(
            egui::RichText::new(label)
                .size(8.5 * scale)
                .color(color)
                .strong(),
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn render_lobby_player_row(
    ui: &mut egui::Ui,
    player: &PlayerInfo,
    config: &crate::state::Config,
    scale: f32,
    content_width: f32,
    local_identity: Option<&LocalPlayerIdentity>,
    local_player_name: Option<&str>,
    local_mmr: &LocalMmrState,
    leader: Option<MmrLeader>,
    failed_lookups: &HashMap<String, Instant>,
    player_count: usize,
    session_mode: SessionMode,
    history_summaries: Option<&HashMap<String, crate::history::PlayerHistorySummary>>,
) {
    let team_color = team_color(player.team);
    let is_local = is_local_lobby_player(player, local_identity, local_player_name, player_count);
    let mmr = player
        .mmr
        .as_ref()
        .or_else(|| is_local.then_some(local_mmr.current.as_ref()).flatten());
    let mut rank = select_display_rank(mmr, session_mode, player_count, config.show_peak_rank);
    if let Some(rank) = &mut rank {
        rank.crowned = !player.is_bot && leader.is_some_and(|top| top.matches(mmr, config));
    }
    let rank_failed = rank.is_none()
        && if is_local {
            !local_mmr.error.is_empty()
        } else {
            crate::mmr::lobby_rank_lookup_failed(player, failed_lookups)
        };
    let name_color = if is_local {
        overlay_local_text_color()
    } else if player.is_bot {
        egui::Color32::from_gray(140)
    } else {
        overlay_player_text_color()
    };

    let summary = if config.history_enabled && !is_local && !player.is_bot {
        history_summary_for_player(player, history_summaries)
    } else {
        None
    };
    let badge = summary.filter(|_| config.lobby_history_indicators_enabled);
    if config.lobby_display_mode == crate::state::LobbyDisplayMode::Compact {
        render_compact_row(
            ui,
            player,
            rank,
            rank_failed,
            is_local,
            name_color,
            config,
            scale,
            content_width,
            team_color,
            badge,
        );
    } else {
        render_expanded_row_v2(
            ui,
            player,
            rank,
            rank_failed,
            mmr.is_none(),
            is_local,
            name_color,
            config,
            scale,
            content_width,
            team_color,
            badge,
        );
    }
    if config.lobby_notes_enabled
        && let Some(summary) = summary
        && !summary.note.is_empty()
    {
        ui.horizontal(|ui| {
            ui.set_max_width(content_width);
            ui.add_space(19.0 * scale);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("Note · {}", summary.note))
                        .size(12.0 * scale)
                        .color(egui::Color32::from_rgb(255, 215, 145)),
                )
                .truncate()
                .show_tooltip_when_elided(false),
            );
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn render_compact_row(
    ui: &mut egui::Ui,
    player: &PlayerInfo,
    rank: Option<RankDisplay<'_>>,
    rank_failed: bool,
    is_local: bool,
    name_color: egui::Color32,
    config: &crate::state::Config,
    scale: f32,
    content_width: f32,
    team_color: egui::Color32,
    badge: Option<&crate::history::PlayerHistorySummary>,
) {
    let accent_width = 3.0 * scale;
    let row_height = 18.0 * scale;
    let gap = 8.0 * scale;

    ui.horizontal(|ui| {
        ui.set_width(content_width);

        // 1. Accent Bar
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(accent_width, row_height), egui::Sense::hover());
        ui.painter().rect_filled(rect, 1.5 * scale, team_color);
        ui.add_space(gap);

        // 2. Left group: Name, YOU, MMR Badge
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0 * scale;

            // Player Name
            ui.label(
                egui::RichText::new(&player.name)
                    .color(name_color)
                    .size(11.0 * scale)
                    .strong(),
            );

            if is_local {
                render_you_badge(ui, scale);
            }

            if config.show_lobby_ranks {
                if let Some(rank) = rank {
                    render_mmr_badge(ui, rank, false, scale);
                } else if rank_failed {
                    render_rank_lookup_failed(ui, scale);
                }
            }

            if let Some(summary) = badge {
                render_history_badge(ui, summary, scale);
            }
        });

        // 3. Right group
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0 * scale;

            // Boost percentage
            if config.show_stats {
                let boost = egui::RichText::new(format!("{}%", player.boost))
                    .size(10.0 * scale)
                    .color(boost_color(player.boost))
                    .strong();
                ui.label(boost);
            }

            // Platform Icon
            ui.add(
                egui::Image::new(platform_icon(player))
                    .max_width(9.0 * scale)
                    .maintain_aspect_ratio(true),
            );

            // Platform Name
            render_platform_name(ui, &player.platform, 8.5 * scale);
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_expanded_row_v2(
    ui: &mut egui::Ui,
    player: &PlayerInfo,
    rank: Option<RankDisplay<'_>>,
    rank_failed: bool,
    missing_mmr: bool,
    is_local: bool,
    name_color: egui::Color32,
    config: &crate::state::Config,
    scale: f32,
    content_width: f32,
    team_color: egui::Color32,
    badge: Option<&crate::history::PlayerHistorySummary>,
) {
    let accent_width = 3.0 * scale;
    let accent_height = 32.0 * scale;
    let gap = 8.0 * scale;

    let platform_width = 82.0 * scale;
    let stats_width = 76.0 * scale;
    let total_fixed_width = accent_width + (gap * 3.0) + platform_width + stats_width;
    let identity_width = (content_width - total_fixed_width).max(130.0 * scale);

    ui.horizontal(|ui| {
        ui.set_width(content_width);

        // 1. Accent Bar
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(accent_width, accent_height),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(rect, 1.5 * scale, team_color);
        ui.add_space(gap);

        // 2. Identity Column (Name on line 1, Rank & MMR Badge on line 2)
        ui.allocate_ui_with_layout(
            egui::vec2(identity_width, accent_height),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(identity_width);
                ui.spacing_mut().item_spacing.y = 2.0 * scale;
                // Line 1: Player Name + YOU badge
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0 * scale;
                    ui.label(
                        egui::RichText::new(&player.name)
                            .color(name_color)
                            .size(12.0 * scale)
                            .strong(),
                    );
                    if is_local {
                        render_you_badge(ui, scale);
                    }
                    if let Some(summary) = badge {
                        render_history_badge(ui, summary, scale);
                    }
                });

                // Line 2: MMR Badge + Optional Matches Played
                if config.show_lobby_ranks {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0 * scale;
                        let show_matches = config.show_lobby_matches
                            && rank.is_some_and(|rank| rank.matches.is_some_and(|n| n > 0));

                        if let Some(rank) = rank {
                            render_mmr_badge(ui, rank, true, scale);
                            if show_matches {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} Games",
                                        rank.matches.unwrap_or(0)
                                    ))
                                    .size(7.0 * scale)
                                    .color(overlay_subtle_color()),
                                );
                            }
                        } else if rank_failed {
                            render_rank_lookup_failed(ui, scale);
                        } else if missing_mmr && should_fetch_rank(player) {
                            ui.label(
                                egui::RichText::new("Fetching rank...")
                                    .color(overlay_subtle_color())
                                    .size(8.5 * scale),
                            );
                        } else {
                            ui.label(
                                egui::RichText::new("-")
                                    .color(overlay_subtle_color())
                                    .size(8.5 * scale),
                            );
                        }
                    });
                }
            },
        );

        ui.add_space(gap);

        // 3. Platform Column (Centered Column)
        ui.allocate_ui_with_layout(
            egui::vec2(platform_width, accent_height),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.set_width(platform_width);
                ui.add_space(10.0 * scale);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0 * scale;
                    ui.add(
                        egui::Image::new(platform_icon(player))
                            .max_width(9.0 * scale)
                            .maintain_aspect_ratio(true),
                    );
                    render_platform_name(ui, &player.platform, 8.5 * scale);
                });
            },
        );

        ui.add_space(gap);

        // 4. Stats Column (Right side, right-aligned)
        ui.allocate_ui_with_layout(
            egui::vec2(stats_width, accent_height),
            egui::Layout::top_down(egui::Align::Max),
            |ui| {
                ui.set_width(stats_width);
                ui.spacing_mut().item_spacing.y = 2.0 * scale;
                // Line 1: Boost %
                let boost = egui::RichText::new(format!("{}%", player.boost))
                    .size(10.0 * scale)
                    .color(boost_color(player.boost))
                    .strong();
                ui.label(boost);

                // Line 2: Touches | Bumps | Demos
                if config.show_stats {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} TCH | {} BMP | {} DEM",
                            player.touches, player.car_touches, player.demos
                        ))
                        .size(7.0 * scale)
                        .color(overlay_subtle_color()),
                    );
                }
            },
        );
    });
}

fn render_you_badge(ui: &mut egui::Ui, scale: f32) {
    ui.label(
        egui::RichText::new("YOU")
            .size(7.0 * scale)
            .color(overlay_success_color())
            .strong(),
    );
}

fn history_summary_for_player<'a>(
    player: &PlayerInfo,
    history_summaries: Option<&'a HashMap<String, crate::history::PlayerHistorySummary>>,
) -> Option<&'a crate::history::PlayerHistorySummary> {
    let key = crate::history::player_key(player)?;
    history_summaries?.get(key.as_str())
}

fn render_history_badge(
    ui: &mut egui::Ui,
    summary: &crate::history::PlayerHistorySummary,
    scale: f32,
) {
    if summary.total_games() == 0 {
        return;
    }

    ui.label(
        egui::RichText::new(format!(
            "Seen {} With {} Vs {}",
            summary.total_games(),
            summary.games_with,
            summary.games_against
        ))
        .size(7.0 * scale)
        .color(egui::Color32::from_gray(145)),
    );
}

pub(super) fn render_platform_name(ui: &mut egui::Ui, platform: &str, size: f32) {
    let normalized = crate::stats_api_parser::format_platform(platform);
    if normalized == "Epic" {
        let mut job = egui::text::LayoutJob::default();
        let colors = [
            egui::Color32::from_rgb(255, 90, 90),   // Red
            egui::Color32::from_rgb(255, 170, 70),  // Orange
            egui::Color32::from_rgb(240, 220, 50),  // Yellow
            egui::Color32::from_rgb(70, 230, 90),   // Green
            egui::Color32::from_rgb(70, 180, 255),  // Blue
            egui::Color32::from_rgb(180, 100, 255), // Purple
        ];
        for (i, c) in normalized.chars().enumerate() {
            let color = colors[i % colors.len()];
            job.append(
                &c.to_string(),
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::proportional(size),
                    color,
                    ..Default::default()
                },
            );
        }
        ui.label(job);
    } else {
        let color = platform_name_color(normalized);

        ui.label(egui::RichText::new(normalized).size(size).color(color));
    }
}

fn platform_name_color(normalized_platform: &str) -> egui::Color32 {
    if normalized_platform == "Steam" {
        egui::Color32::from_rgb(245, 247, 250)
    } else if normalized_platform == "Xbox" {
        egui::Color32::from_rgb(30, 200, 80)
    } else if normalized_platform == "PSN" {
        egui::Color32::from_rgb(41, 140, 255)
    } else if normalized_platform == "Switch" {
        egui::Color32::from_rgb(255, 65, 80)
    } else {
        egui::Color32::from_gray(150)
    }
}

fn render_rank_icon(ui: &mut egui::Ui, icon: egui::ImageSource<'static>, size: f32) {
    ui.add(
        egui::Image::new(icon)
            .max_size(egui::vec2(size, size))
            .maintain_aspect_ratio(true),
    );
}

fn render_mmr_badge(ui: &mut egui::Ui, rank: RankDisplay<'_>, show_rank_name: bool, scale: f32) {
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgba_unmultiplied(8, 10, 14, 180))
        .stroke(egui::Stroke::new(
            0.7 * scale,
            egui::Color32::from_rgba_unmultiplied(180, 200, 255, 80),
        ))
        .corner_radius(4.0 * scale)
        .inner_margin(egui::Margin::symmetric(
            (4.0 * scale).round() as i8,
            (2.0 * scale).round() as i8,
        ));

    frame
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0 * scale;
                if rank.crowned {
                    render_crown(ui, 12.0 * scale);
                }
                if rank.is_peak {
                    ui.label(
                        egui::RichText::new("Peak")
                            .size(7.5 * scale)
                            .color(egui::Color32::from_rgb(180, 200, 255)),
                    );
                }
                if let Some(icon) = rank_icon(rank.tier_name) {
                    render_rank_icon(ui, icon, 12.0 * scale);
                }
                let label = if show_rank_name {
                    Some(rank.tier_name)
                } else {
                    rank.tier_name.split_once(" Div ").map(|(_, div)| div)
                };
                if let Some(label) = label {
                    ui.label(
                        egui::RichText::new(label)
                            .size(7.5 * scale)
                            .color(egui::Color32::from_rgb(180, 200, 255)),
                    );
                }
                ui.label(
                    egui::RichText::new(mmr_badge_rating_text(rank.tier_name, rank.rating))
                        .size(8.5 * scale)
                        .color(overlay_player_text_color())
                        .strong(),
                );
            });
        })
        .response
        .on_hover_text(rank.tooltip());
}

fn mmr_badge_rating_text(rank: &str, rating: i32) -> String {
    if rank.trim().eq_ignore_ascii_case("unranked") {
        format!("MMR {rating}")
    } else {
        rating.to_string()
    }
}

pub(super) const RANK_LOOKUP_FAILED: &str = "Rank lookup failed";

fn render_rank_lookup_failed(ui: &mut egui::Ui, scale: f32) {
    ui.label(
        egui::RichText::new(RANK_LOOKUP_FAILED)
            .color(ui.visuals().warn_fg_color)
            .size(8.5 * scale),
    );
}

#[allow(dead_code)]
fn compact_player_text(player: &PlayerInfo) -> String {
    if should_fetch_rank(player) {
        format!("{} (Fetching...)", player.name)
    } else {
        player.name.clone()
    }
}

#[derive(Clone, Copy)]
pub(super) struct MmrLeader {
    playlist: i32,
    rating: i32,
}

fn current_rating(
    snapshot: &MmrSnapshot,
    playlist: i32,
    config: &crate::state::Config,
) -> Option<i32> {
    if config.show_peak_rank && snapshot.peak_rating.is_some() {
        return None;
    }
    // Display ranks may fall back to a different playlist. Never compare those.
    snapshot
        .playlists
        .get(&playlist)
        .filter(|p| !p.tier_name.is_empty())
        .map(|p| p.rating)
}

impl MmrLeader {
    pub(super) fn matches(
        self,
        snapshot: Option<&MmrSnapshot>,
        config: &crate::state::Config,
    ) -> bool {
        snapshot.and_then(|s| current_rating(s, self.playlist, config)) == Some(self.rating)
    }
}

pub(super) fn mmr_leader<'a>(
    config: &crate::state::Config,
    mode: SessionMode,
    snapshots: impl Iterator<Item = &'a MmrSnapshot>,
) -> Option<MmrLeader> {
    if !config.show_mmr_crown {
        return None;
    }
    let playlist = lobby_playlist_id(mode)?;
    let mut ratings = snapshots.filter_map(|s| current_rating(s, playlist, config));
    let first = ratings.next()?;
    let rating = first.max(ratings.max()?);
    Some(MmrLeader { playlist, rating })
}

pub(super) fn render_crown(ui: &mut egui::Ui, size: f32) {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
    let point = |x, y| rect.min + egui::vec2(x, y) * size;
    let gold = egui::Color32::from_rgb(255, 204, 68);
    let painter = ui.painter();
    for (left, tip, right) in [(0.14, 0.03, 0.57), (0.20, 0.50, 0.80), (0.43, 0.97, 0.86)] {
        painter.add(egui::Shape::convex_polygon(
            vec![
                point(left, 0.73),
                point(tip, if tip == 0.5 { 0.06 } else { 0.25 }),
                point(right, 0.73),
            ],
            gold,
            egui::Stroke::NONE,
        ));
    }
    painter.rect_filled(
        egui::Rect::from_min_max(point(0.14, 0.8), point(0.86, 0.93)),
        0.5,
        gold,
    );
    response.on_hover_text("Highest known current MMR in this playlist");
}

#[derive(Clone, Copy)]
pub(super) struct RankDisplay<'a> {
    pub playlist_name: &'a str,
    pub tier_name: &'a str,
    pub rating: i32,
    pub matches: Option<i32>,
    pub season: Option<&'a str>,
    pub is_peak: bool,
    crowned: bool,
}

impl RankDisplay<'_> {
    fn tooltip(self) -> String {
        if self.is_peak {
            let season = self.season.map_or(String::new(), |s| format!(" • {s}"));
            format!("Tracker Peak Rating • {}{season}", self.playlist_name)
        } else {
            format!("Current rating • {}", self.playlist_name)
        }
    }
}

pub(super) fn select_display_rank(
    mmr: Option<&MmrSnapshot>,
    session_mode: SessionMode,
    player_count: usize,
    show_peak_rank: bool,
) -> Option<RankDisplay<'_>> {
    let snapshot = mmr?;
    if show_peak_rank && let Some(peak) = snapshot.peak_rating.as_ref() {
        return Some(RankDisplay {
            playlist_name: &peak.playlist_name,
            tier_name: &peak.tier_name,
            rating: peak.rating,
            matches: None,
            season: peak.season.as_deref(),
            is_peak: true,
            crowned: false,
        });
    }
    let playlist = select_lobby_playlist(Some(snapshot), session_mode, player_count)?;
    Some(RankDisplay {
        playlist_name: &playlist.name,
        tier_name: &playlist.tier_name,
        rating: playlist.rating,
        matches: playlist.matches,
        season: None,
        is_peak: false,
        crowned: false,
    })
}

fn select_lobby_playlist(
    mmr: Option<&MmrSnapshot>,
    session_mode: SessionMode,
    player_count: usize,
) -> Option<&crate::mmr::MmrPlaylistSnapshot> {
    let snapshot = mmr?;

    if let Some(target_id) =
        lobby_playlist_id(session_mode).or_else(|| playlist_id_from_player_count(player_count))
        && let Some(playlist) = snapshot
            .playlists
            .get(&target_id)
            .filter(|p| !p.tier_name.is_empty())
    {
        return Some(playlist);
    }

    // Fallback: highest rating playlist
    best_playlist(mmr)
}

pub(super) fn lobby_playlist_id(session_mode: SessionMode) -> Option<i32> {
    session_mode.ranked_playlist_id()
}

fn playlist_id_from_player_count(player_count: usize) -> Option<i32> {
    match player_count {
        0 | 1 => None,
        2 => Some(10),
        3 | 4 => Some(11),
        _ => Some(13),
    }
}

fn best_playlist(mmr: Option<&MmrSnapshot>) -> Option<&crate::mmr::MmrPlaylistSnapshot> {
    mmr?.playlists
        .iter()
        .filter(|entry| *entry.0 != 0 && !entry.1.tier_name.is_empty())
        .map(|entry| entry.1)
        .max_by_key(|playlist| playlist.rating)
}

#[allow(dead_code)]
fn best_rank(mmr: Option<&MmrSnapshot>) -> Option<(String, i32)> {
    let playlist = best_playlist(mmr)?;
    Some((playlist.tier_name.clone(), playlist.rating))
}

pub(super) fn rank_icon(rank: &str) -> Option<egui::ImageSource<'static>> {
    let rank = rank.split(" Div ").next()?.trim();
    if rank.eq_ignore_ascii_case("bronze i") {
        Some(egui::include_image!("../../assets/ranks/bronze_1.png"))
    } else if rank.eq_ignore_ascii_case("bronze ii") {
        Some(egui::include_image!("../../assets/ranks/bronze_2.png"))
    } else if rank.eq_ignore_ascii_case("bronze iii") {
        Some(egui::include_image!("../../assets/ranks/bronze_3.png"))
    } else if rank.eq_ignore_ascii_case("silver i") {
        Some(egui::include_image!("../../assets/ranks/silver_1.png"))
    } else if rank.eq_ignore_ascii_case("silver ii") {
        Some(egui::include_image!("../../assets/ranks/silver_2.png"))
    } else if rank.eq_ignore_ascii_case("silver iii") {
        Some(egui::include_image!("../../assets/ranks/silver_3.png"))
    } else if rank.eq_ignore_ascii_case("gold i") {
        Some(egui::include_image!("../../assets/ranks/gold_1.png"))
    } else if rank.eq_ignore_ascii_case("gold ii") {
        Some(egui::include_image!("../../assets/ranks/gold_2.png"))
    } else if rank.eq_ignore_ascii_case("gold iii") {
        Some(egui::include_image!("../../assets/ranks/gold_3.png"))
    } else if rank.eq_ignore_ascii_case("platinum i") {
        Some(egui::include_image!("../../assets/ranks/platinum_1.png"))
    } else if rank.eq_ignore_ascii_case("platinum ii") {
        Some(egui::include_image!("../../assets/ranks/platinum_2.png"))
    } else if rank.eq_ignore_ascii_case("platinum iii") {
        Some(egui::include_image!("../../assets/ranks/platinum_3.png"))
    } else if rank.eq_ignore_ascii_case("diamond i") {
        Some(egui::include_image!("../../assets/ranks/diamond_1.png"))
    } else if rank.eq_ignore_ascii_case("diamond ii") {
        Some(egui::include_image!("../../assets/ranks/diamond_2.png"))
    } else if rank.eq_ignore_ascii_case("diamond iii") {
        Some(egui::include_image!("../../assets/ranks/diamond_3.png"))
    } else if rank.eq_ignore_ascii_case("champion i") {
        Some(egui::include_image!("../../assets/ranks/champion_1.png"))
    } else if rank.eq_ignore_ascii_case("champion ii") {
        Some(egui::include_image!("../../assets/ranks/champion_2.png"))
    } else if rank.eq_ignore_ascii_case("champion iii") {
        Some(egui::include_image!("../../assets/ranks/champion_3.png"))
    } else if rank.eq_ignore_ascii_case("grand champion i") {
        Some(egui::include_image!(
            "../../assets/ranks/grand_champion_1.png"
        ))
    } else if rank.eq_ignore_ascii_case("grand champion ii") {
        Some(egui::include_image!(
            "../../assets/ranks/grand_champion_2.png"
        ))
    } else if rank.eq_ignore_ascii_case("grand champion iii") {
        Some(egui::include_image!(
            "../../assets/ranks/grand_champion_3.png"
        ))
    } else if rank.eq_ignore_ascii_case("supersonic legend") {
        Some(egui::include_image!(
            "../../assets/ranks/supersonic_legend.png"
        ))
    } else if rank.eq_ignore_ascii_case("unranked") {
        Some(egui::include_image!("../../assets/ranks/unranked.png"))
    } else {
        None
    }
}

fn should_fetch_rank(player: &PlayerInfo) -> bool {
    !player.is_local
        && !player.is_bot
        && !player.platform.eq_ignore_ascii_case("bot")
        && !player.platform.eq_ignore_ascii_case("unknown")
}

pub(super) fn is_local_lobby_player(
    player: &PlayerInfo,
    local_identity: Option<&LocalPlayerIdentity>,
    local_player_name: Option<&str>,
    player_count: usize,
) -> bool {
    if player.is_local || (player_count == 1 && !player.is_bot) {
        return true;
    }
    if let Some(local_player_name) = local_player_name
        && !local_player_name.trim().is_empty()
        && player
            .name
            .trim()
            .eq_ignore_ascii_case(local_player_name.trim())
    {
        return true;
    }
    let Some(identity) = local_identity else {
        return false;
    };
    if !identity.is_known() {
        return false;
    }
    let same_account = !player.primary_id.trim().is_empty()
        && !player.platform.trim().is_empty()
        && identity.primary_id.eq_ignore_ascii_case(&player.primary_id)
        && identity.platform.eq_ignore_ascii_case(&player.platform);
    same_account || player.name.eq_ignore_ascii_case(&identity.name)
}

fn team_color(team: u8) -> egui::Color32 {
    overlay_team_color(team)
}

fn team_label(team: u8) -> &'static str {
    match team {
        0 => "BLUE",
        1 => "ORANGE",
        _ => "UNKNOWN TEAM",
    }
}

fn boost_color(boost: u8) -> egui::Color32 {
    overlay_boost_color(boost)
}

pub(super) fn platform_icon(player: &PlayerInfo) -> egui::ImageSource<'static> {
    platform_icon_for(&player.platform, player.is_bot)
}

pub(super) fn platform_icon_for(platform: &str, is_bot: bool) -> egui::ImageSource<'static> {
    if is_bot {
        return egui::include_image!("../../assets/bot.png");
    }
    let normalized = crate::stats_api_parser::format_platform(platform);
    if normalized == "Steam" {
        egui::include_image!("../../assets/steam.png")
    } else if normalized == "Epic" {
        egui::include_image!("../../assets/epic.png")
    } else if normalized == "Xbox" {
        egui::include_image!("../../assets/xbox.png")
    } else if normalized == "PSN" {
        egui::include_image!("../../assets/ps.png")
    } else if normalized == "Switch" {
        egui::include_image!("../../assets/switch.png")
    } else {
        egui::include_image!("../../assets/bot.png")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> LocalPlayerIdentity {
        LocalPlayerIdentity {
            name: "CachedName".to_string(),
            primary_id: "Steam|123|0".to_string(),
            platform: "Steam".to_string(),
        }
    }

    fn player(name: &str, primary_id: &str, platform: &str) -> PlayerInfo {
        PlayerInfo {
            name: name.to_string(),
            primary_id: primary_id.to_string(),
            platform: platform.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn crown_only_compares_current_ratings_in_the_active_playlist() {
        let mut config = crate::state::Config {
            show_peak_rank: true,
            ..Default::default()
        };
        let one = preview_mmr(1200, "Champion I");
        let mut other = preview_mmr(1500, "Grand Champion I");
        let mut fallback = preview_mmr(1800, "Grand Champion III");
        fallback.playlists.remove(&11);
        let top = mmr_leader(
            &config,
            SessionMode::Twos,
            [&one, &other, &fallback].into_iter(),
        )
        .unwrap();
        assert!(!top.matches(Some(&one), &config));
        assert!(top.matches(Some(&other), &config));
        assert!(!top.matches(Some(&fallback), &config));
        assert!(mmr_leader(&config, SessionMode::Unknown, [&one, &other].into_iter()).is_none());
        other.peak_rating = Some(crate::mmr::MmrPeakRating {
            playlist_name: "Doubles".into(),
            tier_name: "Grand Champion II".into(),
            rating: 1600,
            season: None,
        });
        assert!(mmr_leader(&config, SessionMode::Twos, [&one, &other].into_iter()).is_none());
        config.show_peak_rank = false;
        config.show_mmr_crown = false;
        assert!(mmr_leader(&config, SessionMode::Twos, [&one, &other].into_iter()).is_none());
    }

    #[test]
    fn failed_rank_lookup_and_player_note_are_visible_in_both_lobby_layouts() {
        use crate::state::{Config, LobbyDisplayMode};
        use crate::ui::review_renderer::{ReviewRenderer, run_ui};

        let state = AppState::new();
        state
            .mmr
            .failed_lobby_lookups
            .store(Arc::new(HashMap::from([(
                "epic|456|0".into(),
                Instant::now() + std::time::Duration::from_secs(120),
            )])));
        let local = PlayerInfo {
            is_local: true,
            mmr: Some(preview_mmr(944, "Unranked")),
            ..player("Local player", "Steam|123|0", "Steam")
        };
        let opponent = PlayerInfo {
            team: 1,
            ..player("Opponent", "Epic|456|0", "Epic")
        };
        let teammate = PlayerInfo {
            mmr: Some(preview_mmr(1480, "Grand Champion I Div IV")),
            ..player("Teammate", "Epic|789|0", "Epic")
        };
        let history = HashMap::from([(
            "epic:epic|456|0".into(),
            crate::history::PlayerHistorySummary {
                note: "Watch the kickoff".into(),
                games_against: 1,
                ..Default::default()
            },
        )]);
        let players = [local, teammate, opponent];
        for (mode, filename) in [
            (LobbyDisplayMode::Compact, "rank-failure-compact.png"),
            (LobbyDisplayMode::Expanded, "rank-failure-expanded.png"),
        ] {
            let config = Config {
                show_lobby_ranks: true,
                lobby_display_mode: mode,
                history_enabled: true,
                lobby_notes_enabled: true,
                ..Default::default()
            };
            let ctx = egui::Context::default();
            egui_extras::install_image_loaders(&ctx);
            let size = [420.0, 290.0];
            let mut renderer = ReviewRenderer::default();
            let frame = || {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                    ..Default::default()
                };
                run_ui(&ctx, input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        draw_lobby_panel(
                            ui,
                            &players,
                            &config,
                            true,
                            None,
                            None,
                            &state.mmr,
                            SessionMode::Twos,
                            Some(&history),
                            Some(1.0),
                        );
                    });
                })
            };
            renderer.capture(&ctx, &frame(), size, None);
            let output = frame();
            let path = std::env::var_os("RL_DASHBOARD_REVIEW_DIR")
                .map(|dir| std::path::PathBuf::from(dir).join(filename));
            renderer.capture(&ctx, &output, size, path.as_deref());
            let division = match mode {
                LobbyDisplayMode::Compact => "IV",
                LobbyDisplayMode::Expanded => "Grand Champion I Div IV",
            };
            for expected in [
                RANK_LOOKUP_FAILED,
                "MMR 944",
                division,
                "Note · Watch the kickoff",
            ] {
                assert!(output.shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == expected)
                }), "missing lobby label in {filename}: {expected}");
            }
        }
    }

    #[test]
    fn local_flag_marks_lobby_player_local() {
        let player = PlayerInfo {
            is_local: true,
            ..player("Someone", "Epic|2|0", "Epic")
        };

        assert!(is_local_lobby_player(&player, None, None, 2));
    }

    #[test]
    fn cached_identity_marks_matching_account_local() {
        let identity = identity();
        let player = player("Renamed", "steam|123|0", "steam");

        assert!(is_local_lobby_player(&player, Some(&identity), None, 2));
    }

    #[test]
    fn cached_identity_falls_back_to_matching_name() {
        let identity = identity();
        let player = player("cachedname", "Unknown|0|0", "Unknown");

        assert!(is_local_lobby_player(&player, Some(&identity), None, 2));
    }

    #[test]
    fn local_player_name_marks_lobby_player_local_without_cached_identity() {
        let player = player("cachedname", "Steam|123|0", "Steam");

        assert!(is_local_lobby_player(
            &player,
            Some(&LocalPlayerIdentity::default()),
            Some("CachedName"),
            2
        ));
    }

    #[test]
    fn cached_identity_does_not_mark_different_account_local() {
        let identity = identity();
        let player = player("Opponent", "Steam|999|0", "Steam");

        assert!(!is_local_lobby_player(&player, Some(&identity), None, 2));
    }

    #[test]
    fn single_player_lobby_marks_player_local() {
        let p = player("Player", "Unknown|0|0", "Unknown");
        assert!(is_local_lobby_player(&p, None, None, 1));

        let bot = PlayerInfo {
            is_bot: true,
            ..player("Bot", "Unknown|0|0", "Unknown")
        };
        assert!(!is_local_lobby_player(&bot, None, None, 1));
    }

    #[test]
    fn platform_name_color_gives_steam_silver_not_default_gray() {
        assert_eq!(
            platform_name_color("Steam"),
            egui::Color32::from_rgb(245, 247, 250)
        );
        assert_eq!(
            platform_name_color("Unknown"),
            egui::Color32::from_gray(150)
        );
    }

    #[test]
    fn best_rank_extracts_local_cached_mmr_for_badge() {
        let mut playlists = HashMap::new();
        playlists.insert(
            11,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating: 1234,
                matches: Some(20),
                tier_name: "Champion II".to_string(),
            },
        );
        let mmr = MmrSnapshot {
            playlists,
            peak_rating: None,
            last_updated: None,
            ..Default::default()
        };
        let player = PlayerInfo {
            name: "CachedName".to_string(),
            is_local: true,
            ..Default::default()
        };

        assert_eq!(compact_player_text(&player), "CachedName");
        assert_eq!(
            best_rank(Some(&mmr)),
            Some(("Champion II".to_string(), 1234))
        );
    }

    #[test]
    fn preview_uses_cached_local_identity_and_mmr() {
        let state = AppState::new();
        state.update_local_player_identity(identity());
        let mut playlists = HashMap::new();
        playlists.insert(
            11,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating: 1420,
                matches: Some(40),
                tier_name: "Grand Champion I".to_string(),
            },
        );
        state
            .mmr
            .local_mmr
            .store(Arc::new(crate::state::LocalMmrState {
                current: Some(MmrSnapshot {
                    playlists,
                    peak_rating: None,
                    last_updated: None,
                    ..Default::default()
                }),
                ..Default::default()
            }));

        let preview = preview_lobby_players(&state);
        let local = preview.iter().find(|player| player.is_local).unwrap();

        assert_eq!(local.name, "CachedName");
        assert_eq!(local.primary_id, "Steam|123|0");
        assert_eq!(local.platform, "Steam");
        assert_eq!(
            best_rank(local.mmr.as_ref()),
            Some(("Grand Champion I".to_string(), 1420))
        );
    }

    #[test]
    fn preview_uses_session_local_team() {
        let state = AppState::new();
        let mut session = (**state.game.session.load()).clone();
        session.local_team = Some(1);
        state.game.session.store(Arc::new(session));

        let preview = preview_lobby_players(&state);
        let local = preview.iter().find(|player| player.is_local).unwrap();
        let opponent = preview.iter().find(|player| !player.is_local).unwrap();

        assert_eq!(local.team, 1);
        assert_eq!(opponent.team, 0);
    }

    #[test]
    fn rank_icon_maps_current_rank_names() {
        assert!(rank_icon("Champion III Div IV").is_some());
        assert!(rank_icon("Champion II").is_some());
        assert!(rank_icon("Grand Champion III").is_some());
        assert!(rank_icon("Supersonic Legend").is_some());
        assert!(rank_icon("Prospect I").is_none());
    }

    #[test]
    fn unranked_mmr_badge_labels_rating_as_mmr() {
        assert_eq!(mmr_badge_rating_text("Unranked", 944), "MMR 944");
        assert_eq!(mmr_badge_rating_text("Diamond II", 944), "944");
    }

    #[test]
    fn test_select_lobby_playlist_modes_and_fallbacks() {
        let mut playlists = HashMap::new();
        // 1v1
        playlists.insert(
            10,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Duel 1v1".to_string(),
                rating: 800,
                matches: Some(10),
                tier_name: "Gold III".to_string(),
            },
        );
        // 2v2
        playlists.insert(
            11,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating: 1200,
                matches: Some(15),
                tier_name: "Diamond II".to_string(),
            },
        );
        // Hoops
        playlists.insert(
            27,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Hoops".to_string(),
                rating: 950,
                matches: Some(20),
                tier_name: "Platinum III".to_string(),
            },
        );
        // Dropshot
        playlists.insert(
            29,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Ranked Dropshot".to_string(),
                rating: 875,
                matches: Some(8),
                tier_name: "Platinum I".to_string(),
            },
        );
        // Casual (ID 0) with a higher rating
        playlists.insert(
            0,
            crate::mmr::MmrPlaylistSnapshot {
                name: "Un-Ranked".to_string(),
                rating: 2000,
                matches: Some(50),
                tier_name: "Unranked".to_string(),
            },
        );

        let mmr = MmrSnapshot {
            playlists,
            peak_rating: None,
            last_updated: None,
            ..Default::default()
        };

        // 1. Should select 1v1 for 2 total players.
        let pl_1v1 = select_lobby_playlist(Some(&mmr), SessionMode::Unknown, 2).unwrap();
        assert_eq!(pl_1v1.name, "Ranked Duel 1v1");
        assert_eq!(pl_1v1.rating, 800);

        // 2. Should select 2v2 for 4 total players, including bot exhibitions.
        let pl_2v2 = select_lobby_playlist(Some(&mmr), SessionMode::Unknown, 4).unwrap();
        assert_eq!(pl_2v2.name, "Ranked Doubles 2v2");
        assert_eq!(pl_2v2.rating, 1200);

        // 3. Should select Hoops from inferred map mode even though 4 humans would normally mean 2v2.
        let pl_hoops = select_lobby_playlist(Some(&mmr), SessionMode::Hoops, 4).unwrap();
        assert_eq!(pl_hoops.name, "Ranked Hoops");
        assert_eq!(pl_hoops.rating, 950);

        // 4. Should select Dropshot from inferred map mode.
        let pl_dropshot = select_lobby_playlist(Some(&mmr), SessionMode::Dropshot, 6).unwrap();
        assert_eq!(pl_dropshot.name, "Ranked Dropshot");
        assert_eq!(pl_dropshot.rating, 875);

        // 5. Should fallback to best playlist (2v2 with 1200 rating) for 3v3 (player_count >= 5) because 3v3 is missing
        // (Even though Casual playlist 0 has a higher rating of 2000, it must be ignored as a fallback for lobby badges)
        let pl_fallback = select_lobby_playlist(Some(&mmr), SessionMode::Unknown, 6).unwrap();
        assert_eq!(pl_fallback.name, "Ranked Doubles 2v2");
        assert_eq!(pl_fallback.rating, 1200);

        // 6. One total player is not enough to infer a current match playlist.
        let pl_single_player = select_lobby_playlist(Some(&mmr), SessionMode::Unknown, 1).unwrap();
        assert_eq!(pl_single_player.name, "Ranked Doubles 2v2");
        assert_eq!(pl_single_player.rating, 1200);
    }

    #[test]
    fn peak_rank_uses_tracker_peak_and_labels_current_fallback() {
        let mut mmr = MmrSnapshot::default();
        for (id, rank, rating) in [
            (0, "Unranked", 2200),
            (10, "Diamond III", 950),
            (11, "Champion II", 900),
            (13, "Champion II", 920),
            (27, "Platinum III", 1400),
        ] {
            mmr.playlists.insert(
                id,
                crate::mmr::MmrPlaylistSnapshot {
                    name: format!("Playlist {id}"),
                    rating,
                    matches: Some(10),
                    tier_name: rank.to_string(),
                },
            );
        }

        let current_mode = select_display_rank(Some(&mmr), SessionMode::Hoops, 4, false).unwrap();
        assert_eq!(current_mode.rating, 1400);

        mmr.peak_rating = Some(crate::mmr::MmrPeakRating {
            playlist_name: "Ranked Standard 3v3".to_string(),
            rating: 1642,
            tier_name: "Champion III".to_string(),
            season: Some("Season 14".to_string()),
        });
        let peak = select_display_rank(Some(&mmr), SessionMode::Hoops, 4, true).unwrap();
        assert_eq!(peak.tier_name, "Champion III");
        assert_eq!(peak.rating, 1642);
        assert_eq!(peak.playlist_name, "Ranked Standard 3v3");
        assert!(peak.is_peak);
        assert!(peak.tooltip().contains("Season 14"));

        mmr.peak_rating = None;
        let fallback = select_display_rank(Some(&mmr), SessionMode::Hoops, 4, true).unwrap();
        assert_eq!(fallback.rating, 1400);
        assert!(!fallback.is_peak);
        assert!(fallback.tooltip().starts_with("Current rating"));
    }
}
