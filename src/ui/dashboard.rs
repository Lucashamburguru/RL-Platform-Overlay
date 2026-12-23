use crate::history::{PlayerHistorySummary, player_key};
use crate::mmr::TrackerSnapshot;
use crate::session::SessionMode;
use crate::state::{AppState, Config, DashboardPlayerLayout, LocalPlayerIdentity, PlayerInfo};
use eframe::egui;
use std::borrow::Borrow;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::common::contains_ignore_ascii_case;
use super::lobby_overlay::preview_lobby_players;
use super::monitor;

// These snapshots belong only to the local replay viewer. They never enter
// the live parser, player history, rank requests or session counters.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ReplayPlayer {
    pub name: Arc<str>,
    pub team: u8,
    pub score: u32,
    pub goals: u32,
    pub assists: u32,
    pub saves: u32,
    pub shots: u32,
    pub damage: Option<u32>,
    pub boost: Option<u8>,
}

#[derive(Default, PartialEq)]
pub(super) struct ReplayBoard {
    pub blade_ball: bool,
    pub scores: [u32; 2],
    pub seconds: Option<u32>,
    pub overtime: bool,
    pub players: Vec<ReplayPlayer>,
}

#[derive(Clone)]
pub(super) struct ReplayFeed {
    pub board: Arc<ReplayBoard>,
    pub elapsed: u32,
    pub playing: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DashboardViewportState {
    placement: Option<monitor::MonitorPlacement>,
    pending_fullscreen_restore: Option<monitor::MonitorPlacement>,
}

#[derive(Clone, Debug, PartialEq)]
struct DashboardPlayerRow {
    key: String,
    primary_id: String,
    tracker_url: Option<String>,
    name: String,
    platform: String,
    team: u8,
    is_local: bool,
    is_bot: bool,
    boost: u8,
    boost_known: bool,
    score: u32,
    goals: u32,
    assists: u32,
    saves: u32,
    shots: u32,
    damage: Option<u32>,
    touches: u32,
    car_touches: u32,
    demos: u32,
    boost_available: bool,
    rank_label: String,
    rank_lookup_failed: bool,
    crowned: bool,
    mmr: Option<i32>,
    matches_played: Option<i32>,
    rank_note: Option<String>,
    history_summary: Option<PlayerHistorySummary>,
    rank_snapshot: Option<TrackerSnapshot>,
    active_playlist: Option<i32>,
}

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
                    super::settings::replay_viewer::stop_dashboard(ctx);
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

pub(super) fn damage_total(values: impl Iterator<Item = Option<u32>>) -> Option<u32> {
    let mut values = values.peekable();
    values.peek()?;
    values.try_fold(0u32, |sum, n| sum.checked_add(n?))
}

fn render_replay_dashboard(ui: &mut egui::Ui, feed: &ReplayFeed, config: &Config) {
    let board = &feed.board;
    let clock = |s: u32| format!("{}:{:02}", s / 60, s % 60);
    ui.spacing_mut().item_spacing = egui::vec2(12., 10.);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("REPLAY")
                .strong()
                .size(19.)
                .color(egui::Color32::from_rgb(100, 225, 198)),
        );
        stat_pill(
            ui,
            if feed.playing { "PLAYING" } else { "PAUSED" },
            clock(feed.elapsed),
        );
        ui.separator();
        if board.blade_ball {
            ui.strong("Blade Ball");
        } else {
            ui.label(
                egui::RichText::new(format!("Blue   {}", board.scores[0]))
                    .strong()
                    .size(24.)
                    .color(team_color(0)),
            );
        }
        stat_pill(
            ui,
            if board.overtime { "OT" } else { "CLOCK" },
            board.seconds.map_or_else(|| "--:--".into(), clock),
        );
        if !board.blade_ball {
            ui.label(
                egui::RichText::new(format!("{}   Orange", board.scores[1]))
                    .strong()
                    .size(24.)
                    .color(team_color(1)),
            );
        }
        if ui
            .button(if config.dashboard_enabled {
                "Return to live"
            } else {
                "Close stats"
            })
            .clicked()
        {
            super::settings::replay_viewer::stop_dashboard(ui.ctx());
        }
    });
    ui.separator();
    if board.players.is_empty() {
        ui.weak("Waiting for recorded player stats at this point in the replay.");
        return;
    }
    let damage = board.players.iter().any(|p| p.damage.is_some());
    egui::ScrollArea::vertical()
        .id_salt("replay_scores")
        .show(ui, |ui| {
            let columns = if board.blade_ball { 1 } else { 5 };
            let sides: &[u8] = if board.blade_ball { &[0] } else { &[0, 1] };
            for &side in sides {
                let team: Vec<_> = board
                    .players
                    .iter()
                    .filter(|p| board.blade_ball || p.team == side)
                    .collect();
                let frame = egui::Frame::default()
                    .fill(egui::Color32::from_rgb(17, 20, 27))
                    .stroke(egui::Stroke::new(1., team_color(side).gamma_multiply(0.45)))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(14));
                fixed_width_frame(ui, frame, ui.available_width(), |ui, width| {
                    ui.label(
                        egui::RichText::new(if board.blade_ball {
                            "Players"
                        } else {
                            team_label(side)
                        })
                        .strong()
                        .size(18.)
                        .color(team_color(side)),
                    );
                    if let Some(total) = damage_total(team.iter().map(|p| p.damage)) {
                        ui.label(format!("Damage  {total}"));
                    }
                    let boost_space = if config.dashboard_show_boost {
                        140.
                    } else {
                        0.
                    };
                    let stat_width = ((width - boost_space) * 0.12).clamp(52., 155.);
                    let column_count = (columns + usize::from(damage)) as f32;
                    let name_width =
                        (width - column_count * (stat_width + 14.) - boost_space).max(120.);
                    egui::Grid::new(("replay_players", side))
                        .striped(true)
                        .spacing(egui::vec2(14., 8.))
                        .show(ui, |ui| {
                            table_header(ui, "Player", name_width);
                            for label in ["Score", "Goals", "Assists", "Saves", "Shots"]
                                .into_iter()
                                .take(columns)
                                .chain(damage.then_some("Damage"))
                            {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(stat_width, 20.),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_min_width(stat_width);
                                        ui.label(
                                            egui::RichText::new(label)
                                                .size(12.)
                                                .strong()
                                                .color(egui::Color32::from_gray(170)),
                                        );
                                    },
                                );
                            }
                            if config.dashboard_show_boost {
                                table_header(ui, "Boost", 120.);
                            }
                            ui.end_row();
                            for p in team {
                                ui.allocate_ui_with_layout(
                                    egui::vec2(name_width, 24.),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.set_width(name_width);
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(p.name.as_ref())
                                                    .size(16.)
                                                    .color(egui::Color32::from_gray(224)),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(p.name.as_ref());
                                    },
                                );
                                for value in [p.score, p.goals, p.assists, p.saves, p.shots]
                                    .into_iter()
                                    .take(columns)
                                {
                                    number_cell(ui, value, stat_width);
                                }
                                if damage {
                                    if let Some(value) = p.damage {
                                        number_cell(ui, value, stat_width);
                                    } else {
                                        table_header(ui, "—", stat_width);
                                    }
                                }
                                if config.dashboard_show_boost {
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(120., 24.),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| render_boost(ui, p.boost),
                                    );
                                }
                                ui.end_row();
                            }
                        });
                });
            }
            if config.dashboard_show_team_comparison && !board.blade_ball {
                ui.label(egui::RichText::new("Team totals for players on the scoreboard").strong());
                ui.columns(4, |columns| {
                    let mut totals = [[0u32; 4]; 2];
                    for p in &board.players {
                        let team = &mut totals[p.team as usize];
                        for (sum, value) in
                            team.iter_mut().zip([p.score, p.assists, p.saves, p.shots])
                        {
                            *sum = sum.saturating_add(value);
                        }
                    }
                    for (index, label) in ["Score", "Assists", "Saves", "Shots"].iter().enumerate()
                    {
                        let col = &mut columns[index];
                        comparison_tile(
                            col,
                            label,
                            totals[0][index],
                            totals[1][index],
                            col.available_width(),
                        );
                    }
                });
            }
        });
}

pub(crate) fn render_dashboard(ui: &mut egui::Ui, state: &Arc<AppState>, config: &Config) {
    ui.spacing_mut().item_spacing = egui::vec2(14.0, 12.0);
    ui.set_min_size(ui.available_size());

    let players = state.game.players.load();
    let dashboard_snapshot = state.game.dashboard_match_snapshot.load();
    let session = state.game.session.load();
    let local_identity = state.game.local_player_identity.load();
    let local_player_name = state.game.local_player_name.load();
    let local_mmr = state.mmr.local_mmr.load();
    let failed_rank_lookups = state.mmr.failed_lobby_lookups.load();
    let history = state.history.player_summaries.load();
    let is_connected = state.flags.is_connected.load(Ordering::SeqCst);
    let snapshot_active =
        !dashboard_snapshot.match_guid.is_empty() && !dashboard_snapshot.players.is_empty();
    let dashboard_session = if snapshot_active {
        dashboard_snapshot.session.as_ref()
    } else {
        &**session
    };
    let local_team = if snapshot_active {
        dashboard_snapshot.local_team
    } else {
        dashboard_session.local_team
    }
    .or_else(|| {
        let team = state.game.local_team.load(Ordering::SeqCst);
        crate::state::standard_team(team)
    });
    let dashboard_players = if snapshot_active {
        dashboard_snapshot.players.as_ref()
    } else {
        &**players
    };
    let rows = build_dashboard_rows(
        dashboard_players.values(),
        DashboardRowsContext {
            config,
            mode: dashboard_session.active_mode,
            local_team,
            is_replay: dashboard_session.is_watching_replay,
            local_identity: Some(&local_identity),
            local_player_name: Some(local_player_name.as_str()),
            local_mmr: local_mmr.current.as_ref(),
            local_rank_lookup_failed: !local_mmr.error.is_empty(),
            failed_rank_lookups: Some(&failed_rank_lookups),
            history_summaries: &history,
        },
    );
    let team_bumps = if config.debounce_touch_counters && config.estimate_teammate_bumps {
        if snapshot_active {
            dashboard_snapshot.team_bumps
        } else {
            state
                .game
                .teammate_bump_estimator
                .lock()
                .map(|estimator| estimator.team_bumps)
                .unwrap_or([0, 0])
        }
    } else {
        [0, 0]
    };

    render_top_band(ui, is_connected, dashboard_session, rows.len());
    ui.add_space(10.0);

    let available = ui.available_size();
    let optional_side_sections =
        config.dashboard_show_event_feed as u8 + config.dashboard_show_replay_upload as u8;
    let target_side_width = match (available.x >= 1500.0, optional_side_sections) {
        (true, 0) => 310.0,
        (true, 1) => 335.0,
        (true, _) => 360.0,
        (false, 0) => 280.0,
        (false, 1) => 295.0,
        (false, _) => 310.0,
    };
    let side_width = f32::min(target_side_width, available.x * 0.28);
    let gap = 14.0;
    let main_width = (available.x - side_width - gap).max(620.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(main_width, available.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("dashboard_players")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        render_team_columns(
                            ui,
                            state,
                            config,
                            &rows,
                            team_bumps,
                            dashboard_session,
                        );
                    });
            },
        );
        ui.add_space(gap);
        ui.allocate_ui_with_layout(
            egui::vec2(side_width, available.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                render_side_rail(
                    ui,
                    SideRailContext {
                        config,
                        identity: &local_identity,
                        local_mmr: local_mmr.as_ref(),
                        history: &history,
                        state,
                        rows: &rows,
                        session: dashboard_session,
                    },
                );
            },
        );
    });
}

fn player_details_id() -> egui::Id {
    egui::Id::new("dashboard_player_details")
}

fn player_details_open(ctx: &egui::Context, row: &DashboardPlayerRow) -> bool {
    ctx.data(|d| d.get_temp::<String>(player_details_id()))
        .is_some_and(|key| key == row.key)
}

