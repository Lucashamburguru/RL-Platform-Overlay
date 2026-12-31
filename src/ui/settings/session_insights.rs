//! Analysis of completed live games for this app run. Reads immutable snapshots only.
use crate::session::{MatchResult, SessionGame, SessionMode};
use crate::state::{AppState, LocalMmrState};
use eframe::egui::{self, Align2, Color32 as Color, FontId, Rect, Stroke, Ui, pos2, vec2};
use std::{collections::BTreeSet, sync::Arc};

const WIN: Color = Color::from_rgb(84, 222, 182);
const LOSS: Color = Color::from_rgb(255, 131, 122);
const BLUE: Color = Color::from_rgb(117, 176, 255);
const MUTED: Color = Color::from_rgb(164, 179, 202);
const INK: Color = Color::from_rgb(235, 241, 250);
const PANEL: Color = Color::from_rgb(26, 32, 44);
fn color(result: MatchResult) -> Color {
    match result {
        MatchResult::Win => WIN,
        MatchResult::Loss => LOSS,
        _ => MUTED,
    }
}
fn signed(n: i64) -> String {
    if n > 0 {
        format!("+{n}")
    } else {
        n.to_string()
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Metric {
    #[default]
    Record,
    Score,
    Goals,
    Assists,
    Saves,
    Shots,
    Touches,
    Demos,
    Damage,
    For,
    Against,
}
const METRICS: [Metric; 11] = [
    Metric::Record,
    Metric::Score,
    Metric::Goals,
    Metric::Assists,
    Metric::Saves,
    Metric::Shots,
    Metric::Touches,
    Metric::Demos,
    Metric::Damage,
    Metric::For,
    Metric::Against,
];
impl Metric {
    fn label(self) -> &'static str {
        match self {
            Self::Record => "Wins minus losses",
            Self::Score => "Points",
            Self::Goals => "Goals",
            Self::Assists => "Assists",
            Self::Saves => "Saves",
            Self::Shots => "Shots",
            Self::Touches => "Touches",
            Self::Demos => "Demos",
            Self::Damage => "Damage",
            Self::For => "Team goals",
            Self::Against => "Conceded",
        }
    }
    fn value(self, g: &SessionGame) -> Option<i64> {
        if self == Self::Record {
            return match g.result {
                MatchResult::Win => Some(1),
                MatchResult::Loss => Some(-1),
                _ => None,
            };
        }
        if g.mode.is_free_for_all() && matches!(self, Self::For | Self::Against) {
            return None;
        }
        Some(i64::from(match self {
            Self::For => g.goals_for,
            Self::Against => g.goals_against,
            Self::Score => g.stats?.score,
            Self::Goals => g.stats?.goals,
            Self::Assists => g.stats?.assists,
            Self::Saves => g.stats?.saves,
            Self::Shots => g.stats?.shots,
            Self::Touches => g.stats?.touches,
            Self::Demos => g.stats?.demos,
            Self::Damage => g.stats?.damage?,
            Self::Record => unreachable!(),
        }))
    }
}

#[derive(Clone, Default)]
struct Options {
    mode: Option<SessionMode>,
    metric: Metric,
}
type Games<'a> = [(usize, &'a SessionGame)];

#[derive(Default)]
struct Summary {
    wins: usize,
    losses: usize,
    streak: i64,
    best: i64,
    diff: i64,
}
fn summarize(games: &Games<'_>) -> Summary {
    let mut s = Summary::default();
    for (_, g) in games {
        match g.result {
            MatchResult::Win => {
                s.wins += 1;
                s.streak = s.streak.max(0) + 1;
                s.best = s.best.max(s.streak);
            }
            MatchResult::Loss => {
                s.losses += 1;
                s.streak = s.streak.min(0) - 1;
            }
            _ => continue,
        }
        s.diff += i64::from(g.goals_for) - i64::from(g.goals_against);
    }
    s
}
fn average(games: &Games<'_>, metric: Metric, result: MatchResult) -> (Option<f64>, usize) {
    let (sum, n) = games
        .iter()
        .filter(|(_, g)| g.result == result)
        .filter_map(|(_, g)| metric.value(g))
        .fold((0., 0usize), |(s, n), v| (s + v as f64, n + 1));
    ((n > 0).then(|| sum / n as f64), n)
}