fn render_player_details(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    if !player_details_open(ui.ctx(), row) {
        return;
    }
    ui.push_id((&row.key, "details"), |ui| {
        egui::Frame::default()
            .fill(egui::Color32::from_rgb(20, 26, 34))
            .stroke(egui::Stroke::new(
                1.0_f32,
                team_color(row.team).gamma_multiply(0.4),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::same(14))
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 28.0).max(180.0));
                ui.weak("Player details");
                ui.heading(&row.name);
                ui.horizontal_wrapped(|ui| {
                    ui.label(crate::stats_api_parser::format_platform(&row.platform));
                    ui.separator();
                    ui.colored_label(
                        team_color(row.team),
                        match row.team {
                            0 => "Blue",
                            1 => "Orange",
                            _ => "Unknown team",
                        },
                    );
                    if row.is_local {
                        ui.strong("YOU");
                    }
                });
                ui.add_space(6.0);
                render_player_ranks(ui, row);
                ui.add_space(10.0);
                if let Some(history) = &row.history_summary {
                    ui.strong(format!("{} encounters", history.total_games()));
                    for (label, games, wins, losses) in [
                        (
                            "Together",
                            history.games_with,
                            history.wins_with,
                            history.losses_with,
                        ),
                        (
                            "Against",
                            history.games_against,
                            history.wins_against,
                            history.losses_against,
                        ),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("{label}: {games} games"));
                            let total = u64::from(wins) + u64::from(losses);
                            if let Some(percent) =
                                (u64::from(wins) * 100 + total / 2).checked_div(total)
                            {
                                let color = if wins > losses {
                                    super::common::overlay_success_color()
                                } else if wins < losses {
                                    super::common::overlay_danger_color()
                                } else {
                                    super::common::overlay_text_color()
                                };
                                ui.colored_label(
                                    color,
                                    format!("{percent}% · {wins} wins / {losses} losses"),
                                );
                            } else {
                                ui.weak("No results recorded");
                            }
                        });
                    }
                    let last_seen = jiff::Timestamp::from_millisecond(history.last_seen_unix_ms)
                        .map(|date| {
                            date.to_zoned(jiff::tz::TimeZone::system())
                                .strftime("%Y-%m-%d %H:%M")
                                .to_string()
                        })
                        .unwrap_or_else(|_| "—".into());
                    ui.weak(format!("Last seen {last_seen}"));
                } else if !row.is_local {
                    ui.weak("No encounter history recorded.");
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(url) = &row.tracker_url {
                        ui.hyperlink_to("Open Tracker profile ↗", url);
                    } else {
                        ui.weak("Tracker profile unavailable for this account.");
                    }
                    if ui.button("Copy name").clicked() {
                        ui.ctx().copy_text(row.name.clone());
                    }
                });
                if !row.primary_id.is_empty() {
                    ui.collapsing("Account", |ui| {
                        ui.label(&row.primary_id);
                    });
                }
            });
    });
}

fn render_player_ranks(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    ui.strong("Ranks by mode");
    if row.rank_lookup_failed {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            super::lobby_overlay::RANK_LOOKUP_FAILED,
        );
    }
    let Some(snapshot) = &row.rank_snapshot else {
        if !row.rank_lookup_failed {
            ui.weak("Rank data is not available yet.");
        }
        return;
    };
    if let Some(season) = snapshot.current_season {
        ui.weak(format!("Season {season}"));
    }
    let mut playlists: Vec<_> = snapshot.playlists.iter().collect();
    playlists.sort_by_key(|(id, playlist)| (playlist_sort_priority(**id, &playlist.name), **id));
    if playlists.is_empty() {
        ui.weak("No playlist ranks available.");
    } else {
        egui::Grid::new("player_playlist_ranks")
            .num_columns(4)
            .spacing([24.0, 7.0])
            .striped(true)
            .show(ui, |ui| {
                for heading in ["Mode", "Rank", "MMR", "Matches"] {
                    ui.weak(heading);
                }
                ui.end_row();
                for (id, playlist) in playlists {
                    let active = row.active_playlist == Some(*id);
                    let color = if active {
                        egui::Color32::from_rgb(110, 195, 245)
                    } else {
                        super::common::overlay_text_color()
                    };
                    let mode = compact_playlist_name(&playlist.name);
                    for text in [
                        if active {
                            format!("{mode} · Current")
                        } else {
                            mode
                        },
                        clean_rank_label(&playlist.tier_name),
                        playlist.rating.to_string(),
                        playlist
                            .matches
                            .map_or_else(|| "—".into(), |n| n.to_string()),
                    ] {
                        ui.label(egui::RichText::new(text).color(color));
                    }
                    ui.end_row();
                }
            });
    }
    if let Some(peak) = &snapshot.peak_rating {
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(egui::Color32::from_rgb(235, 195, 110), "Recorded peak");
            ui.strong(format!(
                "{} · {} MMR",
                clean_rank_label(&peak.tier_name),
                peak.rating
            ));
            ui.label(compact_playlist_name(&peak.playlist_name));
            if let Some(season) = &peak.season {
                ui.weak(season);
            }
        });
    }
}

const SCOREBOARD_TEAM_NAME_MAX_CHARS: usize = 16;

fn compact_scoreboard_team_name(name: &str) -> std::borrow::Cow<'_, str> {
    if name.chars().count() <= SCOREBOARD_TEAM_NAME_MAX_CHARS {
        return std::borrow::Cow::Borrowed(name);
    }

    let mut compact = String::new();
    compact.extend(name.chars().take(SCOREBOARD_TEAM_NAME_MAX_CHARS - 1));
    compact.push('…');
    std::borrow::Cow::Owned(compact)
}

fn render_scoreboard_team_badge(
    ui: &mut egui::Ui,
    name: &str,
    fill: egui::Color32,
) -> egui::Response {
    let compact_name = compact_scoreboard_team_name(name);
    egui::Frame::default()
        .fill(fill)
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(16, 9))
        .show(ui, |ui| {
            ui.add(egui::Label::new(
                egui::RichText::new(compact_name.as_ref())
                    .strong()
                    .size(15.0)
                    .color(egui::Color32::WHITE),
            ))
            .on_hover_text(name);
        })
        .response
}

fn render_scoreboard_hud(ui: &mut egui::Ui, session: &crate::session::SessionState) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);

        let _ = render_scoreboard_team_badge(
            ui,
            session.team_name(0),
            egui::Color32::from_rgb(0, 110, 220),
        );

        // Blue Score Badge
        let blue_score_frame = egui::Frame::default()
            .fill(egui::Color32::from_rgb(18, 36, 68))
            .stroke(egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgb(0, 110, 220),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(18, 8));
        blue_score_frame.show(ui, |ui| {
            ui.label(
                egui::RichText::new(session.blue_score.to_string())
                    .strong()
                    .size(20.0)
                    .color(egui::Color32::from_rgb(230, 240, 255)),
            );
        });

        // VS divider
        ui.label(
            egui::RichText::new("VS")
                .strong()
                .size(15.0)
                .color(egui::Color32::from_gray(160)),
        );

        // Orange Score Badge
        let orange_score_frame = egui::Frame::default()
            .fill(egui::Color32::from_rgb(68, 36, 18))
            .stroke(egui::Stroke::new(
                1.0_f32,
                egui::Color32::from_rgb(220, 100, 10),
            ))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(18, 8));
        orange_score_frame.show(ui, |ui| {
            ui.label(
                egui::RichText::new(session.orange_score.to_string())
                    .strong()
                    .size(20.0)
                    .color(egui::Color32::from_rgb(255, 240, 230)),
            );
        });

        let _ = render_scoreboard_team_badge(
            ui,
            session.team_name(1),
            egui::Color32::from_rgb(220, 100, 10),
        );
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DashboardTopBandLayout {
    Wide,
    Medium,
    Compact,
}

fn dashboard_top_band_layout(width: f32) -> DashboardTopBandLayout {
    if width >= 1650.0 {
        DashboardTopBandLayout::Wide
    } else if width >= 1250.0 {
        DashboardTopBandLayout::Medium
    } else {
        DashboardTopBandLayout::Compact
    }
}

fn render_dashboard_identity(
    ui: &mut egui::Ui,
    is_connected: bool,
    session: &crate::session::SessionState,
) {
    let connection = if is_connected {
        ("CONNECTED", egui::Color32::from_rgb(105, 220, 135))
    } else {
        ("WAITING", egui::Color32::from_rgb(225, 190, 90))
    };
    ui.vertical(|ui| {
        ui.label(
            egui::RichText::new("RL Dashboard")
                .strong()
                .size(22.0)
                .color(egui::Color32::from_rgb(238, 241, 248)),
        );
        ui.label(
            egui::RichText::new(connection.0)
                .strong()
                .size(13.0)
                .color(connection.1),
        );
    });
    ui.separator();
    ui.label(
        egui::RichText::new(session.active_mode.label())
            .size(24.0)
            .color(egui::Color32::from_rgb(230, 232, 238)),
    );
}

fn render_status_pills_left_to_right(
    ui: &mut egui::Ui,
    session: &crate::session::SessionState,
    player_count: usize,
) {
    stat_pill(ui, "PLAYERS", player_count.to_string());
    stat_pill(
        ui,
        "SESSION",
        format!(
            "{}W {}L | {}% | {}",
            session.wins,
            session.losses,
            win_rate(session.wins, session.losses),
            streak_label(session.streak)
        ),
    );
    stat_pill(ui, "CLOCK", clock_label(session));
    if !session.active_match_id.is_empty() {
        stat_pill(ui, "MATCH", short_match_id(&session.active_match_id));
    }
}

fn render_status_pills_right_to_left(
    ui: &mut egui::Ui,
    session: &crate::session::SessionState,
    player_count: usize,
) {
    if !session.active_match_id.is_empty() {
        stat_pill(ui, "MATCH", short_match_id(&session.active_match_id));
    }
    stat_pill(ui, "CLOCK", clock_label(session));
    stat_pill(
        ui,
        "SESSION",
        format!(
            "{}W {}L | {}% | {}",
            session.wins,
            session.losses,
            win_rate(session.wins, session.losses),
            streak_label(session.streak)
        ),
    );
    stat_pill(ui, "PLAYERS", player_count.to_string());
}

fn render_top_band(
    ui: &mut egui::Ui,
    is_connected: bool,
    session: &crate::session::SessionState,
    player_count: usize,
) {
    let target_width = ui.available_width();
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(18, 22, 29))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(55, 64, 78),
        ))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(18, 14));

    frame.show(ui, |ui| {
        let inner_width = (target_width - 36.0).max(0.0);
        ui.set_min_width(inner_width);
        ui.set_max_width(inner_width);
        match dashboard_top_band_layout(inner_width) {
            DashboardTopBandLayout::Wide => {
                ui.horizontal(|ui| {
                    render_dashboard_identity(ui, is_connected, session);
                    ui.separator();
                    ui.add_space(4.0);
                    render_scoreboard_hud(ui, session);
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        render_status_pills_right_to_left(ui, session, player_count);
                    });
                });
            }
            DashboardTopBandLayout::Medium => {
                ui.horizontal(|ui| {
                    render_dashboard_identity(ui, is_connected, session);
                    ui.separator();
                    ui.add_space(4.0);
                    render_scoreboard_hud(ui, session);
                });
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    render_status_pills_left_to_right(ui, session, player_count);
                });
            }
            DashboardTopBandLayout::Compact => {
                ui.horizontal(|ui| render_dashboard_identity(ui, is_connected, session));
                ui.add_space(8.0);
                ui.horizontal(|ui| render_scoreboard_hud(ui, session));
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    render_status_pills_left_to_right(ui, session, player_count);
                });
            }
        }
    });
}

fn stat_pill(ui: &mut egui::Ui, label: &str, value: impl Into<String>) {
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(27, 31, 39))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(55, 62, 76),
        ))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 7));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(label)
                    .size(10.0)
                    .strong()
                    .color(egui::Color32::from_gray(145)),
            );
            ui.label(
                egui::RichText::new(value.into())
                    .size(14.0)
                    .color(egui::Color32::from_rgb(228, 231, 238)),
            );
        });
    });
}