pub(crate) fn render(ui: &mut Ui, state: &Arc<AppState>) {
    let session = state.game.session.load();
    let ratings = state.mmr.local_mmr.load();
    let enabled = state.system.config.load().show_lobby_ranks;
    let id = ui.make_persistent_id("session_analysis");
    let mut options = ui.data(|d| d.get_temp::<Options>(id)).unwrap_or_default();
    let modes = session
        .games
        .iter()
        .map(|g| g.mode)
        .collect::<BTreeSet<_>>();
    ui.horizontal_wrapped(|ui| {
        ui.label(egui::RichText::new("Session").strong().size(20.).color(INK));
        ui.colored_label(MUTED, "Since launch");
        egui::ComboBox::from_id_salt("session_mode")
            .width(124.)
            .selected_text(options.mode.map_or("All modes", SessionMode::label))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut options.mode, None, "All modes");
                for &mode in &modes {
                    ui.selectable_value(&mut options.mode, Some(mode), mode.label());
                }
            });
        if ui
            .add_enabled(
                enabled && !ratings.fetching && state.game.local_player_identity.load().is_known(),
                egui::Button::new(if ratings.fetching {
                    "Refreshing…"
                } else {
                    "Refresh MMR"
                }),
            )
            .on_disabled_hover_text("Enable lobby ranks and connect your local account first.")
            .clicked()
        {
            crate::mmr::start_local_mmr_refresh(state.clone());
        }
    });
    let games: Vec<_> = session
        .games
        .iter()
        .enumerate()
        .filter(|(_, g)| options.mode.is_none_or(|m| g.mode == m))
        .collect();
    let s = summarize(&games);
    let decided = s.wins + s.losses;
    ui.add_space(4.);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 69.), egui::Sense::hover());
    let width = (rect.width() - 21.) / 4.;
    let streak = match s.streak.cmp(&0) {
        std::cmp::Ordering::Greater => format!("{} W", s.streak),
        std::cmp::Ordering::Less => format!("{} L", -s.streak),
        _ => "—".into(),
    };
    for (i, (label, value, tint)) in [
        ("Record", format!("{}W   {}L", s.wins, s.losses), INK),
        (
            "Win rate",
            if decided == 0 {
                "—".to_string()
            } else {
                format!("{:.1}%", 100. * s.wins as f64 / decided as f64)
            },
            WIN,
        ),
        (
            "Current streak",
            streak,
            if s.streak < 0 { LOSS } else { WIN },
        ),
        (
            "Goal difference",
            if decided > 0 {
                signed(s.diff)
            } else {
                "—".into()
            },
            BLUE,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let r = Rect::from_min_size(
            rect.min + vec2(i as f32 * (width + 7.), 0.),
            vec2(width, rect.height()),
        );
        let p = ui.painter_at(r);
        p.rect_filled(r, 7., PANEL);
        p.text(
            r.min + vec2(11., 9.),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(12.),
            MUTED,
        );
        p.text(
            r.min + vec2(11., 29.),
            Align2::LEFT_TOP,
            value,
            FontId::proportional(if width < 135. { 18. } else { 23. }),
            tint,
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            MUTED,
            format!(
                "{} games    ·    Best win streak  {}    ·    Overtime  {}",
                games.len(),
                s.best,
                games.iter().filter(|(_, g)| g.overtime).count()
            ),
        );
        if games.len() > decided {
            ui.weak(format!("{} without a W/L result", games.len() - decided));
        }
    });
    ui.separator();
    mmr(ui, &ratings, enabled, options.mode, &modes, &session.games);
    if games.is_empty() {
        ui.add_space(12.);
        ui.strong("Waiting for a completed match");
        ui.label("Play a live match with the Stats API connected. Your results, trends and win/loss averages will appear here.");
        ui.weak("Watching a replay does not add a match.");
        ui.data_mut(|d| d.insert_temp(id, options));
        return;
    }
    if !games.iter().any(|(_, g)| options.metric.value(g).is_some()) {
        options.metric = METRICS
            .into_iter()
            .find(|m| games.iter().any(|(_, g)| m.value(g).is_some()))
            .unwrap_or_default();
    }
    ui.add_space(3.);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Match trend")
                .strong()
                .size(15.)
                .color(INK),
        );
        egui::ComboBox::from_id_salt("trend_metric")
            .width(155.)
            .selected_text(options.metric.label())
            .show_ui(ui, |ui| {
                for metric in METRICS {
                    if metric == Metric::Record
                        || games.iter().any(|(_, g)| metric.value(g).is_some())
                    {
                        ui.selectable_value(&mut options.metric, metric, metric.label());
                    }
                }
            });
        ui.colored_label(WIN, "Win");
        ui.colored_label(LOSS, "Loss");
    });
    trend(ui, &games, options.metric);
    ui.add_space(3.);
    compare(ui, &games);
    ui.collapsing("Match log", |ui| {
        for (index, g) in games.iter().rev() {
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("#{}", index + 1));
                ui.colored_label(color(g.result), g.result.label());
                ui.label(g.mode.label());
                if !g.mode.is_free_for_all() {
                    ui.strong(format!("{} – {}", g.goals_for, g.goals_against));
                }
                if g.overtime {
                    ui.label("OT");
                }
                if g.early_leave {
                    ui.weak("Left early");
                }
                if let Some(s) = g.stats {
                    ui.weak(format!(
                        "{} pts   {} G   {} A   {} saves   {} shots",
                        s.score, s.goals, s.assists, s.saves, s.shots
                    ));
                }
            });
        }
    });
    ui.data_mut(|d| d.insert_temp(id, options));
}