fn render_team_columns(
    ui: &mut egui::Ui,
    state: &Arc<AppState>,
    config: &Config,
    rows: &[DashboardPlayerRow],
    team_bumps: [u32; 2],
    session: &crate::session::SessionState,
) {
    if rows.is_empty() {
        render_empty_state(ui, state, config);
        return;
    }

    if ui
        .ctx()
        .data(|d| d.get_temp::<String>(player_details_id()))
        .is_some_and(|key| !rows.iter().any(|row| row.key == key))
    {
        ui.ctx()
            .data_mut(|d| d.remove::<String>(player_details_id()));
    }

    ui.set_min_size(ui.available_size());
    let section_width = ui.available_width();
    render_team_panel(ui, session.team_name(0), 0, rows, config, section_width);
    ui.add_space(14.0);
    render_team_panel(ui, session.team_name(1), 1, rows, config, section_width);

    let unknown: Vec<_> = rows
        .iter()
        .filter(|row| row.team != 0 && row.team != 1)
        .collect();
    if !unknown.is_empty() {
        ui.add_space(14.0);
        render_player_table(ui, "Unknown Team", unknown, config, section_width);
    }

    if config.dashboard_show_team_comparison {
        ui.add_space(14.0);
        render_team_comparison(ui, rows, section_width, team_bumps, config);
    }
}

fn render_team_panel(
    ui: &mut egui::Ui,
    title: &str,
    team: u8,
    rows: &[DashboardPlayerRow],
    config: &Config,
    section_width: f32,
) {
    let team_rows: Vec<_> = rows.iter().filter(|row| row.team == team).collect();
    render_player_table(ui, title, team_rows, config, section_width);
}

fn frame_content_width(frame: &egui::Frame, outer_width: f32) -> f32 {
    let horizontal_margin = frame.inner_margin.sum().x + frame.outer_margin.sum().x;
    let horizontal_stroke = frame.stroke.width * 2.0;
    (outer_width - horizontal_margin - horizontal_stroke).max(0.0)
}

fn fixed_width_frame<R>(
    ui: &mut egui::Ui,
    frame: egui::Frame,
    outer_width: f32,
    add_contents: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> egui::InnerResponse<R> {
    let inner_width = frame_content_width(&frame, outer_width);
    frame.show(ui, |ui| {
        ui.set_min_width(inner_width);
        ui.set_max_width(inner_width);
        add_contents(ui, inner_width)
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TeamComparison {
    players: u32,
    score: u32,
    goals: u32,
    assists: u32,
    saves: u32,
    shots: u32,
    touches: u32,
    car_touches: u32,
    demos: u32,
    mmr_total: i32,
    ranked_players: u32,
}

fn render_team_comparison(
    ui: &mut egui::Ui,
    rows: &[DashboardPlayerRow],
    target_width: f32,
    team_bumps: [u32; 2],
    config: &Config,
) {
    let blue = team_comparison(rows, 0);
    let orange = team_comparison(rows, 1);
    let total_touches = blue.touches + orange.touches;
    let blue_possession = possession_pct(blue.touches, total_touches);
    let orange_possession = possession_pct(orange.touches, total_touches);
    let total_shots = blue.shots + orange.shots;
    let blue_shot_share = possession_pct(blue.shots, total_shots);
    let orange_shot_share = possession_pct(orange.shots, total_shots);

    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(17, 20, 27))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(48, 57, 70),
        ))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(18, 14));
    fixed_width_frame(ui, frame, target_width, |ui, inner_width| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Team Comparison")
                    .strong()
                    .size(18.0)
                    .color(egui::Color32::from_rgb(225, 228, 235)),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new("Estimated possession uses touch share")
                        .size(11.0)
                        .color(egui::Color32::from_gray(145)),
                );
            });
        });
        ui.add_space(10.0);
        comparison_bar(
            ui,
            "Estimated Possession",
            blue_possession,
            format!("{blue_possession}%"),
            format!("{orange_possession}%"),
        );
        ui.add_space(8.0);
        comparison_bar(
            ui,
            "Shot Share",
            blue_shot_share,
            format!("{blue_shot_share}%"),
            format!("{orange_shot_share}%"),
        );
        ui.add_space(10.0);
        let num_cols = if inner_width < 820.0 { 2 } else { 5 };
        let spacing_x = 12.0;
        let tile_width = ((inner_width - (spacing_x * (num_cols - 1) as f32)) / num_cols as f32)
            .clamp(120.0, 420.0);

        egui::Grid::new("dashboard_team_comparison")
            .num_columns(num_cols)
            .spacing(egui::vec2(spacing_x, 10.0))
            .show(ui, |ui| {
                let mut index = 0;
                comparison_tile(ui, "Score", blue.score, orange.score, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Goals", blue.goals, orange.goals, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Assists", blue.assists, orange.assists, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Saves", blue.saves, orange.saves, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Shots", blue.shots, orange.shots, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Touches", blue.touches, orange.touches, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(
                    ui,
                    "Car Touches",
                    blue.car_touches,
                    orange.car_touches,
                    tile_width,
                );
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_tile(ui, "Demos", blue.demos, orange.demos, tile_width);
                end_comparison_cell_row(ui, num_cols, &mut index);
                if config.debounce_touch_counters && config.estimate_teammate_bumps {
                    comparison_tile(
                        ui,
                        "Est. Team Bumps",
                        team_bumps[0],
                        team_bumps[1],
                        tile_width,
                    );
                    end_comparison_cell_row(ui, num_cols, &mut index);
                }
                comparison_text_tile(
                    ui,
                    "Avg MMR",
                    avg_mmr_label(blue),
                    avg_mmr_label(orange),
                    tile_width,
                );
                end_comparison_cell_row(ui, num_cols, &mut index);
                comparison_text_tile(
                    ui,
                    "Ranked Players",
                    format!("{}/{}", blue.ranked_players, blue.players),
                    format!("{}/{}", orange.ranked_players, orange.players),
                    tile_width,
                );
                end_comparison_cell_row(ui, num_cols, &mut index);
            });
    });
}

fn end_comparison_cell_row(ui: &mut egui::Ui, num_cols: usize, index: &mut usize) {
    *index += 1;
    if *index == num_cols {
        ui.end_row();
        *index = 0;
    }
}

fn team_comparison(rows: &[DashboardPlayerRow], team: u8) -> TeamComparison {
    rows.iter().filter(|row| row.team == team).fold(
        TeamComparison::default(),
        |mut summary, row| {
            summary.players += 1;
            summary.score += row.score;
            summary.goals += row.goals;
            summary.assists += row.assists;
            summary.saves += row.saves;
            summary.shots += row.shots;
            summary.touches += row.touches;
            summary.car_touches += row.car_touches;
            summary.demos += row.demos;
            if let Some(mmr) = row.mmr
                && !row.is_bot
            {
                summary.mmr_total += mmr;
                summary.ranked_players += 1;
            }
            summary
        },
    )
}

fn avg_mmr_label(team: TeamComparison) -> String {
    let Some(ranked_players) = i32::try_from(team.ranked_players)
        .ok()
        .filter(|count| *count > 0)
    else {
        return "--".to_string();
    };

    (team.mmr_total / ranked_players).to_string()
}

fn comparison_bar(
    ui: &mut egui::Ui,
    label: &str,
    blue_pct: u32,
    blue_label: String,
    orange_label: String,
) {
    ui.label(
        egui::RichText::new(label)
            .size(14.0)
            .strong()
            .color(egui::Color32::from_gray(165)),
    );
    let width = ui.available_width().max(160.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 6.0, egui::Color32::from_rgb(28, 32, 40));
    let blue_width = rect.width() * (blue_pct as f32 / 100.0).clamp(0.0, 1.0);
    let blue_rect = egui::Rect::from_min_size(rect.min, egui::vec2(blue_width, rect.height()));
    let orange_rect =
        egui::Rect::from_min_max(egui::pos2(rect.min.x + blue_width, rect.min.y), rect.max);
    painter.rect_filled(blue_rect, 6.0, egui::Color32::from_rgb(75, 150, 230));
    painter.rect_filled(orange_rect, 6.0, egui::Color32::from_rgb(230, 130, 65));
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(blue_label)
                .strong()
                .size(16.0)
                .color(egui::Color32::from_rgb(110, 185, 245)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(orange_label)
                    .strong()
                    .size(16.0)
                    .color(egui::Color32::from_rgb(245, 160, 95)),
            );
        });
    });
}

fn comparison_tile(ui: &mut egui::Ui, label: &str, blue: u32, orange: u32, width: f32) {
    let (edge_text, edge_color) = comparison_edge_label(blue, orange);
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(21, 25, 33))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(38, 45, 56),
        ))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 8));
    fixed_width_frame(ui, frame, width, |ui, inner_width| {
        ui.set_width(inner_width);
        ui.label(
            egui::RichText::new(label)
                .size(11.0)
                .strong()
                .color(egui::Color32::from_gray(155)),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
            ui.label(
                egui::RichText::new(blue.to_string())
                    .size(18.0)
                    .strong()
                    .color(egui::Color32::from_rgb(110, 185, 245)),
            );
            ui.label(
                egui::RichText::new(orange.to_string())
                    .size(18.0)
                    .strong()
                    .color(egui::Color32::from_rgb(245, 160, 95)),
            );
        });
        ui.label(egui::RichText::new(edge_text).size(11.0).color(edge_color));
    });
}

fn comparison_edge_label(blue: u32, orange: u32) -> (String, egui::Color32) {
    if blue > orange {
        (
            format!("Blue +{}", blue.abs_diff(orange)),
            egui::Color32::from_rgb(110, 185, 245),
        )
    } else if orange > blue {
        (
            format!("Orange +{}", orange.abs_diff(blue)),
            egui::Color32::from_rgb(245, 160, 95),
        )
    } else {
        ("Even".to_string(), egui::Color32::from_gray(145))
    }
}

fn comparison_text_tile(ui: &mut egui::Ui, label: &str, blue: String, orange: String, width: f32) {
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(21, 25, 33))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(38, 45, 56),
        ))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 8));
    fixed_width_frame(ui, frame, width, |ui, inner_width| {
        ui.set_width(inner_width);
        ui.label(
            egui::RichText::new(label)
                .size(11.0)
                .strong()
                .color(egui::Color32::from_gray(155)),
        );
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
            ui.label(
                egui::RichText::new(blue)
                    .size(18.0)
                    .strong()
                    .color(egui::Color32::from_rgb(110, 185, 245)),
            );
            ui.label(
                egui::RichText::new(orange)
                    .size(18.0)
                    .strong()
                    .color(egui::Color32::from_rgb(245, 160, 95)),
            );
        });
        ui.label(
            egui::RichText::new("—")
                .size(11.0)
                .color(egui::Color32::from_gray(50)),
        );
    });
}

fn possession_pct(touches: u32, total_touches: u32) -> u32 {
    rounded_percent(touches, total_touches)
}

fn render_player_table(
    ui: &mut egui::Ui,
    title: &str,
    rows: Vec<&DashboardPlayerRow>,
    config: &Config,
    target_width: f32,
) {
    let accent = if contains_ignore_ascii_case(title, "Blue") {
        egui::Color32::from_rgb(85, 170, 245)
    } else if contains_ignore_ascii_case(title, "Orange") {
        egui::Color32::from_rgb(245, 150, 80)
    } else {
        egui::Color32::from_rgb(170, 180, 195)
    };
    let stroke_color = if contains_ignore_ascii_case(title, "Blue") {
        egui::Color32::from_rgb(30, 65, 105)
    } else if contains_ignore_ascii_case(title, "Orange") {
        egui::Color32::from_rgb(105, 55, 25)
    } else {
        egui::Color32::from_rgb(48, 57, 70)
    };
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(17, 20, 27))
        .stroke(egui::Stroke::new(1.2_f32, stroke_color))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(14));

    fixed_width_frame(ui, frame, target_width, |ui, _inner_width| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(title).strong().size(20.0).color(accent));
            if let Some(total) = damage_total(rows.iter().map(|r| r.damage)) {
                ui.colored_label(accent, format!("Damage  {total}"));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!("{} players", rows.len()));
            });
        });
        ui.add_space(12.0);

        match config.dashboard_player_layout {
            DashboardPlayerLayout::Table => render_player_grid(ui, title, &rows, config),
            DashboardPlayerLayout::Cards => {
                let dense = rows.len() >= 3 || target_width < 980.0;
                let row_height = if dense { 74.0 } else { 88.0 };
                for (index, row) in rows.into_iter().enumerate() {
                    if index > 0 {
                        ui.add_space(if dense { 6.0 } else { 8.0 });
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), row_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| render_player_row(ui, row, config, dense),
                    );
                }
            }
        }
    });
}