const REWARD_TIERS: [&str; 9] = [
    "Unranked",
    "Bronze",
    "Silver",
    "Gold",
    "Platinum",
    "Diamond",
    "Champion",
    "Grand Champion",
    "Supersonic Legend",
];

fn season_rewards(ui: &mut Ui, rewards: Option<crate::mmr::SeasonRewards>) {
    let Some(reward) = rewards else {
        ui.weak("No season reward progress reported yet")
            .on_hover_text(
                "Try Refresh MMR after a ranked match. Some providers omit season rewards.",
            );
        return;
    };
    let level = usize::from(reward.level);
    let Some(earned) = REWARD_TIERS.get(level) else {
        return;
    };
    egui::Frame::new().fill(PANEL).corner_radius(7.).inner_margin(10.).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.strong("Season rewards");
            ui.colored_label(WIN, *earned);
            if let Some(next) = REWARD_TIERS.get(level + 1) {
                ui.colored_label(MUTED, format!("{} / 10 wins toward {next}", reward.wins));
            } else {
                ui.colored_label(WIN, "All tiers earned");
            }
        });
        if let Some(next) = REWARD_TIERS.get(level + 1) {
            ui.add(egui::ProgressBar::new(f32::from(reward.wins) / 10.).desired_height(6.).fill(BLUE))
                .on_hover_text(format!("Win competitive matches at {next} or higher. Progress is shared across playlists."));
        }
    });
    ui.add_space(4.);
}

// Display bands centered on the sample median of 3.500 Sigma.
// Use fixed cutoffs so adding a playlist cannot change another playlist's label.
fn stickiness_level(sigma_milli: u32) -> (&'static str, Color) {
    match sigma_milli {
        ..=3000 => ("High", WIN),
        3001..=4000 => ("Medium", INK),
        _ => ("Low", BLUE),
    }
}

fn stickiness_rows(snapshot: &crate::mmr::MmrSnapshot) -> Vec<(u32, SessionMode)> {
    let mut rows = [
        SessionMode::Ones,
        SessionMode::Twos,
        SessionMode::Threes,
        SessionMode::Quads,
        SessionMode::Hoops,
        SessionMode::Rumble,
        SessionMode::Dropshot,
        SessionMode::Snowday,
    ]
    .into_iter()
    .filter_map(|mode| {
        let sigma = *snapshot.sigma_milli.get(&mode.ranked_playlist_id()?)?;
        Some((sigma, mode))
    })
    .collect::<Vec<_>>();
    rows.sort_unstable();
    rows
}

fn stickiness(ui: &mut Ui, snapshot: &crate::mmr::MmrSnapshot) {
    let rows = stickiness_rows(snapshot);
    if !rows.is_empty() {
        ui.collapsing("How sticky is my MMR?", |ui| stickiness_table(ui, rows));
    }
}