fn render_player_grid(
    ui: &mut egui::Ui,
    title: &str,
    rows: &[&DashboardPlayerRow],
    config: &Config,
) {
    let mut columns = 9;
    if config.dashboard_show_boost {
        columns += 1;
    }
    if config.dashboard_show_ranks {
        columns += 1;
    }

    let target_width = ui.available_width();
    let spacing_x = 18.0;
    let total_spacing = spacing_x * (columns - 1) as f32;

    let col_score = 55.0;
    let col_goals = 50.0;
    let col_assists = 50.0;
    let col_saves = 50.0;
    let col_shots = 50.0;
    let col_touches = 60.0;
    let col_car_touches = 80.0;
    let col_demos = 50.0;
    let col_boost = if config.dashboard_show_boost {
        110.0
    } else {
        0.0
    };
    let col_rank = if config.dashboard_show_ranks {
        200.0
    } else {
        0.0
    };

    let fixed_width_sum = col_score
        + col_goals
        + col_assists
        + col_saves
        + col_shots
        + col_touches
        + col_car_touches
        + col_demos
        + col_boost
        + col_rank;

    let player_width = (target_width - total_spacing - fixed_width_sum).max(180.0);

    let mut start = 0;
    while start < rows.len() {
        let end = rows[start..]
            .iter()
            .position(|row| player_details_open(ui.ctx(), row))
            .map_or(rows.len(), |offset| start + offset + 1);
        egui::Grid::new(format!("dashboard_table_{title}_{start}"))
            .num_columns(columns)
            .spacing(egui::vec2(spacing_x, 14.0))
            .striped(true)
            .show(ui, |ui| {
                if start == 0 {
                    table_header(ui, "Player", player_width);
                    table_header(ui, "Score", col_score);
                    table_header(ui, "Goals", col_goals);
                    table_header(ui, "Assists", col_assists);
                    table_header(ui, "Saves", col_saves);
                    table_header(ui, "Shots", col_shots);
                    table_header(ui, "Touches", col_touches);
                    table_header(ui, "Car Touches", col_car_touches);
                    table_header(ui, "Demos", col_demos);
                    if config.dashboard_show_boost {
                        table_header(ui, "Boost", col_boost);
                    }
                    if config.dashboard_show_ranks {
                        table_header(ui, "Rank", col_rank);
                    }
                    ui.end_row();
                }
                for row in &rows[start..end] {
                    render_player_name(ui, row, player_width);
                    number_cell(ui, row.score, col_score);
                    number_cell(ui, row.goals, col_goals);
                    number_cell(ui, row.assists, col_assists);
                    number_cell(ui, row.saves, col_saves);
                    number_cell(ui, row.shots, col_shots);
                    number_cell(ui, row.touches, col_touches);
                    number_cell(ui, row.car_touches, col_car_touches);
                    number_cell(ui, row.demos, col_demos);
                    if config.dashboard_show_boost {
                        ui.allocate_ui_with_layout(
                            egui::vec2(col_boost, 24.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| render_boost(ui, row.boost_available.then_some(row.boost)),
                        );
                    }
                    if config.dashboard_show_ranks {
                        ui.allocate_ui_with_layout(
                            egui::vec2(col_rank, 48.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| render_rank(ui, row),
                        );
                    }
                    ui.end_row();
                }
            });
        render_player_details(ui, rows[end - 1]);
        start = end;
    }
}

fn table_header(ui: &mut egui::Ui, text: &str, width: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 20.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(12.0)
                    .strong()
                    .color(egui::Color32::from_gray(170)),
            );
        },
    );
}

fn number_cell(ui: &mut egui::Ui, value: u32, width: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.label(
                egui::RichText::new(value.to_string())
                    .size(17.0)
                    .color(egui::Color32::from_rgb(222, 225, 232)),
            );
        },
    );
}

fn render_player_row(ui: &mut egui::Ui, row: &DashboardPlayerRow, config: &Config, dense: bool) {
    let row_height = if dense { 74.0 } else { 88.0 };
    let fill = if row.is_local {
        egui::Color32::from_rgb(19, 35, 28)
    } else {
        egui::Color32::from_rgb(14, 17, 23)
    };
    egui::Frame::default()
        .fill(fill)
        .stroke(egui::Stroke::new(
            if row.is_local { 1.2_f32 } else { 0.8_f32 },
            if row.is_local {
                egui::Color32::from_rgb(80, 155, 105)
            } else {
                egui::Color32::from_rgb(35, 42, 52)
            },
        ))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(row_height);

            ui.horizontal_top(|ui| {
                let row_width = ui.available_width();
                let name_width = (row_width * 0.22).clamp(210.0, 330.0);
                let rank_width = if config.dashboard_show_ranks {
                    250.0
                } else {
                    0.0
                };
                let boost_width = if config.dashboard_show_boost {
                    118.0
                } else {
                    0.0
                };
                let divider_width = if config.dashboard_show_boost && config.dashboard_show_ranks {
                    3.0
                } else if config.dashboard_show_boost || config.dashboard_show_ranks {
                    2.0
                } else {
                    1.0
                };
                let stat_width =
                    (row_width - name_width - rank_width - boost_width - divider_width - 42.0)
                        .max(560.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(name_width, row_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| render_player_name(ui, row, ui.available_width()),
                );
                vertical_divider(ui, row_height - 18.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(stat_width, row_height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| render_stat_pack(ui, row, dense),
                );
                if config.dashboard_show_boost {
                    vertical_divider(ui, row_height - 18.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(boost_width, row_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            mini_label(ui, "Boost");
                            render_boost(ui, row.boost_available.then_some(row.boost));
                        },
                    );
                }
                if config.dashboard_show_ranks {
                    vertical_divider(ui, row_height - 18.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(rank_width, row_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| render_rank(ui, row),
                    );
                }
            });
            render_player_details(ui, row);
        });
}

fn vertical_divider(ui: &mut egui::Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0_f32, height), egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.5, egui::Color32::from_rgb(42, 49, 60));
}

fn render_player_name(ui: &mut egui::Ui, row: &DashboardPlayerRow, max_width: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(max_width.clamp(200.0, 520.0), 48.0),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                let response = ui
                    .push_id(&row.key, |ui| {
                        ui.spacing_mut().button_padding = egui::Vec2::ZERO;
                        ui.add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    if player_details_open(ui.ctx(), row) {
                                        "−"
                                    } else {
                                        "+"
                                    },
                                    row.name
                                ))
                                .strong()
                                .color(if row.is_local {
                                    egui::Color32::from_rgb(120, 220, 155)
                                } else {
                                    egui::Color32::from_rgb(230, 232, 238)
                                })
                                .size(19.0),
                            )
                            .frame(false)
                            .truncate(),
                        )
                    })
                    .inner
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text("Expand or collapse player details");
                if response.clicked() {
                    let was_open = player_details_open(ui.ctx(), row);
                    ui.ctx().data_mut(|d| {
                        if was_open {
                            d.remove::<String>(player_details_id());
                        } else {
                            d.insert_temp(player_details_id(), row.key.clone());
                        }
                    });
                }

                if row.is_local {
                    let badge_frame = egui::Frame::default()
                        .fill(egui::Color32::from_rgb(20, 75, 45))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(120, 220, 155),
                        ))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(6, 2));
                    badge_frame.show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("YOU")
                                .strong()
                                .size(10.5)
                                .color(egui::Color32::from_rgb(120, 220, 155)),
                        );
                    });
                } else if row.is_bot {
                    let badge_frame = egui::Frame::default()
                        .fill(egui::Color32::from_rgb(45, 50, 60))
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(6, 2));
                    badge_frame.show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("BOT")
                                .strong()
                                .size(10.5)
                                .color(egui::Color32::from_gray(180)),
                        );
                    });
                }
            });

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                if let Some(damage) = row.damage {
                    ui.label(
                        egui::RichText::new(format!("{damage} DMG"))
                            .strong()
                            .color(team_color(row.team)),
                    )
                    .on_hover_text("Dropshot floor damage");
                }
                ui.add(
                    egui::Image::new(super::lobby_overlay::platform_icon_for(
                        &row.platform,
                        row.is_bot,
                    ))
                    .max_width(12.0)
                    .max_height(12.0)
                    .maintain_aspect_ratio(true),
                );
                super::lobby_overlay::render_platform_name(ui, &row.platform, 10.0);

                if let Some(history) = &row.history_summary {
                    ui.label(
                        egui::RichText::new(" • ")
                            .size(10.0)
                            .color(egui::Color32::from_gray(120)),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{} with / {} against",
                            history.games_with, history.games_against
                        ))
                        .size(10.0)
                        .color(egui::Color32::from_gray(150)),
                    );
                }
            });
        },
    );
}

fn render_stat_pack(ui: &mut egui::Ui, row: &DashboardPlayerRow, dense: bool) {
    let available = ui.available_width();
    let gap = 8.0;
    let cell_width = ((available - gap * 3.0) / 4.0).clamp(62.0, 120.0);
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            stat_cell(ui, "Score", row.score, dense, true, cell_width);
            stat_cell(ui, "Goals", row.goals, dense, false, cell_width);
            stat_cell(ui, "Assists", row.assists, dense, false, cell_width);
            stat_cell(ui, "Saves", row.saves, dense, false, cell_width);
        });
        ui.add_space(if dense { 4.0 } else { 6.0 });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            stat_cell(ui, "Shots", row.shots, dense, false, cell_width);
            stat_cell(ui, "Touches", row.touches, dense, false, cell_width);
            stat_cell(ui, "Car Touches", row.car_touches, dense, false, cell_width);
            stat_cell(ui, "Demos", row.demos, dense, false, cell_width);
        });
    });
}

fn stat_cell(ui: &mut egui::Ui, label: &str, value: u32, dense: bool, primary: bool, width: f32) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, if dense { 28.0 } else { 32.0 }),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.label(
                egui::RichText::new(value.to_string())
                    .size(if primary { 18.0 } else { 16.0 })
                    .strong()
                    .color(if primary {
                        egui::Color32::from_rgb(238, 241, 248)
                    } else {
                        egui::Color32::from_rgb(205, 211, 222)
                    }),
            );
            ui.label(
                egui::RichText::new(label)
                    .size(9.5)
                    .color(egui::Color32::from_gray(135)),
            );
        },
    );
}

fn mini_label(ui: &mut egui::Ui, label: &str) {
    ui.label(
        egui::RichText::new(label)
            .size(10.0)
            .strong()
            .color(egui::Color32::from_gray(145)),
    );
}

fn render_boost(ui: &mut egui::Ui, boost: Option<u8>) {
    let Some(boost) = boost else {
        ui.label(
            egui::RichText::new("--")
                .size(12.0)
                .color(egui::Color32::from_gray(120)),
        );
        return;
    };

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
        ui.add_sized(
            [70.0, 10.0],
            egui::ProgressBar::new(boost as f32 / 100.0).fill(boost_color(boost)),
        );
        ui.label(
            egui::RichText::new(format!("{boost}"))
                .size(14.0)
                .strong()
                .color(egui::Color32::from_rgb(222, 225, 232)),
        );
    });
}

fn render_rank(ui: &mut egui::Ui, row: &DashboardPlayerRow) {
    if row.is_bot {
        ui.label(
            egui::RichText::new("Bot player")
                .size(13.0)
                .color(egui::Color32::from_gray(145)),
        );
        return;
    }
    if row.rank_lookup_failed {
        ui.colored_label(ui.visuals().warn_fg_color, row.rank_label.as_str());
        return;
    }

    let rating = rank_rating_label(&row.rank_label, row.mmr);
    ui.horizontal(|ui| {
        if row.crowned {
            super::lobby_overlay::render_crown(ui, 16.0);
        }
        if let Some(icon) = super::lobby_overlay::rank_icon(&row.rank_label) {
            ui.add(
                egui::Image::new(icon)
                    .max_width(30.0)
                    .max_height(30.0)
                    .maintain_aspect_ratio(true),
            );
        }
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                ui.label(
                    egui::RichText::new(row.rank_label.as_str())
                        .size(14.0)
                        .strong()
                        .color(egui::Color32::from_rgb(224, 227, 234)),
                );
                ui.label(
                    egui::RichText::new(rating.as_str())
                        .size(14.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                );
            });
            if let Some(note) = &row.rank_note {
                ui.label(
                    egui::RichText::new(note)
                        .size(11.0)
                        .color(egui::Color32::from_gray(140)),
                );
            } else if let Some(matches) = row.matches_played {
                ui.label(
                    egui::RichText::new(format!("{matches} matches"))
                        .size(11.0)
                        .color(egui::Color32::from_gray(140)),
                );
            }
        });
    });
}

fn rank_rating_label(rank: &str, mmr: Option<i32>) -> String {
    let Some(mmr) = mmr else {
        return "-".to_string();
    };
    if rank.trim().eq_ignore_ascii_case("unranked") {
        format!("MMR {mmr}")
    } else {
        format!("({mmr})")
    }
}

fn render_empty_state(ui: &mut egui::Ui, state: &Arc<AppState>, config: &Config) {
    let preview = preview_lobby_players(state);
    let history = state.history.player_summaries.load();
    let session = state.game.session.load();
    let local_identity = state.game.local_player_identity.load();
    let local_player_name = state.game.local_player_name.load();
    let rows = build_dashboard_rows(
        preview,
        DashboardRowsContext {
            config,
            mode: session.active_mode,
            local_team: session.local_team,
            is_replay: session.is_watching_replay,
            local_identity: Some(&local_identity),
            local_player_name: Some(local_player_name.as_str()),
            local_mmr: None,
            local_rank_lookup_failed: false,
            failed_rank_lookups: None,
            history_summaries: &history,
        },
    );
    // A nonempty bot-only roster does not produce preview humans. Terminate
    // here instead of entering render_team_columns with another empty roster.
    if rows.is_empty() {
        ui.heading("Waiting for live match");
        ui.label("Waiting for human players to join.");
        return;
    }
    ui.set_min_size(ui.available_size());
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(15, 18, 24))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(48, 57, 70),
        ))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(18));
    frame.show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Waiting for live match")
                        .strong()
                        .size(28.0)
                        .color(egui::Color32::from_rgb(235, 238, 245)),
                );
                ui.label(
                    egui::RichText::new(
                        "The dashboard will fill these panels with live Stats API data.",
                    )
                    .size(15.0)
                    .color(egui::Color32::from_gray(178)),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                stat_pill(ui, "PREVIEW", format!("{} players", rows.len()));
            });
        });
        ui.add_space(18.0);
        render_team_columns(ui, state, config, &rows, [0, 0], &session);
    });
}

struct SideRailContext<'a> {
    config: &'a Config,
    identity: &'a crate::state::LocalPlayerIdentity,
    local_mmr: &'a crate::state::LocalMmrState,
    history: &'a HashMap<String, PlayerHistorySummary>,
    state: &'a Arc<AppState>,
    rows: &'a [DashboardPlayerRow],
    session: &'a crate::session::SessionState,
}

fn render_side_rail(ui: &mut egui::Ui, context: SideRailContext<'_>) {
    ui.set_min_width(ui.available_width());
    render_status_panel(ui, "Local Player", |ui| {
        if context.identity.is_known() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                let mock_bot = false;
                ui.add(
                    egui::Image::new(super::lobby_overlay::platform_icon_for(
                        &context.identity.platform,
                        mock_bot,
                    ))
                    .max_width(14.0)
                    .max_height(14.0)
                    .maintain_aspect_ratio(true),
                );
                ui.label(
                    egui::RichText::new(context.identity.name.as_str())
                        .strong()
                        .size(16.0)
                        .color(egui::Color32::WHITE),
                );
            });
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(crate::stats_api_parser::format_platform(
                    &context.identity.platform,
                ))
                .size(12.0)
                .color(egui::Color32::from_gray(160)),
            );
        } else {
            ui.label(
                egui::RichText::new("Waiting for identity")
                    .color(egui::Color32::from_rgb(225, 190, 90)),
            );
        }
        if context.local_mmr.fetching {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                ui.label("Refreshing MMR");
            });
        }
        if !context.local_mmr.error.is_empty() {
            ui.colored_label(
                egui::Color32::from_rgb(230, 120, 90),
                &context.local_mmr.error,
            );
        }
    });

    ui.add_space(8.0);
    render_status_panel(ui, "Local MMR", |ui| {
        if let Some(snapshot) = &context.local_mmr.current {
            render_local_mmr_list(ui, snapshot);
        } else {
            ui.label(egui::RichText::new("No snapshot yet").color(egui::Color32::GRAY));
        }
    });

    if context.config.dashboard_show_event_feed {
        ui.add_space(8.0);
        render_status_panel(ui, "Match Highlights", |ui| {
            let events = context.state.game.match_events.load();
            if events.match_id == context.session.active_match_id {
                for event in events.events.iter().rev().take(8) {
                    feed_row(
                        ui,
                        event.kind,
                        event.detail(),
                        egui::Color32::from_rgb(145, 200, 250),
                    );
                }
            }
            render_match_highlights(ui, context.rows, context.session);
        });
    }

    ui.add_space(8.0);
    render_status_panel(ui, "History", |ui| {
        if context.config.history_enabled {
            ui.label(format!(
                "{} current summaries loaded",
                context.history.len()
            ));
        } else {
            ui.label(egui::RichText::new("History off").color(egui::Color32::GRAY));
        }
    });

    if context.config.dashboard_show_replay_upload {
        ui.add_space(8.0);
        render_status_panel(ui, "Replay Upload", |ui| {
            let status_id = ui.make_persistent_id("dashboard_upload_status");
            let status = match context.state.replays.ballchasing_status.try_lock() {
                Ok(status) => {
                    let status = status.clone();
                    ui.data_mut(|data| data.insert_temp(status_id, status.clone()));
                    status
                }
                Err(std::sync::TryLockError::WouldBlock) => ui
                    .data(|data| data.get_temp::<String>(status_id))
                    .unwrap_or_default(),
                Err(std::sync::TryLockError::Poisoned(_)) => "Status unavailable".to_string(),
            };
            let progress = context.state.replays.upload_progress.load();
            ui.label(status);
            if context.state.replays.upload_running.load(Ordering::SeqCst) || progress.running {
                ui.label(format!(
                    "{} / {} processed",
                    progress.processed, progress.total
                ));
            }
        });
    }
}

fn render_match_highlights(
    ui: &mut egui::Ui,
    rows: &[DashboardPlayerRow],
    session: &crate::session::SessionState,
) {
    let mut events = dashboard_events(rows);
    if session.is_watching_replay {
        feed_row(
            ui,
            "Replay",
            "Reviewing replay data",
            egui::Color32::from_rgb(225, 190, 90),
        );
    } else if rows.is_empty() {
        feed_row(
            ui,
            "Standby",
            "Waiting for live match",
            egui::Color32::from_gray(150),
        );
    }

    if events.is_empty() && !rows.is_empty() {
        feed_row(
            ui,
            "Live",
            "Stats stream active",
            egui::Color32::from_rgb(105, 220, 135),
        );
        return;
    }

    events.truncate(8);
    for event in events {
        feed_row(ui, event.label, event.detail, event.color);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct DashboardEvent {
    weight: u32,
    label: &'static str,
    detail: String,
    color: egui::Color32,
}

fn dashboard_events(rows: &[DashboardPlayerRow]) -> Vec<DashboardEvent> {
    let mut events = Vec::new();
    for row in rows {
        let team = team_label(row.team);
        if row.goals > 0 {
            let suffix = if row.goals == 1 { "goal" } else { "goals" };
            events.push(DashboardEvent {
                weight: 100 + row.goals,
                label: "Goal",
                detail: format!("{}: {} {suffix}", row.name, row.goals),
                color: team_color(row.team),
            });
        }
        if row.assists > 0 {
            let suffix = if row.assists == 1 {
                "assist"
            } else {
                "assists"
            };
            events.push(DashboardEvent {
                weight: 80 + row.assists,
                label: "Assist",
                detail: format!("{}: {} {suffix}", row.name, row.assists),
                color: team_color(row.team),
            });
        }
        if row.saves > 0 {
            let suffix = if row.saves == 1 { "save" } else { "saves" };
            events.push(DashboardEvent {
                weight: 70 + row.saves,
                label: "Save",
                detail: format!("{}: {} {suffix}", row.name, row.saves),
                color: team_color(row.team),
            });
        }
        if row.demos > 0 {
            let suffix = if row.demos == 1 { "demo" } else { "demos" };
            events.push(DashboardEvent {
                weight: 60 + row.demos,
                label: "Demo",
                detail: format!("{}: {} {suffix} for {team}", row.name, row.demos),
                color: team_color(row.team),
            });
        }
        if row.shots >= 3 {
            let suffix = if row.shots == 1 { "shot" } else { "shots" };
            events.push(DashboardEvent {
                weight: 45 + row.shots,
                label: "Pressure",
                detail: format!("{} has {} {suffix}", row.name, row.shots),
                color: team_color(row.team),
            });
        }
        if row.touches >= 10 {
            let suffix = if row.touches == 1 { "touch" } else { "touches" };
            events.push(DashboardEvent {
                weight: 35 + row.touches,
                label: "Control",
                detail: format!("{} has {} {suffix}", row.name, row.touches),
                color: team_color(row.team),
            });
        }
    }
    events.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| a.detail.cmp(&b.detail))
    });
    events
}

fn feed_row(ui: &mut egui::Ui, label: &str, detail: impl Into<String>, color: egui::Color32) {
    ui.horizontal_top(|ui| {
        let marker = egui::Frame::default()
            .fill(color)
            .corner_radius(3)
            .inner_margin(egui::Margin::symmetric(3, 8));
        marker.show(ui, |_| {});
        ui.vertical(|ui| {
            ui.label(
                egui::RichText::new(label)
                    .size(11.0)
                    .strong()
                    .color(egui::Color32::from_gray(160)),
            );
            ui.label(
                egui::RichText::new(detail.into())
                    .size(13.0)
                    .color(egui::Color32::from_rgb(220, 224, 232)),
            );
        });
    });
    ui.add_space(6.0);
}

fn team_label(team: u8) -> &'static str {
    match team {
        0 => "Blue",
        1 => "Orange",
        _ => "Unknown",
    }
}

fn team_color(team: u8) -> egui::Color32 {
    match team {
        0 => egui::Color32::from_rgb(85, 170, 245),
        1 => egui::Color32::from_rgb(245, 150, 80),
        _ => egui::Color32::from_gray(165),
    }
}

fn render_status_panel(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let target_width = ui.available_width();
    let frame = egui::Frame::default()
        .fill(egui::Color32::from_rgb(17, 20, 27))
        .stroke(egui::Stroke::new(
            1.0_f32,
            egui::Color32::from_rgb(48, 57, 70),
        ))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(12));
    frame.show(ui, |ui| {
        ui.set_min_width(target_width - 24.0);
        ui.label(
            egui::RichText::new(title)
                .strong()
                .size(15.0)
                .color(egui::Color32::from_rgb(225, 228, 235)),
        );
        ui.add_space(6.0);
        add_contents(ui);
    });
}

fn render_local_mmr_list(ui: &mut egui::Ui, snapshot: &TrackerSnapshot) {
    let mut playlists: Vec<_> = snapshot.playlists.iter().collect();
    playlists.sort_by_key(|(playlist_id, playlist)| {
        (
            playlist_sort_priority(**playlist_id, playlist.name.as_str()),
            **playlist_id,
        )
    });

    egui::Grid::new("dashboard_local_mmr")
        .num_columns(3)
        .spacing(egui::vec2(10.0, 6.0))
        .striped(true)
        .show(ui, |ui| {
            for (_playlist_id, playlist) in playlists.into_iter().take(7) {
                // Column 1: Rank Icon
                if let Some(icon) = super::lobby_overlay::rank_icon(&playlist.tier_name) {
                    ui.add(
                        egui::Image::new(icon)
                            .max_width(20.0)
                            .max_height(20.0)
                            .maintain_aspect_ratio(true),
                    );
                } else {
                    ui.label("");
                }

                // Column 2: Playlist Name
                ui.label(
                    egui::RichText::new(compact_playlist_name(&playlist.name))
                        .strong()
                        .color(egui::Color32::from_rgb(200, 205, 215)),
                );

                // Column 3: Tier Name & MMR
                ui.label(
                    egui::RichText::new(format!("{} ({})", playlist.tier_name, playlist.rating))
                        .color(egui::Color32::from_rgb(160, 165, 175)),
                );
                ui.end_row();
            }
        });
}