fn stickiness_table(ui: &mut Ui, rows: Vec<(u32, SessionMode)>) {
    ui.colored_label(MUTED, "Lower Sigma means higher stickiness. Your MMR usually changes less, depending on the matchup.");
    egui::Grid::new("session_sigma").spacing([16., 4.]).show(ui, |ui| {
            ui.colored_label(MUTED, "Playlist");
            ui.colored_label(MUTED, "Stickiness");
            ui.colored_label(MUTED, "Sigma");
            ui.end_row();
            for (value, mode) in rows {
                let (label, color) = stickiness_level(value);
                ui.strong(mode.label());
                ui.colored_label(color, label).on_hover_text(
                    "Estimated stickiness by Sigma\nHigh  ≤ 3.000\nMedium  3.001–4.000\nLow  > 4.000",
                );
                ui.monospace(format!("{:.3}", f64::from(value) / 1000.));
                ui.end_row();
            }
        });
}

fn mmr(
    ui: &mut Ui,
    ratings: &LocalMmrState,
    enabled: bool,
    mode: Option<SessionMode>,
    modes: &BTreeSet<SessionMode>,
    games: &[SessionGame],
) {
    if !enabled {
        ui.weak("Enable lobby ranks to track session MMR.");
        return;
    }
    if !ratings.error.is_empty() {
        ui.add(
            egui::Label::new("MMR refresh failed or on cooldown. Showing last available readings.")
                .truncate(),
        )
        .on_hover_text(&ratings.error);
    }
    if let Some(snapshot) = &ratings.current {
        season_rewards(ui, snapshot.rewards);
    }
    let mut shown = false;
    for &m in modes {
        if mode.is_some_and(|v| v != m) {
            continue;
        }
        let Some(id) = m.ranked_playlist_id() else {
            continue;
        };
        shown = true;
        let response = ui.horizontal_wrapped(|ui| {
            ui.strong(format!("Ranked {} MMR", m.label()));
            let Some(r) = ratings.session_ratings.get(&id) else {
                ui.weak("Waiting for rating");
                return;
            };
            if r.readings == 1 {
                ui.label(format!("{}    ·    First reading", r.start));
            } else {
                let delta = i64::from(r.latest) - i64::from(r.start);
                ui.colored_label(MUTED, format!("{}  to  {}", r.start, r.latest));
                ui.colored_label(
                    if delta > 0 {
                        WIN
                    } else if delta < 0 {
                        LOSS
                    } else {
                        MUTED
                    },
                    egui::RichText::new(signed(delta)).strong(),
                );
            }
            if let Some(value) = ratings.current.as_ref().and_then(|s| s.sigma_milli.get(&id)) {
                let (level, color) = stickiness_level(*value);
                ui.colored_label(color, format!("Sigma {:.3}", f64::from(*value) / 1000.))
                    .on_hover_text(format!("{level} stickiness. Lower Sigma means stickier MMR. Expand the comparison below to see all ranked playlists."));
            }
            if games
                .iter()
                .take(r.first_after as usize)
                .any(|g| g.mode == m)
            {
                ui.weak(format!("Since game {}", r.first_after));
            }
            if games
                .iter()
                .skip(r.last_after as usize)
                .any(|g| g.mode == m)
            {
                ui.weak("Awaiting update");
            }
        });
        response.response.on_hover_text("First to latest rating for this playlist and account. Provider updates may lag behind results.");
    }
    if let Some(snapshot) = &ratings.current {
        stickiness(ui, snapshot);
    }
    if !shown {
        ui.weak(if games.is_empty() {
            "Ranked MMR will appear by playlist after you play."
        } else {
            "No ranked MMR for these modes."
        });
    }
}