struct DashboardRowsContext<'a> {
    config: &'a Config,
    mode: SessionMode,
    local_team: Option<u8>,
    is_replay: bool,
    local_identity: Option<&'a LocalPlayerIdentity>,
    local_player_name: Option<&'a str>,
    local_mmr: Option<&'a TrackerSnapshot>,
    local_rank_lookup_failed: bool,
    failed_rank_lookups: Option<&'a HashMap<String, std::time::Instant>>,
    history_summaries: &'a HashMap<String, PlayerHistorySummary>,
}

fn build_dashboard_rows(
    players: impl IntoIterator<Item = impl Borrow<PlayerInfo>>,
    context: DashboardRowsContext<'_>,
) -> Vec<DashboardPlayerRow> {
    let players: Vec<_> = players.into_iter().collect();
    let playlist_player_count = players.len();
    let inferred_local_team = context
        .local_team
        .and_then(crate::state::standard_team)
        .or_else(|| {
            players
                .iter()
                .map(Borrow::borrow)
                .find(|player| player.is_local)
                .and_then(|player| crate::state::standard_team(player.team))
        });
    let mut rows: Vec<_> = players
        .into_iter()
        .filter(|player| !player.borrow().is_bot)
        .map(|player| {
            let player = player.borrow();
            let is_local = super::lobby_overlay::is_local_lobby_player(
                player,
                context.local_identity,
                context.local_player_name,
                playlist_player_count,
            );
            let history_summary = (!is_local)
                .then(|| player_key(player))
                .flatten()
                .and_then(|key| context.history_summaries.get(key.as_str()).cloned());
            let mmr_snapshot = player
                .mmr
                .as_ref()
                .or_else(|| is_local.then_some(context.local_mmr).flatten());
            let rank = super::lobby_overlay::select_display_rank(
                mmr_snapshot,
                context.mode,
                playlist_player_count,
                context.config.show_peak_rank,
            );
            let rank_lookup_failed = rank.is_none()
                && context.config.show_lobby_ranks
                && if is_local {
                    context.local_rank_lookup_failed
                } else {
                    context
                        .failed_rank_lookups
                        .is_some_and(|failed| crate::mmr::lobby_rank_lookup_failed(player, failed))
                };
            let (rank_label, mmr, matches_played, rank_note) = if let Some(rank) = rank {
                (
                    clean_rank_label(rank.tier_name),
                    Some(rank.rating),
                    rank.matches,
                    context.config.show_peak_rank.then(|| {
                        format!(
                            "{} • {}",
                            if rank.is_peak { "Peak" } else { "Current" },
                            compact_playlist_name(rank.playlist_name)
                        )
                    }),
                )
            } else {
                let label = if rank_lookup_failed {
                    super::lobby_overlay::RANK_LOOKUP_FAILED
                } else {
                    "No rank data"
                };
                (label.to_string(), None, None, None)
            };
            let rank_snapshot = mmr_snapshot.cloned();
            DashboardPlayerRow {
                rank_snapshot,
                active_playlist: super::lobby_overlay::lobby_playlist_id(context.mode),
                key: player_key(player)
                    .map(|key| key.as_str().to_owned())
                    .unwrap_or_else(|| {
                        format!(
                            "{}|{}|{}|{}",
                            player.platform, player.primary_id, player.name, player.team
                        )
                    }),
                tracker_url: crate::mmr::tracker_profile_url(player),
                primary_id: player.primary_id.clone(),
                name: if player.name.trim().is_empty() {
                    "Unknown".to_string()
                } else {
                    player.name.clone()
                },
                platform: player.platform.clone(),
                team: player.team,
                is_local,
                is_bot: player.is_bot,
                boost: player.boost,
                boost_known: player.boost_known,
                score: player.score,
                goals: player.goals,
                assists: player.assists,
                saves: player.saves,
                shots: player.shots,
                damage: match context.mode {
                    SessionMode::Dropshot | SessionMode::OtherPlaylist(37) => {
                        player.dropshot_damage
                    }
                    _ => None,
                },
                touches: player.touches,
                car_touches: player.car_touches,
                demos: player.demos,
                boost_available: player.boost_known
                    && (context.is_replay || inferred_local_team == Some(player.team)),
                rank_label,
                rank_lookup_failed,
                crowned: false,
                mmr,
                matches_played,
                rank_note,
                history_summary,
            }
        })
        .collect();

    if let Some(leader) = super::lobby_overlay::mmr_leader(
        context.config,
        context.mode,
        rows.iter().filter_map(|row| row.rank_snapshot.as_ref()),
    ) {
        for row in &mut rows {
            row.crowned = leader.matches(row.rank_snapshot.as_ref(), context.config);
        }
    }
    rows.sort_by(|a, b| {
        team_sort_key(a.team)
            .cmp(&team_sort_key(b.team))
            .then_with(|| b.is_local.cmp(&a.is_local))
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| {
                a.name
                    .bytes()
                    .map(|b| b.to_ascii_lowercase())
                    .cmp(b.name.bytes().map(|b| b.to_ascii_lowercase()))
            })
    });
    rows
}

fn team_sort_key(team: u8) -> u8 {
    match team {
        0 => 0,
        1 => 1,
        _ => 2,
    }
}

fn playlist_sort_priority(playlist_id: i32, playlist_name: &str) -> i32 {
    if playlist_id == 10
        || contains_ignore_ascii_case(playlist_name, "duel")
        || contains_ignore_ascii_case(playlist_name, "1v1")
    {
        0
    } else if playlist_id == 11
        || contains_ignore_ascii_case(playlist_name, "doubles")
        || contains_ignore_ascii_case(playlist_name, "2v2")
    {
        1
    } else if playlist_id == 13
        || contains_ignore_ascii_case(playlist_name, "standard")
        || contains_ignore_ascii_case(playlist_name, "3v3")
    {
        2
    } else if playlist_id == 27 || contains_ignore_ascii_case(playlist_name, "hoops") {
        3
    } else {
        10
    }
}

fn compact_playlist_name(playlist_name: &str) -> String {
    if contains_ignore_ascii_case(playlist_name, "duel")
        || contains_ignore_ascii_case(playlist_name, "1v1")
    {
        "1v1".to_string()
    } else if contains_ignore_ascii_case(playlist_name, "doubles")
        || contains_ignore_ascii_case(playlist_name, "2v2")
    {
        "2v2".to_string()
    } else if contains_ignore_ascii_case(playlist_name, "standard")
        || contains_ignore_ascii_case(playlist_name, "3v3")
    {
        "3v3".to_string()
    } else {
        playlist_name.trim_start_matches("Ranked ").to_string()
    }
}

fn clean_rank_label(rank: &str) -> String {
    if rank.trim().is_empty() {
        "Unranked".to_string()
    } else {
        rank.trim().to_string()
    }
}

fn boost_color(boost: u8) -> egui::Color32 {
    if boost >= 70 {
        egui::Color32::from_rgb(105, 220, 135)
    } else if boost >= 35 {
        egui::Color32::from_rgb(225, 190, 90)
    } else {
        egui::Color32::from_rgb(230, 105, 90)
    }
}

fn win_rate(wins: u32, losses: u32) -> u32 {
    rounded_percent_u64(u64::from(wins), u64::from(wins) + u64::from(losses))
}

fn rounded_percent(part: u32, total: u32) -> u32 {
    rounded_percent_u64(u64::from(part), u64::from(total))
}

fn rounded_percent_u64(part: u64, total: u64) -> u32 {
    if total == 0 {
        return 0;
    }

    let percent = (part.saturating_mul(100).saturating_add(total / 2)) / total;
    u32::try_from(percent).unwrap_or(u32::MAX)
}

fn clock_label(session: &crate::session::SessionState) -> String {
    if session.overtime {
        return "OT".to_string();
    }

    let Some(seconds) = session.time_seconds else {
        return "--:--".to_string();
    };
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn streak_label(streak: i32) -> String {
    if streak > 0 {
        format!("W{streak}")
    } else if streak < 0 {
        format!("L{}", streak.abs())
    } else {
        "Even".to_string()
    }
}

fn short_match_id(match_id: &str) -> String {
    match_id.chars().take(8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_replay_dashboard_layout() {
        replay_dashboard_layout(false);
    }
    #[test]
    fn viewer_dropshot_dashboard_layout() {
        replay_dashboard_layout(true);
    }
    fn replay_dashboard_layout(dropshot: bool) {
        let players = ["River", "Finch", "Nova", "Orion", "Flint", "Ember"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| ReplayPlayer {
                name: name.into(),
                team: (i / 3) as u8,
                score: [335, 213, 98, 260, 144, 80][i],
                goals: [1, 1, 0, 1, 0, 0][i],
                assists: [1, 0, 1, 0, 1, 0][i],
                saves: [2, 1, 0, 1, 0, 1][i],
                shots: [3, 2, 1, 3, 1, 1][i],
                damage: dropshot.then_some([18, 12, 4, 20, 8, 0][i]),
                boost: [Some(72), Some(18), Some(41), Some(92), None, Some(55)][i],
            })
            .collect();
        let feed = ReplayFeed {
            elapsed: 182,
            playing: false,
            board: Arc::new(ReplayBoard {
                players,
                blade_ball: false,
                scores: [2, 1],
                seconds: Some(136),
                overtime: false,
            }),
        };
        for size in [[960., 540.], [1200., 720.]] {
            let ctx = egui::Context::default();
            let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
            for i in 0..3 {
                let output = crate::ui::review_renderer::run_ui(
                    &ctx,
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                        ..Default::default()
                    },
                    |root| {
                        egui::CentralPanel::default()
                            .frame(
                                egui::Frame::NONE
                                    .fill(egui::Color32::from_rgb(10, 12, 16))
                                    .inner_margin(18),
                            )
                            .show(root, |ui| {
                                render_replay_dashboard(ui, &feed, &Config::default());
                                if i == 2 {
                                    assert!(ui.min_rect().right() <= size[0]);
                                }
                            });
                    },
                );
                let path = std::env::var_os("RL_VIEWER_PREVIEW")
                    .filter(|_| i == 2)
                    .map(|dir| {
                        std::path::Path::new(&dir).join(format!(
                            "{}-{}.png",
                            if dropshot { "damage" } else { "stats" },
                            size[0]
                        ))
                    });
                renderer.capture(&ctx, &output, size, path.as_deref());
            }
        }
    }

    #[tokio::test]
    async fn unchanged_dashboard_uses_slow_fallback_in_its_own_viewport() {
        let state = AppState::new();
        state.update_config(|config| config.dashboard_enabled = true);
        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let mut viewport_state = DashboardViewportState::default();
        let root = crate::ui::review_renderer::run_ui(&ctx, egui::RawInput::default(), |ui| {
            render_dashboard_viewport(
                ui.ctx(),
                state.clone(),
                state.system.config.load_full(),
                &mut viewport_state,
                None,
            );
        });
        let id = crate::ui_repaint::dashboard_viewport_id();
        let callback = root.viewport_output[&id].viewport_ui_cb.clone().unwrap();
        let mut input = egui::RawInput {
            viewport_id: id,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        input.viewports.insert(
            id,
            egui::ViewportInfo {
                parent: Some(egui::ViewportId::ROOT),
                ..Default::default()
            },
        );
        for pass in 0..12 {
            input.time = Some(pass as f64);
            let output = crate::ui::review_renderer::run_ui(&ctx, input.clone(), |ui| callback(ui));
            if pass >= 8 {
                assert!(
                    output.viewport_output[&id].repaint_delay
                        >= std::time::Duration::from_millis(900)
                );
            }
        }
    }

    #[tokio::test]
    async fn bot_only_dashboard_renders_a_terminal_waiting_state() {
        let state = AppState::new();
        let bot = PlayerInfo {
            is_bot: true,
            name: "Bot".into(),
            ..Default::default()
        };
        state.game.players.store(Arc::new(HashMap::from([(
            crate::state::PlayerKey::for_match(&bot, "test-match", None, 0),
            bot,
        )])));
        for layout in [DashboardPlayerLayout::Cards, DashboardPlayerLayout::Table] {
            let ctx = egui::Context::default();
            let config = Config {
                dashboard_player_layout: layout,
                ..Default::default()
            };
            let output = crate::ui::review_renderer::run_ui(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 720.0),
                    )),
                    ..Default::default()
                },
                |ui| render_dashboard(ui, &state, &config),
            );
            assert!(output.shapes.iter().any(|shape| matches!(
                &shape.shape,
                egui::epaint::Shape::Text(text)
                    if text.galley.text() == "Waiting for human players to join."
            )));
        }
    }

    #[tokio::test]
    async fn player_names_open_details_in_complete_dashboard_layouts() {
        for preview in [false, true] {
            for layout in [DashboardPlayerLayout::Cards, DashboardPlayerLayout::Table] {
                let state = AppState::new();
                let mut info = player("Clickable player", 0, 500, true);
                info.primary_id = "Steam|76561198000000000|0".into();
                if preview {
                    info = preview_lobby_players(&state).remove(0);
                }
                let name = info.name.clone();
                let key = crate::state::PlayerKey::from_account(&info).unwrap();
                if !preview {
                    state
                        .game
                        .players
                        .store(Arc::new(HashMap::from([(key.clone(), info)])));
                }
                let config = Config {
                    dashboard_player_layout: layout,
                    ..Default::default()
                };
                let ctx = egui::Context::default();
                ctx.global_style_mut(|style| style.animation_time = 0.0);
                egui_extras::install_image_loaders(&ctx);
                let mut position = None;
                for frame in 0..8 {
                    let mut input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1920.0, 1080.0),
                        )),
                        ..Default::default()
                    };
                    if let Some(pos) = position.filter(|_| matches!(frame, 2 | 3 | 5 | 6)) {
                        input.events.push(egui::Event::PointerMoved(pos));
                        input.events.push(egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed: frame == 2 || frame == 5,
                            modifiers: egui::Modifiers::default(),
                        });
                    }
                    let output = crate::ui::review_renderer::run_ui(&ctx, input, |root_ui| {
                        egui::CentralPanel::default()
                            .show(root_ui, |ui| render_dashboard(ui, &state, &config));
                    });
                    if frame == 1 {
                        position = output.shapes.iter().find_map(|shape| {
                            if let egui::epaint::Shape::Text(text) = &shape.shape
                                && text.galley.text().ends_with(&name)
                            {
                                Some(text.visual_bounding_rect().center())
                            } else {
                                None
                            }
                        });
                        assert!(position.is_some(), "missing name in {layout:?}");
                    }
                    if frame == 4 {
                        assert_eq!(
                            ctx.data(|d| d.get_temp::<String>(player_details_id()))
                                .as_deref(),
                            Some(key.as_str()),
                            "name click failed in {layout:?}"
                        );
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == "Player details")), "inline details missing in {layout:?}");
                        if !preview {
                            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == "Open Tracker profile ↗")));
                        }
                    }
                    if frame == 7 {
                        assert!(
                            ctx.data(|d| d.get_temp::<String>(player_details_id()))
                                .is_none(),
                            "name click must collapse details in {layout:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn clicking_player_name_keeps_account_selection_across_row_updates() {
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        egui_extras::install_image_loaders(&ctx);
        let config = Config::default();
        let mut first = player("Same name", 0, 150, false);
        first.goals = 3;
        first.shots = 6;
        first.saves = 2;
        first.primary_id = "Steam|76561198000000000|0".into();
        let mut second = first.clone();
        second.primary_id = "Steam|76561198000000001|0".into();
        second.score = 200;
        let mut rows = build_dashboard_rows(
            vec![first, second],
            rows_context(
                &config,
                SessionMode::Twos,
                Some(0),
                false,
                None,
                &HashMap::new(),
            ),
        );
        let selected_key = rows[1].key.clone();
        rows[1].rank_label = "Champion I".into();
        rows[1].mmr = Some(1195);
        rows[1].rank_snapshot = Some(TrackerSnapshot {
            playlists: HashMap::from([(
                11,
                crate::mmr::TrackerPlaylistSnapshot {
                    name: "Ranked Doubles 2v2".into(),
                    rating: 1195,
                    tier_name: "Champion I".into(),
                    matches: Some(42),
                },
            )]),
            ..Default::default()
        });
        let snapshot = rows[1].rank_snapshot.as_mut().unwrap();
        for (id, name, matches) in [
            (10, "Ranked Duel 1v1", Some(0)),
            (13, "Ranked Standard 3v3", None),
        ] {
            snapshot.playlists.insert(
                id,
                crate::mmr::TrackerPlaylistSnapshot {
                    name: name.into(),
                    rating: 1050,
                    tier_name: "Diamond III".into(),
                    matches,
                },
            );
        }
        snapshot.peak_rating = Some(crate::mmr::MmrPeakRating {
            playlist_name: "Ranked Doubles 2v2".into(),
            rating: 1500,
            tier_name: "Champion III".into(),
            season: Some("Season 14".into()),
        });
        rows[1].history_summary = Some(PlayerHistorySummary {
            games_with: 12,
            wins_with: 7,
            losses_with: 5,
            games_against: 4,
            wins_against: 1,
            losses_against: 3,
            last_seen_unix_ms: 1_791_000_000_000,
            ..Default::default()
        });
        let mut click_position = None;
        let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
        for frame in 0..6 {
            if frame == 4 {
                rows[1]
                    .rank_snapshot
                    .as_mut()
                    .unwrap()
                    .playlists
                    .get_mut(&11)
                    .unwrap()
                    .rating = 1477;
                rows.reverse();
            }
            if frame == 5 {
                rows.retain(|row| row.key != selected_key);
            }
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 650.0),
                )),
                ..Default::default()
            };
            if let Some(pos) = click_position.filter(|_| frame == 2 || frame == 3) {
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: frame == 2,
                    modifiers: egui::Modifiers::default(),
                });
            }
            let output = crate::ui::review_renderer::run_ui(&ctx, input, |root_ui| {
                let ctx = &root_ui.ctx().clone();
                egui::CentralPanel::default().show(root_ui, |ui| {
                    for row in &rows {
                        render_player_name(ui, row, 420.0);
                        render_player_details(ui, row);
                    }
                    if !rows.iter().any(|row| row.key == selected_key) {
                        ctx.data_mut(|d| d.remove::<String>(player_details_id()));
                    }
                });
            });
            if frame == 1 {
                click_position = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::epaint::Shape::Text(text) = &shape.shape
                            && text.galley.text().ends_with("Same name")
                        {
                            Some(text.visual_bounding_rect().center())
                        } else {
                            None
                        }
                    })
                    .nth(1);
                assert!(click_position.is_some());
            }
            if frame == 3 || frame == 4 {
                assert_eq!(
                    ctx.data(|d| d.get_temp::<String>(player_details_id()))
                        .as_deref(),
                    Some(selected_key.as_str())
                );
            }
            if frame == 4 {
                for expected in [
                    "1477",
                    "0",
                    "—",
                    "2v2 · Current",
                    "Recorded peak",
                    "Season 14",
                ] {
                    assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == expected)), "missing detail: {expected}");
                }
            }
            if frame == 5 {
                assert!(
                    ctx.data(|d| d.get_temp::<String>(player_details_id()))
                        .is_none()
                );
            }
            let path = std::env::var_os("RL_DASHBOARD_REVIEW_DIR")
                .filter(|_| frame == 4)
                .map(|dir| {
                    let dir = std::path::PathBuf::from(dir);
                    std::fs::create_dir_all(&dir).unwrap();
                    dir.join("player-details.png")
                });
            renderer.capture(&ctx, &output, [900.0, 650.0], path.as_deref());
        }
    }
    use crate::mmr::TrackerPlaylistSnapshot;

    #[test]
    fn scoreboard_team_names_are_compacted_unicode_safely() {
        assert_eq!(compact_scoreboard_team_name("Blue"), "Blue");
        assert_eq!(
            compact_scoreboard_team_name("FLOWKIRKALICIOUSEXPEALIBROSTATE"),
            "FLOWKIRKALICIOU…"
        );
        assert_eq!(
            compact_scoreboard_team_name("🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀"),
            "🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀🚀…"
        );
    }

    #[test]
    fn dashboard_top_band_uses_responsive_breakpoints() {
        assert_eq!(
            dashboard_top_band_layout(1920.0),
            DashboardTopBandLayout::Wide
        );
        assert_eq!(
            dashboard_top_band_layout(1440.0),
            DashboardTopBandLayout::Medium
        );
        assert_eq!(
            dashboard_top_band_layout(960.0),
            DashboardTopBandLayout::Compact
        );
    }

    fn player(name: &str, team: u8, score: u32, is_local: bool) -> PlayerInfo {
        PlayerInfo {
            name: name.to_string(),
            primary_id: format!("Steam|{name}|0"),
            platform: "steam".to_string(),
            team,
            score,
            is_local,
            boost_known: true,
            ..Default::default()
        }
    }

    fn rows_context<'a>(
        config: &'a Config,
        mode: SessionMode,
        local_team: Option<u8>,
        is_replay: bool,
        local_mmr: Option<&'a TrackerSnapshot>,
        history_summaries: &'a HashMap<String, PlayerHistorySummary>,
    ) -> DashboardRowsContext<'a> {
        DashboardRowsContext {
            config,
            mode,
            local_team,
            is_replay,
            local_identity: None,
            local_player_name: None,
            local_mmr,
            local_rank_lookup_failed: false,
            failed_rank_lookups: None,
            history_summaries,
        }
    }

    #[test]
    fn dropshot_damage_only_appears_in_matching_modes_and_complete_totals() {
        assert_eq!(damage_total([Some(0), Some(17)].into_iter()), Some(17));
        assert_eq!(damage_total([Some(9), None].into_iter()), None);
        assert_eq!(damage_total(std::iter::empty()), None);
        let mut p = player("River", 0, 150, true);
        p.dropshot_damage = Some(13);
        for (mode, expected) in [
            (SessionMode::Dropshot, Some(13)),
            (SessionMode::OtherPlaylist(37), Some(13)),
            (SessionMode::Hoops, None),
        ] {
            let rows = build_dashboard_rows(
                std::iter::once(&p),
                rows_context(
                    &Config::default(),
                    mode,
                    Some(0),
                    false,
                    None,
                    &HashMap::new(),
                ),
            );
            assert_eq!(rows[0].damage, expected);
        }
    }
    #[test]
    fn crown_includes_local_ratings_shares_ties_and_skips_bots() {
        let rating = |rating| TrackerSnapshot {
            playlists: HashMap::from([(
                11,
                TrackerPlaylistSnapshot {
                    name: "Doubles".into(),
                    tier_name: "Diamond II".into(),
                    rating,
                    matches: None,
                },
            )]),
            ..Default::default()
        };
        let local = player("Local", 0, 0, true);
        let mut tied = player("Tied", 1, 0, false);
        tied.mmr = Some(rating(1020));
        let mut lower = player("Lower", 0, 0, false);
        lower.mmr = Some(rating(1010));
        let mut bot = player("Bot", 1, 0, false);
        bot.is_bot = true;
        bot.mmr = Some(rating(2000));
        let rows = build_dashboard_rows(
            [local, tied, lower, bot],
            rows_context(
                &Config::default(),
                SessionMode::Twos,
                Some(0),
                false,
                Some(&rating(1020)),
                &HashMap::new(),
            ),
        );
        assert_eq!(
            rows.iter()
                .filter(|r| r.crowned)
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["Local", "Tied"]
        );
    }

    #[test]
    fn dashboard_rows_sort_by_team_local_score_and_name() {
        let config = Config::default();
        let rows = build_dashboard_rows(
            vec![
                player("Orange", 1, 900, false),
                player("Beta", 0, 100, false),
                player("Local", 0, 10, true),
                player("Alpha", 0, 100, false),
            ],
            rows_context(
                &config,
                SessionMode::Twos,
                Some(0),
                false,
                None,
                &HashMap::new(),
            ),
        );

        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["Local", "Alpha", "Beta", "Orange"]);
    }

    #[test]
    fn dashboard_rows_exclude_replacement_bots_regardless_of_lobby_setting() {
        for show_bots in [false, true] {
            let config = Config {
                show_bots,
                ..Default::default()
            };
            let mut bot = player("Replacement Bot", 1, 50, false);
            bot.is_bot = true;

            // The match snapshot retains the human after they leave, alongside
            // subsequent live players. Only humans belong in dashboard rows.
            let rows = build_dashboard_rows(
                vec![
                    player("Local", 0, 200, true),
                    player("Departed Human", 1, 100, false),
                    bot,
                ],
                rows_context(
                    &config,
                    SessionMode::Twos,
                    Some(0),
                    false,
                    None,
                    &HashMap::new(),
                ),
            );

            let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
            assert_eq!(names, vec!["Local", "Departed Human"]);
            assert_eq!(rows[1].score, 100);
        }
    }

    #[test]
    fn dashboard_rank_playlist_uses_unfiltered_player_count_like_lobby_overlay() {
        let config = Config {
            show_bots: false,
            ..Default::default()
        };
        let mut snapshot = TrackerSnapshot::default();
        snapshot.playlists.insert(
            11,
            TrackerPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating: 1100,
                matches: Some(20),
                tier_name: "Diamond III".to_string(),
            },
        );
        snapshot.playlists.insert(
            13,
            TrackerPlaylistSnapshot {
                name: "Ranked Standard 3v3".to_string(),
                rating: 900,
                matches: Some(15),
                tier_name: "Platinum III".to_string(),
            },
        );

        let mut local = player("Local", 0, 10, true);
        local.mmr = Some(snapshot);
        let mut bot_one = player("BotOne", 1, 0, false);
        bot_one.is_bot = true;
        let mut bot_two = player("BotTwo", 1, 0, false);
        bot_two.is_bot = true;

        let rows = build_dashboard_rows(
            vec![
                local,
                player("Mate", 0, 100, false),
                player("Opponent", 1, 100, false),
                bot_one,
                bot_two,
            ],
            rows_context(
                &config,
                SessionMode::Unknown,
                Some(0),
                false,
                None,
                &HashMap::new(),
            ),
        );

        let local = rows.iter().find(|row| row.name == "Local").unwrap();
        assert_eq!(local.rank_label, "Platinum III");
        assert_eq!(local.mmr, Some(900));
    }

    #[test]
    fn dashboard_rows_hide_live_enemy_boost_but_show_replay_boost() {
        let config = Config::default();
        let live_rows = build_dashboard_rows(
            vec![player("Local", 0, 0, true), player("Opponent", 1, 0, false)],
            rows_context(
                &config,
                SessionMode::Twos,
                Some(0),
                false,
                None,
                &HashMap::new(),
            ),
        );
        assert!(
            live_rows
                .iter()
                .find(|row| row.name == "Local")
                .unwrap()
                .boost_available
        );
        assert!(
            !live_rows
                .iter()
                .find(|row| row.name == "Opponent")
                .unwrap()
                .boost_available
        );

        let replay_rows = build_dashboard_rows(
            vec![player("Local", 0, 0, true), player("Opponent", 1, 0, false)],
            rows_context(
                &config,
                SessionMode::Twos,
                Some(0),
                true,
                None,
                &HashMap::new(),
            ),
        );
        assert!(
            replay_rows
                .iter()
                .find(|row| row.name == "Opponent")
                .unwrap()
                .boost_available
        );
    }

    #[test]
    fn dashboard_rows_hide_replay_boost_when_api_omits_field() {
        let config = Config::default();
        let mut opponent = player("Opponent", 1, 0, false);
        opponent.boost = 0;
        opponent.boost_known = false;

        let rows = build_dashboard_rows(
            vec![player("Local", 0, 0, true), opponent],
            rows_context(
                &config,
                SessionMode::Twos,
                Some(0),
                true,
                None,
                &HashMap::new(),
            ),
        );

        assert!(
            !rows
                .iter()
                .find(|row| row.name == "Opponent")
                .unwrap()
                .boost_available
        );
    }

    #[test]
    fn dashboard_rows_distinguish_failed_lookups_from_unranked_players() {
        let config = Config {
            show_lobby_ranks: true,
            ..Config::default()
        };
        let local = player("Local", 0, 0, true);
        let mut failed = player("Failed", 1, 0, false);
        failed.primary_id = "Steam|123|0".into();
        let mut unranked = player("Unranked", 1, 0, false);
        unranked.primary_id = "Steam|456|0".into();
        unranked.mmr = Some(TrackerSnapshot {
            playlists: HashMap::from([(
                11,
                TrackerPlaylistSnapshot {
                    name: "Ranked Doubles".into(),
                    rating: 944,
                    tier_name: "Unranked".into(),
                    matches: None,
                },
            )]),
            ..Default::default()
        });
        let failed_lookups = HashMap::from([("steam|123|0".into(), std::time::Instant::now())]);
        let history = HashMap::new();
        let rows = build_dashboard_rows(
            [local, failed, unranked, player("Pending", 1, 0, false)],
            DashboardRowsContext {
                local_rank_lookup_failed: true,
                failed_rank_lookups: Some(&failed_lookups),
                ..rows_context(&config, SessionMode::Twos, Some(0), false, None, &history)
            },
        );
        let row = |name| rows.iter().find(|row| row.name == name).unwrap();
        for name in ["Local", "Failed"] {
            assert_eq!(row(name).rank_label, "Rank lookup failed");
            assert_eq!(row(name).mmr, None);
        }
        assert_eq!(row("Unranked").rank_label, "Unranked");
        assert_eq!(row("Unranked").mmr, Some(944));
        assert_eq!(row("Pending").rank_label, "No rank data");
    }

    #[test]
    fn dashboard_rows_use_local_mmr_snapshot_for_local_player_rank() {
        let config = Config::default();
        let mut snapshot = TrackerSnapshot::default();
        snapshot.playlists.insert(
            27,
            TrackerPlaylistSnapshot {
                name: "Ranked Hoops".to_string(),
                rating: 989,
                matches: Some(42),
                tier_name: "Champion II".to_string(),
            },
        );

        let rows = build_dashboard_rows(
            vec![player("Local", 0, 0, true)],
            rows_context(
                &config,
                SessionMode::Hoops,
                Some(0),
                false,
                Some(&snapshot),
                &HashMap::new(),
            ),
        );

        let local = rows.iter().find(|row| row.name == "Local").unwrap();
        assert_eq!(local.rank_label, "Champion II");
        assert_eq!(local.mmr, Some(989));
    }

    #[test]
    fn dashboard_rows_use_peak_rank_when_enabled() {
        let config = Config {
            show_peak_rank: true,
            ..Default::default()
        };
        let mut snapshot = TrackerSnapshot::default();
        for (id, rank, rating) in [(11, "Champion I", 1040), (27, "Diamond III", 1180)] {
            snapshot.playlists.insert(
                id,
                TrackerPlaylistSnapshot {
                    name: format!("Playlist {id}"),
                    rating,
                    matches: Some(10),
                    tier_name: rank.to_string(),
                },
            );
        }
        snapshot.peak_rating = Some(crate::mmr::MmrPeakRating {
            playlist_name: "Ranked Standard 3v3".to_string(),
            rating: 1642,
            tier_name: "Grand Champion I".to_string(),
            season: Some("Season 14".to_string()),
        });

        let rows = build_dashboard_rows(
            vec![player("Local", 0, 0, true)],
            rows_context(
                &config,
                SessionMode::Hoops,
                Some(0),
                false,
                Some(&snapshot),
                &HashMap::new(),
            ),
        );

        assert_eq!(rows[0].rank_label, "Grand Champion I");
        assert_eq!(rows[0].mmr, Some(1642));
        assert_eq!(rows[0].rank_note.as_deref(), Some("Peak • 3v3"));
    }

    #[test]
    fn dashboard_rows_use_lobby_local_identity_for_local_rank() {
        let config = Config::default();
        let identity = LocalPlayerIdentity {
            name: "CachedName".to_string(),
            primary_id: "Steam|123|0".to_string(),
            platform: "Steam".to_string(),
        };
        let mut local_mmr = TrackerSnapshot::default();
        local_mmr.playlists.insert(
            11,
            TrackerPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating: 1234,
                matches: Some(20),
                tier_name: "Champion I".to_string(),
            },
        );
        let mut local_row = player("Renamed", 0, 10, false);
        local_row.primary_id = "steam|123|0".to_string();
        local_row.platform = "steam".to_string();

        let rows = build_dashboard_rows(
            vec![local_row, player("Opponent", 1, 100, false)],
            DashboardRowsContext {
                local_identity: Some(&identity),
                ..rows_context(
                    &config,
                    SessionMode::Twos,
                    Some(0),
                    false,
                    Some(&local_mmr),
                    &HashMap::new(),
                )
            },
        );

        let local = rows.iter().find(|row| row.name == "Renamed").unwrap();
        assert!(local.is_local);
        assert_eq!(local.rank_label, "Champion I");
        assert_eq!(local.mmr, Some(1234));
    }

    #[test]
    fn dashboard_rows_do_not_attach_history_to_local_player() {
        let config = Config::default();
        let local = player("Local", 0, 10, true);
        let local_key = player_key(&local).unwrap().as_str().to_string();
        let mut history = HashMap::new();
        history.insert(
            local_key,
            PlayerHistorySummary {
                games_with: 12,
                games_against: 3,
                ..Default::default()
            },
        );

        let rows = build_dashboard_rows(
            vec![local],
            rows_context(&config, SessionMode::Twos, Some(0), false, None, &history),
        );

        let local = rows.iter().find(|row| row.name == "Local").unwrap();
        assert!(local.is_local);
        assert!(local.history_summary.is_none());
    }

    #[test]
    fn unranked_rank_rating_label_keeps_mmr_visible() {
        assert_eq!(rank_rating_label("Unranked", Some(944)), "MMR 944");
        assert_eq!(rank_rating_label("Diamond II", Some(944)), "(944)");
        assert_eq!(rank_rating_label("Unranked", None), "-");
    }

    #[test]
    fn avg_mmr_label_uses_checked_ranked_player_count() {
        assert_eq!(
            avg_mmr_label(TeamComparison {
                mmr_total: 2400,
                ranked_players: 2,
                ..Default::default()
            }),
            "1200"
        );
        assert_eq!(
            avg_mmr_label(TeamComparison {
                mmr_total: 2400,
                ranked_players: 0,
                ..Default::default()
            }),
            "--"
        );
        assert_eq!(
            avg_mmr_label(TeamComparison {
                mmr_total: 2400,
                ranked_players: i32::MAX as u32 + 1,
                ..Default::default()
            }),
            "--"
        );
    }

    #[test]
    fn comparison_edge_label_handles_full_u32_range() {
        assert_eq!(
            comparison_edge_label(u32::MAX, 0),
            (
                format!("Blue +{}", u32::MAX),
                egui::Color32::from_rgb(110, 185, 245)
            )
        );
        assert_eq!(
            comparison_edge_label(0, u32::MAX),
            (
                format!("Orange +{}", u32::MAX),
                egui::Color32::from_rgb(245, 160, 95)
            )
        );
        assert_eq!(
            comparison_edge_label(7, 7),
            ("Even".to_string(), egui::Color32::from_gray(145))
        );
    }

    #[test]
    fn rounded_percent_uses_integer_rounding_and_handles_large_counts() {
        assert_eq!(rounded_percent(0, 0), 0);
        assert_eq!(rounded_percent(1, 3), 33);
        assert_eq!(rounded_percent(2, 3), 67);
        assert_eq!(rounded_percent(1, 2), 50);
        assert_eq!(rounded_percent(u32::MAX, u32::MAX), 100);
        assert_eq!(win_rate(u32::MAX, u32::MAX), 50);
    }

    #[test]
    fn short_match_id_keeps_first_eight_chars() {
        assert_eq!(short_match_id("abcdefghi"), "abcdefgh");
    }
}