fn trend(ui: &mut Ui, games: &Games<'_>, metric: Metric) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 141.), egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 7., PANEL);
    let mut running = 0;
    let values: Vec<_> = games
        .iter()
        .map(|(_, g)| {
            let n = metric.value(g)?;
            if metric == Metric::Record {
                running += n;
                Some(running)
            } else {
                Some(n)
            }
        })
        .collect();
    let low = values.iter().flatten().copied().min().unwrap_or(0).min(0);
    let high = values
        .iter()
        .flatten()
        .copied()
        .max()
        .unwrap_or(1)
        .max(if low < 0 { 0 } else { 1 });
    let graph = Rect::from_min_max(rect.min + vec2(42., 15.), rect.max - vec2(13., 34.));
    let y = |n: i64| graph.bottom() - graph.height() * (n - low) as f32 / (high - low) as f32;
    for n in [low, high] {
        p.text(
            pos2(graph.left() - 8., y(n)),
            Align2::RIGHT_CENTER,
            n.to_string(),
            FontId::monospace(11.),
            MUTED,
        );
        p.line_segment(
            [pos2(graph.left(), y(n)), pos2(graph.right(), y(n))],
            Stroke::new(1., Color::from_white_alpha(23)),
        );
    }
    p.line_segment(
        [pos2(graph.left(), y(0)), pos2(graph.right(), y(0))],
        Stroke::new(1., Color::from_white_alpha(65)),
    );
    let step = graph.width() / games.len() as f32;
    let hover = response
        .hover_pos()
        .map(|pos| (((pos.x - graph.left()) / step) as usize).min(games.len() - 1));
    let mut previous = if metric == Metric::Record {
        Some(pos2(graph.left(), y(0)))
    } else {
        None
    };
    for (i, (&(index, g), &value)) in games.iter().zip(&values).enumerate() {
        let x = graph.left() + (i as f32 + 0.5) * step;
        let tint = color(g.result);
        let center = pos2(x, rect.bottom() - 15.);
        let badge = Rect::from_center_size(center, vec2((step - 3.).clamp(1., 48.), 18.));
        p.rect_filled(badge, 4., tint.gamma_multiply(0.21));
        if step > 19. {
            p.text(
                center,
                Align2::CENTER_CENTER,
                match g.result {
                    MatchResult::Win => "W",
                    MatchResult::Loss => "L",
                    _ => "–",
                },
                FontId::proportional(12.),
                tint,
            );
        }
        if hover == Some(i) {
            p.line_segment(
                [pos2(x, graph.top()), pos2(x, graph.bottom())],
                Stroke::new(1., MUTED),
            );
            response.clone().on_hover_text(format!(
                "Game {} · {} · {}\n{}  {}",
                index + 1,
                g.mode.label(),
                g.result.label(),
                metric.label(),
                value.map_or("—".to_string(), |v| v.to_string())
            ));
        }
        let point = value.map(|v| pos2(x, y(v)));
        if let Some(pt) = point {
            if let Some(last) = previous {
                p.line_segment([last, pt], Stroke::new(2., BLUE));
            }
            p.circle(
                pt,
                if hover == Some(i) { 5.5 } else { 3.8 },
                tint,
                Stroke::new(1., PANEL),
            );
        }
        previous = point;
    }
}

fn compare(ui: &mut Ui, games: &Games<'_>) {
    ui.label(
        egui::RichText::new("Per-game averages")
            .strong()
            .size(15.)
            .color(INK),
    );
    let count = |result| {
        games
            .iter()
            .filter(|(_, g)| g.result == result && g.stats.is_some())
            .count()
    };
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 17.), egui::Sense::hover());
    for (pos, anchor, result) in [
        (head.left_center(), Align2::LEFT_CENTER, MatchResult::Win),
        (head.right_center(), Align2::RIGHT_CENTER, MatchResult::Loss),
    ] {
        ui.painter().text(
            pos,
            anchor,
            format!(
                "{}  ·  {} with stats",
                if result == MatchResult::Loss {
                    "Losses"
                } else {
                    "Wins"
                },
                count(result)
            ),
            FontId::proportional(13.),
            color(result),
        );
    }
    for metric in METRICS.into_iter().skip(1) {
        let sides =
            [MatchResult::Win, MatchResult::Loss].map(|result| average(games, metric, result));
        if sides.iter().all(|(_, n)| *n == 0) {
            continue;
        }
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), 17.), egui::Sense::hover());
        let p = ui.painter_at(rect);
        let mid = rect.center();
        p.text(
            mid,
            Align2::CENTER_CENTER,
            metric.label(),
            FontId::proportional(12.),
            INK,
        );
        let max = sides
            .iter()
            .filter_map(|(v, _)| *v)
            .fold(0.0, f64::max)
            .max(0.001);
        for ((value, _), sign, tint) in [(sides[0], -1., WIN), (sides[1], 1., LOSS)] {
            let from = mid + vec2(sign * 54., 0.);
            let length = (rect.width() / 2. - 110.).max(0.);
            let to = |n| from + vec2(sign * length * n, 0.);
            p.line_segment([from, to(1.)], Stroke::new(6., PANEL));
            if let Some(v) = value {
                p.line_segment([from, to((v / max) as f32)], Stroke::new(6., tint));
            }
            p.text(
                to(1.) + vec2(sign * 9., 0.),
                if sign < 0. {
                    Align2::RIGHT_CENTER
                } else {
                    Align2::LEFT_CENTER
                },
                value.map_or("—".into(), |v| format!("{v:.1}")),
                FontId::monospace(12.),
                INK,
            );
        }
        response.on_hover_text(format!(
            "{} wins · {} losses with this stat",
            sides[0].1, sides[1].1
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmr::{MmrPlaylistSnapshot, MmrSnapshot};
    use crate::session::PersonalStats;
    fn sample() -> Vec<SessionGame> {
        [
            true, false, true, true, false, false, true, true, false, true, true, true,
        ]
        .into_iter()
        .enumerate()
        .map(|(i, win)| {
            let n = i as u32;
            SessionGame {
                mode: if i % 4 == 0 {
                    SessionMode::Hoops
                } else {
                    SessionMode::Twos
                },
                result: if win {
                    MatchResult::Win
                } else {
                    MatchResult::Loss
                },
                overtime: i % 5 == 0,
                early_leave: false,
                goals_for: if win { 3 + n % 3 } else { n % 3 },
                goals_against: if win { 1 + n % 2 } else { 3 + n % 2 },
                stats: Some(PersonalStats {
                    score: if win { 380 + n * 22 } else { 210 + n * 11 },
                    goals: if win { 1 + n % 3 } else { n % 2 },
                    assists: n % 3,
                    saves: if win { 1 } else { 3 },
                    shots: n % 5 + 2,
                    touches: n + 12,
                    demos: n % 2,
                    damage: None,
                }),
            }
        })
        .collect()
    }
    fn snapshot(rating: i32) -> MmrSnapshot {
        let mut s = MmrSnapshot {
            current_season: Some(3),
            rewards: Some(crate::mmr::SeasonRewards { level: 5, wins: 7 }),
            sigma_milli: std::collections::HashMap::from([(11, 3500), (27, 4123)]),
            ..Default::default()
        };
        for (id, value) in [(11, rating), (27, 2100 - rating)] {
            s.playlists.insert(
                id,
                MmrPlaylistSnapshot {
                    name: String::new(),
                    rating: value,
                    matches: None,
                    tier_name: String::new(),
                },
            );
        }
        s
    }
    #[test]
    fn session_insights_averages_and_streaks() {
        let mut games = sample();
        games[1].stats = None;
        let rows = games.iter().enumerate().collect::<Vec<_>>();
        let s = summarize(&rows);
        assert_eq!((s.wins, s.losses, s.streak, s.best), (8, 4, 3, 3));
        assert_eq!(
            average(&rows, Metric::Saves, MatchResult::Loss),
            (Some(3.), 3)
        );
        assert_eq!(
            average(&rows, Metric::Saves, MatchResult::Win),
            (Some(1.), 8)
        );
        assert_eq!(average(&rows, Metric::Damage, MatchResult::Win), (None, 0));
    }
    #[test]
    fn session_insights_baseline_survives_refreshes_and_resets_for_new_season() {
        let mut r = LocalMmrState::default();
        for (i, n) in [1100, 1111, 1128].into_iter().enumerate() {
            r.observe_ratings(&snapshot(n), i as u32);
        }
        assert_eq!(r.session_ratings[&11].start, 1100);
        assert_eq!(r.session_ratings[&11].latest, 1128);
        assert_eq!(r.session_ratings[&27].latest, 972);
        let mut s = snapshot(900);
        s.current_season = Some(4);
        r.observe_ratings(&s, 3);
        assert_eq!(r.session_ratings[&11].start, 900);
    }

    #[test]
    fn reward_status_handles_unavailable_and_top_tier() {
        for (rewards, expected) in [
            (None, "No season reward progress reported yet"),
            (
                Some(crate::mmr::SeasonRewards { level: 0, wins: 0 }),
                "0 / 10 wins toward Bronze",
            ),
            (
                Some(crate::mmr::SeasonRewards { level: 8, wins: 0 }),
                "All tiers earned",
            ),
        ] {
            let ctx = egui::Context::default();
            let output =
                crate::ui::review_renderer::run_ui(&ctx, egui::RawInput::default(), |root| {
                    egui::CentralPanel::default().show(root, |ui| season_rewards(ui, rewards));
                });
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == expected)), "missing {expected}");
        }
    }

    #[test]
    fn stickiness_boundaries() {
        for (sigma, expected) in [
            (3000, "High"),
            (3001, "Medium"),
            (4000, "Medium"),
            (4001, "Low"),
        ] {
            assert_eq!(stickiness_level(sigma).0, expected);
        }
    }

    #[test]
    fn stickiness_labels_every_playlist_including_ties() {
        let ctx = egui::Context::default();
        let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
        let mut ratings = snapshot(1100);
        ratings.sigma_milli = [(10, 2000), (11, 2000), (13, 3500), (27, 8000)].into();
        let size = [400., 240.];
        for frame in 0..3 {
            let output = crate::ui::review_renderer::run_ui(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size.into())),
                    ..Default::default()
                },
                |root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        crate::ui::common::settings_style(ui);
                        stickiness_table(ui, stickiness_rows(&ratings));
                        assert!(ui.min_rect().right() <= size[0]);
                    });
                },
            );
            if frame == 2 {
                let labels: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        if let egui::epaint::Shape::Text(text) = &shape.shape {
                            Some(text.galley.text())
                        } else {
                            None
                        }
                    })
                    .filter(|label| matches!(*label, "High" | "Medium" | "Low"))
                    .collect();
                assert_eq!(labels, ["High", "High", "Medium", "Low"]);
            }
            let path = std::env::var_os("RL_VIEWER_PREVIEW")
                .filter(|_| frame == 2)
                .map(|dir| std::path::Path::new(&dir).join("stickiness.png"));
            renderer.capture(&ctx, &output, size, path.as_deref());
        }
    }

    #[tokio::test]
    async fn session_insights_layout() {
        let state = AppState::new();
        state.update_config(|c| c.show_lobby_ranks = true);
        let mut session = crate::session::SessionState::default();
        session.games = Arc::new(sample());
        state.game.session.store(Arc::new(session));
        let mut ratings = LocalMmrState::default();
        ratings.observe_ratings(&snapshot(1100), 0);
        ratings.observe_ratings(&snapshot(1128), 12);
        ratings.current = Some(snapshot(1128));
        state.mmr.local_mmr.store(Arc::new(ratings));
        for (w, h) in [(640., 600.), (760., 820.), (1100., 820.)] {
            let ctx = egui::Context::default();
            let mut renderer = crate::ui::review_renderer::ReviewRenderer::default();
            for i in 0..3 {
                let output = crate::ui::review_renderer::run_ui(
                    &ctx,
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h))),
                        ..Default::default()
                    },
                    |root| {
                        egui::CentralPanel::default().show(root, |ui| {
                            crate::ui::common::settings_style(ui);
                            let mut tab = super::super::SettingsTab::Session;
                            super::super::render_settings_tabs(ui, &mut tab, false);
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                render(ui, &state);
                                assert!(ui.min_rect().right() <= w);
                            });
                        });
                    },
                );
                if i == 2 {
                    for expected in [
                        "7 / 10 wins toward Champion",
                        "Sigma 3.500",
                        "Sigma 4.123",
                        "How sticky is my MMR?",
                    ] {
                        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::epaint::Shape::Text(text) if text.galley.text() == expected)), "missing {expected}");
                    }
                }
                let path = std::env::var_os("RL_VIEWER_PREVIEW")
                    .filter(|_| i == 2)
                    .map(|dir| std::path::Path::new(&dir).join(format!("session-{w}.png")));
                renderer.capture(&ctx, &output, [w, h], path.as_deref());
            }
        }
    }
}
