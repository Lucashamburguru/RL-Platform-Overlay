use crate::json_utils::{
    bool_field, checked_u8, decode_json_string_value, number_field, number_field_u8,
    number_field_u32, string_field,
};
use crate::state::standard_team;
use crate::stats_api_parser::{
    ResultSignature, result_from_score, result_from_winner, team_scores,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum SessionOverlayDisplay {
    #[default]
    Compact,
    Expanded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MatchResult {
    #[default]
    Unknown,
    Win,
    Loss,
}

impl MatchResult {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Win => "Win",
            Self::Loss => "Loss",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionMode {
    Ones,
    Twos,
    Threes,
    Hoops,
    Dropshot,
    Snowday,
    Knockout,
    BulletBall,
    Quads,
    Rumble,
    Heatseeker,
    OtherPlaylist(i64),
    Freeplay,
    #[default]
    Unknown,
}

// Known public modes only; container IDs (private, tournament, training), unknown
// IDs and internal codenames intentionally fall through to payload hints.
// https://bakkesplugins.com/wiki/bakkesmod-sdk/code-snippets/playlist-id
// Legacy Solo Standard (12): python-rocket-league's rlapi.constants.
// Bullet Ball (92): observed Stats API capture, confirmed by the player.
const PLAYLIST_MODES: &[(i64, SessionMode, &str, &str)] = &[
    (1, SessionMode::Ones, "1v1", "ones"),
    (2, SessionMode::Twos, "2v2", "twos"),
    (3, SessionMode::Threes, "3v3", "threes"),
    (4, SessionMode::Quads, "4v4", "quads"),
    (10, SessionMode::Ones, "1v1", "ones"),
    (11, SessionMode::Twos, "2v2", "twos"),
    (12, SessionMode::Threes, "3v3", "threes"),
    (13, SessionMode::Threes, "3v3", "threes"),
    (15, SessionMode::Snowday, "Snow Day", "snowday"),
    (
        16,
        SessionMode::OtherPlaylist(16),
        "Rocket Labs",
        "rocket_labs",
    ),
    (17, SessionMode::Hoops, "Hoops", "hoops"),
    (18, SessionMode::Rumble, "Rumble", "rumble"),
    (23, SessionMode::Dropshot, "Dropshot", "dropshot"),
    (27, SessionMode::Hoops, "Hoops", "hoops"),
    (28, SessionMode::Rumble, "Rumble", "rumble"),
    (29, SessionMode::Dropshot, "Dropshot", "dropshot"),
    (30, SessionMode::Snowday, "Snow Day", "snowday"),
    (
        31,
        SessionMode::OtherPlaylist(31),
        "Ghost Hunt",
        "ghost_hunt",
    ),
    (
        32,
        SessionMode::OtherPlaylist(32),
        "Beach Ball",
        "beach_ball",
    ),
    (
        33,
        SessionMode::OtherPlaylist(33),
        "Spike Rush",
        "spike_rush",
    ),
    (
        35,
        SessionMode::OtherPlaylist(16),
        "Rocket Labs",
        "rocket_labs",
    ),
    (
        37,
        SessionMode::OtherPlaylist(37),
        "Dropshot Rumble",
        "dropshot_rumble",
    ),
    (38, SessionMode::Heatseeker, "Heatseeker", "heatseeker"),
    (
        41,
        SessionMode::OtherPlaylist(41),
        "Boomer Ball",
        "boomer_ball",
    ),
    (43, SessionMode::Heatseeker, "Heatseeker", "heatseeker"),
    (
        44,
        SessionMode::OtherPlaylist(44),
        "Winter Breakaway",
        "winter_breakaway",
    ),
    (46, SessionMode::OtherPlaylist(46), "Gridiron", "gridiron"),
    (
        47,
        SessionMode::OtherPlaylist(47),
        "Super Cube",
        "super_cube",
    ),
    (
        48,
        SessionMode::OtherPlaylist(48),
        "Tactical Rumble",
        "tactical_rumble",
    ),
    (
        49,
        SessionMode::OtherPlaylist(49),
        "Spring Loaded",
        "spring_loaded",
    ),
    (
        50,
        SessionMode::OtherPlaylist(50),
        "Speed Demon",
        "speed_demon",
    ),
    (
        52,
        SessionMode::OtherPlaylist(52),
        "Gotham City Rumble",
        "gotham_city_rumble",
    ),
    (54, SessionMode::Knockout, "Knockout", "knockout"),
    (61, SessionMode::Quads, "4v4", "quads"),
    (
        68,
        SessionMode::OtherPlaylist(68),
        "G-Force Frenzy",
        "g_force_frenzy",
    ),
    (73, SessionMode::Freeplay, "Freeplay", "freeplay"),
    (88, SessionMode::OtherPlaylist(88), "Jump Jam", "jump_jam"),
    (92, SessionMode::BulletBall, "Bullet Ball", "bullet_ball"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionModeSource {
    PlaylistId,
    LogPlaylistId,
    PlaylistMetadata,
    MapIdentifier,
    TeamCapacity,
    ActivePlayerCount,
    PlayerCount,
    PreviousLocked,
    FreeplayShape,
    #[default]
    Unknown,
}

impl SessionModeSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::PlaylistId => "playlist_id",
            Self::LogPlaylistId => "launch_log_playlist_id",
            Self::PlaylistMetadata => "playlist_metadata",
            Self::MapIdentifier => "map_identifier",
            Self::TeamCapacity => "team_capacity",
            Self::ActivePlayerCount => "active_player_count",
            Self::PlayerCount => "player_count",
            Self::PreviousLocked => "previous_locked",
            Self::FreeplayShape => "freeplay_shape",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn is_more_authoritative_than(self, other: Self) -> bool {
        self.authority() > other.authority()
    }

    pub(crate) fn is_playlist(self) -> bool {
        matches!(
            self,
            Self::PlaylistId | Self::PlaylistMetadata | Self::LogPlaylistId
        )
    }

    fn authority(self) -> u8 {
        match self {
            Self::PlaylistId => 8,
            Self::LogPlaylistId => 6,
            Self::PlaylistMetadata => 7,
            Self::MapIdentifier => 5,
            Self::TeamCapacity => 4,
            Self::ActivePlayerCount => 3,
            Self::PlayerCount => 2,
            Self::PreviousLocked => 1,
            Self::FreeplayShape => 9,
            Self::Unknown => 0,
        }
    }
}

impl SessionMode {
    pub(crate) fn is_free_for_all(self) -> bool {
        matches!(self, Self::BulletBall | Self::Knockout)
    }

    pub(crate) fn from_playlist_id(id: i64) -> Option<Self> {
        PLAYLIST_MODES
            .iter()
            .find(|entry| entry.0 == id)
            .map(|entry| entry.1)
    }

    pub(crate) fn ranked_playlist_id(self) -> Option<i32> {
        match self {
            Self::Ones => Some(10),
            Self::Twos => Some(11),
            Self::Threes => Some(13),
            Self::Hoops => Some(27),
            Self::Rumble => Some(28),
            Self::Dropshot => Some(29),
            Self::Snowday => Some(30),
            Self::Quads => Some(61),
            _ => None,
        }
    }

    pub(crate) fn other_playlist_key(self) -> &'static str {
        PLAYLIST_MODES
            .iter()
            .find(|entry| entry.1 == self)
            .map_or("unknown", |entry| entry.3)
    }

    #[cfg(test)]
    fn validate_playlist_table() {
        let mut ids = std::collections::HashSet::new();
        for &(id, mode, _, _) in PLAYLIST_MODES {
            assert!(ids.insert(id), "duplicate playlist {id}");
            assert_eq!(Self::from_playlist_id(id), Some(mode));
            assert_eq!(Self::from_hint(mode.label()), Some(mode));
        }
        for id in [-2, 0, 6, 8, 9, 19, 22, 24, 26, 34, 999] {
            assert_eq!(Self::from_playlist_id(id), None);
        }
    }

    pub fn infer(arena: Option<&str>, player_count: Option<usize>) -> Self {
        arena
            .and_then(Self::from_hint)
            .or_else(|| player_count.map(Self::from_player_count))
            .unwrap_or(Self::Unknown)
    }

    fn from_player_count(player_count: usize) -> Self {
        match player_count {
            0 | 1 => Self::Unknown,
            2 => Self::Ones,
            3..=4 => Self::Twos,
            _ => Self::Threes,
        }
    }

    pub(crate) fn from_hint(hint: &str) -> Option<Self> {
        let normalized = hint
            .trim()
            .to_ascii_lowercase()
            .replace(['-', ' ', '.'], "_");

        // Longer names first: Dropshot Rumble and Tactical Rumble are distinct modes.
        if let Some(entry) = PLAYLIST_MODES
            .iter()
            .filter(|entry| matches!(entry.1, Self::OtherPlaylist(_)))
            .find(|entry| {
                normalized.contains(&entry.2.to_ascii_lowercase().replace(['-', ' ', '.'], "_"))
            })
        {
            return Some(entry.1);
        }
        if normalized.contains("freeplay") {
            return Some(Self::Freeplay);
        }
        if normalized.contains("heatseeker") {
            return Some(Self::Heatseeker);
        }
        if normalized.contains("rumble") {
            return Some(Self::Rumble);
        }
        if normalized.contains("4v4") || normalized.contains("quads") || normalized == "chaos" {
            return Some(Self::Quads);
        }

        if normalized.contains("bulletball") || normalized.contains("bullet_ball") {
            return Some(Self::BulletBall);
        }

        if normalized.contains("hoops")
            || normalized.contains("dunkhouse")
            || normalized.contains("basket")
        {
            return Some(Self::Hoops);
        }

        if normalized.contains("dropshot")
            || normalized.contains("shattershot")
            || normalized.contains("core707")
        {
            return Some(Self::Dropshot);
        }

        if normalized.contains("hockey")
            || normalized.contains("snowy")
            || normalized.contains("snow_")
            || normalized.contains("winter")
            || normalized.contains("snowday")
        {
            return Some(Self::Snowday);
        }

        if normalized.starts_with("ko_")
            || normalized.contains("_ko_")
            || normalized.contains("knockout")
            || normalized.contains("calavera")
            || normalized.contains("quadron")
            || normalized.contains("carbon")
        {
            return Some(Self::Knockout);
        }

        if normalized.contains("1v1") || normalized.contains("duel") {
            return Some(Self::Ones);
        }

        if normalized.contains("2v2") || normalized.contains("doubles") {
            return Some(Self::Twos);
        }

        if normalized.contains("3v3") || normalized.contains("standard") {
            return Some(Self::Threes);
        }

        None
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ones => "1v1",
            Self::Twos => "2v2",
            Self::Threes => "3v3",
            Self::Hoops => "Hoops",
            Self::Dropshot => "Dropshot",
            Self::Snowday => "Snow Day",
            Self::Knockout => "Knockout",
            Self::BulletBall => "Bullet Ball",
            Self::Quads => "4v4",
            Self::Rumble => "Rumble",
            Self::Heatseeker => "Heatseeker",
            Self::OtherPlaylist(_) => PLAYLIST_MODES
                .iter()
                .find(|entry| entry.1 == self)
                .map_or("Unknown", |entry| entry.2),
            Self::Freeplay => "Freeplay",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionModeRecord {
    pub wins: u32,
    pub losses: u32,
}

impl SessionModeRecord {
    pub fn matches_played(&self) -> u32 {
        self.wins + self.losses
    }
}

/// Small, anonymous snapshots. Never retain player identities or opponent rosters in the session log.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PersonalStats {
    pub score: u32,
    pub goals: u32,
    pub assists: u32,
    pub saves: u32,
    pub shots: u32,
    pub touches: u32,
    pub demos: u32,
    pub damage: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SessionGame {
    pub mode: SessionMode,
    pub result: MatchResult,
    pub goals_for: u32,
    pub goals_against: u32,
    pub overtime: bool,
    pub early_leave: bool,
    pub stats: Option<PersonalStats>,
}

#[derive(Clone, Debug, Default)]
pub struct SessionState {
    pub(crate) games: std::sync::Arc<Vec<SessionGame>>,
    pub wins: u32,
    pub losses: u32,
    pub matches_played: u32,
    pub streak: i32,
    pub best_win_streak: u32,
    pub worst_loss_streak: u32,
    pub last_result: MatchResult,
    pub active_match_id: String,
    pub active_mode: SessionMode,
    pub active_mode_source: SessionModeSource,
    pub mode_records: BTreeMap<SessionMode, SessionModeRecord>,
    pub local_team: Option<u8>,
    pub blue_team_name: String,
    pub orange_team_name: String,
    pub blue_score: u32,
    pub orange_score: u32,
    pub time_seconds: Option<u32>,
    pub overtime: bool,
    pub round_started: bool,
    pub is_watching_replay: bool,
    pub is_goal_replay: bool,
    pub(crate) replay_file_confirmed: bool,
    // None means a playback-start event is waiting for its first match frame.
    replay_match_id: Option<String>,
    result_recorded_for_match: bool,
    last_recorded_match_id: String,
    last_recorded_result: Option<ResultSignature>,
}

impl SessionState {
    pub(crate) fn confirm_replay_playback(&mut self) {
        self.is_watching_replay = true;
        self.replay_file_confirmed = true;
        self.replay_match_id = None;
        self.is_goal_replay = false;
    }

    pub(crate) fn handle_transport_disconnect(&mut self) {
        // A confirmation with no match frame belongs only to this connection.
        // Keep a bound confirmation so reconnecting to the same replay remains safe.
        if self.replay_match_id.is_none() {
            self.replay_file_confirmed = false;
            self.is_watching_replay = false;
        }
        self.is_goal_replay = false;
    }

    pub fn would_change(
        &self,
        real_data: &Value,
        local_team_hint: Option<u8>,
        mode_hint: SessionMode,
    ) -> bool {
        let local_team_hint = local_team_hint.and_then(standard_team);
        if let Some(match_guid) = string_field(real_data, &["MatchGuid", "matchGuid"])
            && self.active_match_id != match_guid
        {
            return true;
        }

        let effective_mode_hint = self.effective_mode_hint(real_data, mode_hint);
        if effective_mode_hint != SessionMode::Unknown && self.active_mode != effective_mode_hint {
            return true;
        }

        if local_team_hint.is_some() && self.local_team != local_team_hint {
            return true;
        }

        if let Some(game) = real_data.get("Game").or_else(|| real_data.get("game")) {
            if !self.replay_file_confirmed
                && (game.get("Frame").is_some() || game.get("Elapsed").is_some())
            {
                return true;
            }
            if let Some(time_seconds) = time_seconds_field(game)
                && self.time_seconds != Some(time_seconds)
            {
                return true;
            }
            if let Some(overtime) = bool_field(game, &["bOvertime", "overtime"])
                && self.overtime != overtime
            {
                return true;
            }

            let (blue_score, orange_score) = payload_team_scores(game);
            if blue_score.is_some_and(|score| self.blue_score != score)
                || orange_score.is_some_and(|score| self.orange_score != score)
            {
                return true;
            }

            let (blue_name, orange_name) = payload_team_names(game);
            if blue_name.is_some_and(|name| self.blue_team_name != name)
                || orange_name.is_some_and(|name| self.orange_team_name != name)
            {
                return true;
            }

            let has_winner = bool_field(game, &["bHasWinner", "hasWinner"]).unwrap_or(false);
            if has_winner && !self.has_recorded_current_match() {
                return true;
            }

            if let Some(b_replay) = bool_field(game, &["bReplay", "b_replay", "replay"])
                && (self.is_watching_replay || self.is_goal_replay) != b_replay
            {
                return true;
            }
        }

        if !self.round_started
            && let Some(players) = real_data
                .get("Players")
                .or_else(|| real_data.get("players"))
                .and_then(Value::as_array)
        {
            for p in players {
                if player_has_round_stats(p) {
                    return true;
                }
            }
        }

        false
    }

    pub fn handle_update_state(
        &mut self,
        data: &Value,
        local_team_hint: Option<u8>,
        mode_hint: SessionMode,
    ) {
        self.handle_update_state_with_mode_source(
            data,
            local_team_hint,
            mode_hint,
            SessionModeSource::Unknown,
        );
    }

    pub fn handle_update_state_with_mode_source(
        &mut self,
        data: &Value,
        local_team_hint: Option<u8>,
        mode_hint: SessionMode,
        mode_source: SessionModeSource,
    ) {
        let local_team_hint = local_team_hint.and_then(standard_team);
        let real_data = decode_json_string_value(data);
        let has_winner = real_data
            .get("Game")
            .or_else(|| real_data.get("game"))
            .and_then(|game| bool_field(game, &["bHasWinner", "hasWinner"]))
            .unwrap_or(false);

        if let Some(match_guid) = string_field(&real_data, &["MatchGuid", "matchGuid"])
            && self.active_match_id != match_guid
        {
            if has_winner
                && self.matches_last_recorded_result(&real_data, local_team_hint, mode_hint)
            {
                return;
            }

            // A reset event may have been missed while disconnected. Clear all
            // per-match state, preserving session totals and result deduplication.
            let replay_file_confirmed = self.replay_file_confirmed
                && self
                    .replay_match_id
                    .as_deref()
                    .is_none_or(|replay_match_id| replay_match_id == match_guid);
            self.handle_reset_event();
            self.replay_file_confirmed = replay_file_confirmed;
            self.active_match_id = match_guid.to_string();
            self.last_result = MatchResult::Unknown;
        }

        if self.replay_file_confirmed && !self.active_match_id.is_empty() {
            self.replay_match_id = Some(self.active_match_id.clone());
        }

        let more_authoritative = mode_source.is_playlist()
            && mode_source.is_more_authoritative_than(self.active_mode_source);
        let effective_mode_hint = if self.active_mode_source.is_playlist()
            && !mode_source.is_more_authoritative_than(self.active_mode_source)
            && mode_source != self.active_mode_source
        {
            self.active_mode
        } else if more_authoritative {
            mode_hint
        } else {
            self.effective_mode_hint(&real_data, mode_hint)
        };
        if effective_mode_hint != SessionMode::Unknown
            && (!self.round_started
                || self.active_mode == SessionMode::Unknown
                || more_authoritative
                || should_replace_active_mode(self.active_mode, effective_mode_hint))
        {
            self.active_mode = effective_mode_hint;
            self.active_mode_source = if effective_mode_hint == mode_hint {
                mode_source
            } else if self.active_mode_source.is_playlist() {
                self.active_mode_source
            } else {
                SessionModeSource::PreviousLocked
            };
        } else if mode_hint != SessionMode::Unknown
            && mode_hint != self.active_mode
            && !self.active_mode_source.is_playlist()
        {
            self.active_mode_source = SessionModeSource::PreviousLocked;
        } else if mode_hint == self.active_mode
            && mode_source.is_more_authoritative_than(self.active_mode_source)
        {
            self.active_mode_source = mode_source;
        }

        if let Some(team) = local_team_hint {
            self.local_team = Some(team);
        }

        if let Some(game) = real_data.get("Game").or_else(|| real_data.get("game")) {
            let b_replay = bool_field(game, &["bReplay", "b_replay", "replay"]);
            if game.get("Frame").is_some() || game.get("Elapsed").is_some() {
                self.replay_file_confirmed = true;
                self.replay_match_id =
                    (!self.active_match_id.is_empty()).then(|| self.active_match_id.clone());
            }
            if self.replay_file_confirmed {
                self.is_watching_replay = true;
                self.is_goal_replay = false;
            } else if b_replay == Some(true) {
                // A mid-playback connection is ambiguous until lifecycle evidence arrives.
                self.is_goal_replay =
                    self.is_goal_replay || (self.round_started && !self.is_watching_replay);
                self.is_watching_replay = !self.is_goal_replay;
            } else if b_replay == Some(false) {
                self.is_goal_replay = false;
                self.is_watching_replay = false;
            }
            if self.is_goal_replay {
                return;
            }

            if let Some(time_seconds) = time_seconds_field(game) {
                self.time_seconds = Some(time_seconds);
            }
            if let Some(overtime) = bool_field(game, &["bOvertime", "overtime"]) {
                self.overtime = overtime;
            }

            let (blue_score, orange_score) = payload_team_scores(game);
            if let Some(score) = blue_score {
                self.blue_score = score;
            }
            if let Some(score) = orange_score {
                self.orange_score = score;
            }

            let (blue_name, orange_name) = payload_team_names(game);
            if let Some(name) = blue_name {
                self.blue_team_name = name.to_string();
            }
            if let Some(name) = orange_name {
                self.orange_team_name = name.to_string();
            }

            if has_winner && !self.is_watching_replay {
                let winner = string_field(game, &["Winner", "winner"]).unwrap_or("");
                self.record_result(winner);
            }
        }

        if let Some(players) = real_data
            .get("Players")
            .or_else(|| real_data.get("players"))
            .and_then(Value::as_array)
        {
            for p in players {
                if player_has_round_stats(p) {
                    self.round_started = true;
                }
            }
        }
    }

    pub fn handle_round_started(&mut self) {
        self.round_started = true;
    }

    pub fn handle_clock_update(&mut self, data: &Value) {
        let real_data = decode_json_string_value(data);
        if let Some(time_seconds) = time_seconds_field(&real_data) {
            self.time_seconds = Some(time_seconds);
        }
        if let Some(overtime) = bool_field(&real_data, &["bOvertime", "overtime"]) {
            self.overtime = overtime;
        }
    }

    pub fn record_early_leave(&mut self) {
        if self.is_watching_replay
            || self.has_recorded_current_match()
            || self.active_match_id.is_empty()
            || !self.round_started
        {
            return;
        }

        let Some(local_team) = self.local_team.and_then(standard_team) else {
            return;
        };

        if self.active_mode.is_free_for_all() {
            self.record_unknown_ffa_result();
            return;
        }
        let result = result_from_score(self.blue_score, self.orange_score, local_team)
            .unwrap_or(MatchResult::Loss);

        self.apply_match_result(result);
    }

    pub fn handle_match_ended(&mut self, data: &Value, local_team_hint: Option<u8>) {
        if self.is_watching_replay {
            return;
        }
        let real_data = decode_json_string_value(data);
        let local_team_hint = local_team_hint.and_then(standard_team);

        if let Some(match_guid) = string_field(&real_data, &["MatchGuid", "matchGuid"]) {
            if self.active_match_id.is_empty() {
                self.active_match_id = match_guid.to_string();
            } else if self.active_match_id != match_guid {
                return;
            }
        }

        if self.has_recorded_current_match() {
            return;
        }

        if let Some(team) = local_team_hint {
            self.local_team = Some(team);
        }

        let game = real_data
            .get("Game")
            .or_else(|| real_data.get("game"))
            .unwrap_or(&real_data);
        let (blue_score, orange_score) = payload_team_scores(game);
        if let Some(score) = blue_score {
            self.blue_score = score;
        }
        if let Some(score) = orange_score {
            self.orange_score = score;
        }

        let Some(local_team) = self.local_team.and_then(standard_team) else {
            self.last_result = MatchResult::Unknown;
            return;
        };

        if self.active_mode.is_free_for_all() {
            self.record_unknown_ffa_result();
            return;
        }

        let mut result = number_field(
            &real_data,
            &["WinnerTeamNum", "winnerTeamNum", "WinnerTeam", "winnerTeam"],
        )
        .and_then(checked_u8)
        .and_then(standard_team)
        .map(|winner_team| {
            if winner_team == local_team {
                MatchResult::Win
            } else {
                MatchResult::Loss
            }
        })
        .unwrap_or(MatchResult::Unknown);

        if result == MatchResult::Unknown
            && let Some(winner_str) = string_field(
                &real_data,
                &["Winner", "winner", "WinnerTeam", "winnerTeam"],
            )
        {
            result = self
                .named_winner_result(winner_str, local_team)
                .unwrap_or(MatchResult::Unknown);
        }

        if result == MatchResult::Unknown {
            result = result_from_score(self.blue_score, self.orange_score, local_team)
                .unwrap_or(MatchResult::Unknown);
        }

        self.apply_match_result(result);
    }

    pub fn handle_reset_event(&mut self) {
        self.active_match_id.clear();
        self.active_mode = SessionMode::Unknown;
        self.active_mode_source = SessionModeSource::Unknown;
        self.local_team = None;
        self.blue_team_name.clear();
        self.orange_team_name.clear();
        self.blue_score = 0;
        self.orange_score = 0;
        self.time_seconds = None;
        self.overtime = false;
        self.result_recorded_for_match = false;
        self.round_started = false;
        self.is_watching_replay = false;
        self.is_goal_replay = false;
        self.replay_file_confirmed = false;
        self.replay_match_id = None;
    }

    pub fn team_name(&self, team: u8) -> &str {
        match team {
            0 if !self.blue_team_name.trim().is_empty() => self.blue_team_name.trim(),
            1 if !self.orange_team_name.trim().is_empty() => self.orange_team_name.trim(),
            0 => "Blue",
            1 => "Orange",
            _ => "Unknown",
        }
    }

    fn named_winner_result(&self, winner: &str, local_team: u8) -> Option<MatchResult> {
        let winner = winner.trim();
        if winner.is_empty() {
            return None;
        }
        let blue = winner.eq_ignore_ascii_case(self.team_name(0));
        let orange = winner.eq_ignore_ascii_case(self.team_name(1));
        if blue != orange {
            let team = if blue { 0 } else { 1 };
            return Some(if team == local_team {
                MatchResult::Win
            } else {
                MatchResult::Loss
            });
        }
        result_from_winner(winner, local_team)
    }

    fn record_unknown_ffa_result(&mut self) {
        if self.has_recorded_current_match()
            || self.local_team.is_none()
            || self.active_match_id.is_empty()
        {
            return;
        }
        self.last_result = MatchResult::Unknown;
        self.result_recorded_for_match = true;
        self.last_recorded_match_id = self.active_match_id.clone();
        self.last_recorded_result = None;
        self.matches_played += 1;
    }

    fn record_result(&mut self, winner: &str) {
        if self.has_recorded_current_match() {
            return;
        }

        let Some(local_team) = self.local_team.and_then(standard_team) else {
            self.last_result = MatchResult::Unknown;
            return;
        };

        if self.active_mode.is_free_for_all() {
            self.record_unknown_ffa_result();
            return;
        }
        let result = self
            .named_winner_result(winner, local_team)
            .or_else(|| {
                winner
                    .trim()
                    .is_empty()
                    .then(|| result_from_score(self.blue_score, self.orange_score, local_team))
                    .flatten()
            })
            .unwrap_or(MatchResult::Unknown);

        self.apply_match_result(result);
    }

    fn apply_match_result(&mut self, result: MatchResult) {
        self.last_result = result;
        if result == MatchResult::Unknown {
            return;
        }
        let Some(local_team) = self.local_team.and_then(standard_team) else {
            self.last_result = MatchResult::Unknown;
            return;
        };

        self.result_recorded_for_match = true;
        if !self.active_match_id.is_empty() {
            self.last_recorded_match_id = self.active_match_id.clone();
        }
        self.last_recorded_result = Some(ResultSignature {
            mode: self.active_mode,
            local_team,
            blue_score: self.blue_score,
            orange_score: self.orange_score,
            result,
        });
        self.matches_played += 1;
        match result {
            MatchResult::Win => {
                self.wins += 1;
                self.streak = if self.streak >= 0 { self.streak + 1 } else { 1 };
                self.best_win_streak = self.best_win_streak.max(self.streak.unsigned_abs());
            }
            MatchResult::Loss => {
                self.losses += 1;
                self.streak = if self.streak <= 0 {
                    self.streak - 1
                } else {
                    -1
                };
                self.worst_loss_streak = self.worst_loss_streak.max(self.streak.unsigned_abs());
            }
            MatchResult::Unknown => {}
        }

        if self.active_mode != SessionMode::Unknown {
            let record = self.mode_records.entry(self.active_mode).or_default();
            match result {
                MatchResult::Win => record.wins += 1,
                MatchResult::Loss => record.losses += 1,
                MatchResult::Unknown => {}
            }
        }
    }

    fn has_recorded_current_match(&self) -> bool {
        self.result_recorded_for_match
            || (!self.active_match_id.is_empty()
                && self.last_recorded_match_id == self.active_match_id)
    }

    pub fn matches_last_recorded_result(
        &self,
        real_data: &Value,
        local_team_hint: Option<u8>,
        mode_hint: SessionMode,
    ) -> bool {
        let Some(last_recorded) = &self.last_recorded_result else {
            return false;
        };

        self.result_fingerprint(real_data, local_team_hint, mode_hint)
            .as_ref()
            == Some(last_recorded)
    }

    pub fn result_fingerprint(
        &self,
        real_data: &Value,
        local_team_hint: Option<u8>,
        mode_hint: SessionMode,
    ) -> Option<ResultSignature> {
        let game = real_data.get("Game").or_else(|| real_data.get("game"))?;
        let local_team = local_team_hint
            .and_then(standard_team)
            .or_else(|| self.local_team.and_then(standard_team))?;
        let effective_mode_hint = self.effective_mode_hint(real_data, mode_hint);
        let mode = if effective_mode_hint != SessionMode::Unknown {
            effective_mode_hint
        } else {
            self.active_mode
        };

        let (payload_blue_score, payload_orange_score) = team_scores(game);
        let blue_score = if payload_blue_score == 0 && payload_orange_score == 0 {
            self.blue_score
        } else {
            payload_blue_score
        };
        let orange_score = if payload_blue_score == 0 && payload_orange_score == 0 {
            self.orange_score
        } else {
            payload_orange_score
        };

        let winner = string_field(game, &["Winner", "winner"]).unwrap_or("");
        if mode.is_free_for_all() {
            return None;
        }
        let result = self.named_winner_result(winner, local_team).or_else(|| {
            winner
                .trim()
                .is_empty()
                .then(|| result_from_score(blue_score, orange_score, local_team))
                .flatten()
        })?;
        Some(ResultSignature {
            mode,
            local_team,
            blue_score,
            orange_score,
            result,
        })
    }

    fn effective_mode_hint(&self, real_data: &Value, mode_hint: SessionMode) -> SessionMode {
        if self.active_mode == SessionMode::Unknown
            || mode_hint == SessionMode::Unknown
            || !self.match_has_goal(real_data)
        {
            return mode_hint;
        }

        self.active_mode
    }

    fn match_has_goal(&self, real_data: &Value) -> bool {
        if self.blue_score > 0 || self.orange_score > 0 {
            return true;
        }

        real_data
            .get("Game")
            .or_else(|| real_data.get("game"))
            .map(team_scores)
            .is_some_and(|(blue, orange)| blue > 0 || orange > 0)
    }
}

fn should_replace_active_mode(current: SessionMode, next: SessionMode) -> bool {
    let next_is_extra = matches!(
        next,
        SessionMode::Hoops
            | SessionMode::Dropshot
            | SessionMode::Snowday
            | SessionMode::Knockout
            | SessionMode::BulletBall
            | SessionMode::Rumble
            | SessionMode::Heatseeker
            | SessionMode::OtherPlaylist(_)
    );
    let current_is_extra = matches!(
        current,
        SessionMode::Hoops
            | SessionMode::Dropshot
            | SessionMode::Snowday
            | SessionMode::Knockout
            | SessionMode::BulletBall
            | SessionMode::Rumble
            | SessionMode::Heatseeker
            | SessionMode::OtherPlaylist(_)
    );

    if next_is_extra && !current_is_extra {
        return true;
    }

    standard_mode_size(next).is_some_and(|next_size| {
        standard_mode_size(current).is_some_and(|current_size| next_size > current_size)
    })
}

fn standard_mode_size(mode: SessionMode) -> Option<u8> {
    match mode {
        SessionMode::Ones => Some(1),
        SessionMode::Twos => Some(2),
        SessionMode::Threes => Some(3),
        SessionMode::Quads => Some(4),
        _ => None,
    }
}

fn time_seconds_field(value: &Value) -> Option<u32> {
    let seconds = number_field(value, &["TimeSeconds", "timeSeconds"])?;
    u32::try_from(seconds.max(0)).ok()
}

fn payload_team_scores(game: &Value) -> (Option<u32>, Option<u32>) {
    let mut blue_score = None;
    let mut orange_score = None;
    if let Some(teams) = game
        .get("Teams")
        .or_else(|| game.get("teams"))
        .and_then(Value::as_array)
    {
        for team in teams {
            let team_num = number_field_u8(team, &["TeamNum", "teamNum", "Team", "team"]);
            let score = number_field_u32(team, &["Score", "score"]);
            match (team_num, score) {
                (Some(0), Some(score)) => blue_score = Some(score),
                (Some(1), Some(score)) => orange_score = Some(score),
                _ => {}
            }
        }
    }
    (blue_score, orange_score)
}

fn payload_team_names(game: &Value) -> (Option<&str>, Option<&str>) {
    let mut blue_name = None;
    let mut orange_name = None;
    if let Some(teams) = game
        .get("Teams")
        .or_else(|| game.get("teams"))
        .and_then(Value::as_array)
    {
        for team in teams {
            let team_num = number_field_u8(team, &["TeamNum", "teamNum", "Team", "team"]);
            let name = string_field(team, &["Name", "name"])
                .map(str::trim)
                .filter(|name| !name.is_empty());
            match (team_num, name) {
                (Some(0), Some(name)) => blue_name = Some(name),
                (Some(1), Some(name)) => orange_name = Some(name),
                _ => {}
            }
        }
    }
    (blue_name, orange_name)
}

fn player_has_round_stats(player: &Value) -> bool {
    [
        &["Score", "score"][..],
        &["Touches", "touches"][..],
        &["Goals", "goals"][..],
        &["Saves", "saves"][..],
        &["Demos", "demos"][..],
    ]
    .into_iter()
    .any(|keys| number_field(player, keys).is_some_and(|value| value > 0))
}

pub fn format_win_rate(wins: u32, losses: u32) -> String {
    let total = wins + losses;
    if total == 0 {
        return "0%".to_string();
    }

    format!("{}%", (wins as u64 * 100) / total as u64)
}

#[cfg(test)]
mod tests {
    #[test]
    fn known_playlist_table_is_consistent() {
        super::SessionMode::validate_playlist_table();
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn new_match_resets_transient_state_without_losing_session_totals() {
        let mut session = SessionState::default();
        session.handle_update_state(&json!({"MatchGuid":"old"}), Some(0), SessionMode::Unknown);
        session.handle_round_started();
        session.blue_score = 3;
        session.orange_score = 1;
        session.time_seconds = Some(42);
        session.overtime = true;
        session.wins = 2;
        session.matches_played = 2;
        session.handle_update_state(
            &json!({"MatchGuid":"new", "Game":{"bHasWinner":false}, "Players":[]}),
            Some(0),
            SessionMode::Unknown,
        );
        assert_eq!(session.active_match_id, "new");
        assert!(!session.round_started);
        assert_eq!((session.blue_score, session.orange_score), (0, 0));
        assert_eq!(session.time_seconds, None);
        assert!(!session.overtime);
        session.record_early_leave();
        assert_eq!(
            (session.matches_played, session.wins, session.losses),
            (2, 2, 0)
        );
        session.handle_round_started();
        session.record_early_leave();
        assert_eq!((session.matches_played, session.losses), (3, 1));
    }

    #[test]
    fn records_win_once_per_match() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 4},
                    {"TeamNum": 1, "Score": 2}
                ],
                "bHasWinner": true,
                "Winner": "Blue"
            }
        });
        session.handle_update_state(&data, Some(0), SessionMode::Twos);
        session.handle_update_state(&data, Some(0), SessionMode::Twos);
        assert_eq!(session.wins, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.streak, 1);
        assert_eq!(session.best_win_streak, 1);
        assert_eq!(session.mode_records[&SessionMode::Twos].wins, 1);
    }

    #[test]
    fn ignores_stale_winner_update_after_reset() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 4},
                    {"TeamNum": 1, "Score": 2}
                ],
                "bHasWinner": true,
                "Winner": "Blue"
            }
        });

        session.handle_update_state(&data, Some(0), SessionMode::Twos);
        session.handle_reset_event();
        session.handle_update_state(&data, Some(0), SessionMode::Twos);

        assert_eq!(session.wins, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.mode_records[&SessionMode::Twos].wins, 1);
    }

    #[test]
    fn ignores_ready_up_winner_update_with_new_match_guid() {
        let mut session = SessionState::default();
        let first_result = json!({
            "MatchGuid": "old-guid",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 1},
                    {"TeamNum": 1, "Score": 0}
                ],
                "bHasWinner": true,
                "Winner": "Blue"
            }
        });
        let ready_up_result = json!({
            "MatchGuid": "new-guid",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 1},
                    {"TeamNum": 1, "Score": 0}
                ],
                "bHasWinner": true,
                "Winner": "Blue"
            }
        });

        session.handle_update_state(&first_result, Some(0), SessionMode::Hoops);
        session.handle_update_state(&ready_up_result, Some(0), SessionMode::Hoops);

        assert_eq!(session.wins, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.active_match_id, "old-guid");
        assert_eq!(session.mode_records[&SessionMode::Hoops].wins, 1);
    }

    #[test]
    fn update_state_tracks_custom_team_names_and_falls_back_after_reset() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "club-match",
            "Game": {
                "Teams": [
                    {"Name": "The Breakfast Club", "TeamNum": 0, "Score": 2},
                    {"Name": " Orange ", "TeamNum": 1, "Score": 1}
                ]
            }
        });

        session.handle_update_state(&data, Some(0), SessionMode::Threes);

        assert_eq!(session.team_name(0), "The Breakfast Club");
        assert_eq!(session.team_name(1), "Orange");

        session.handle_reset_event();

        assert_eq!(session.team_name(0), "Blue");
        assert_eq!(session.team_name(1), "Orange");
    }

    #[test]
    fn team_name_change_is_a_relevant_session_update() {
        let session = SessionState {
            active_match_id: "club-match".to_string(),
            blue_team_name: "Blue".to_string(),
            orange_team_name: "Orange".to_string(),
            local_team: Some(0),
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "club-match",
            "Game": {
                "Teams": [
                    {"Name": "New Blue Name", "TeamNum": 0, "Score": 0},
                    {"Name": "Orange", "TeamNum": 1, "Score": 0}
                ]
            }
        });

        assert!(session.would_change(&data, Some(0), SessionMode::Unknown));
    }

    #[test]
    fn explicit_extra_mode_hint_replaces_started_player_count_guess() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Ones,
            round_started: true,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "Arena": "HoopsStadium_P",
                "bReplay": false
            }
        });

        session.handle_update_state(&data, Some(0), SessionMode::Hoops);

        assert_eq!(session.active_mode, SessionMode::Hoops);
    }

    #[test]
    fn replay_flag_updates_without_new_match_guid() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            is_watching_replay: false,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bReplay": true
            }
        });

        session.handle_update_state(&data, Some(0), SessionMode::Unknown);

        assert!(session.is_watching_replay);
    }

    #[test]
    fn ignores_stale_match_ended_after_reset() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Hoops,
            local_team: Some(0),
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "WinnerTeamNum": 0
        });

        session.handle_match_ended(&data, None);
        session.handle_reset_event();
        session.handle_match_ended(&data, Some(0));

        assert_eq!(session.wins, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.mode_records[&SessionMode::Hoops].wins, 1);
    }

    #[test]
    fn records_loss_from_score_when_winner_name_unknown() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 1},
                    {"TeamNum": 1, "Score": 3}
                ],
                "bHasWinner": true,
                "Winner": ""
            }
        });
        session.handle_update_state(&data, Some(0), SessionMode::Ones);
        assert_eq!(session.losses, 1);
        assert_eq!(session.last_result, MatchResult::Loss);
        assert_eq!(session.worst_loss_streak, 1);
        assert_eq!(session.mode_records[&SessionMode::Ones].losses, 1);
    }

    #[test]
    fn unknown_result_does_not_increment_matches() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": true,
                "Winner": ""
            }
        });
        session.handle_update_state(&data, None, SessionMode::Unknown);
        assert_eq!(session.matches_played, 0);
        assert_eq!(session.last_result, MatchResult::Unknown);
        assert!(!session.result_recorded_for_match);
    }

    #[test]
    fn update_state_tracks_clock_and_overtime() {
        let mut session = SessionState::default();
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "TimeSeconds": 123,
                "bOvertime": true
            }
        });

        assert!(session.would_change(&data, None, SessionMode::Twos));
        session.handle_update_state(&data, None, SessionMode::Twos);
        assert_eq!(session.time_seconds, Some(123));
        assert!(session.overtime);
    }

    #[test]
    fn update_state_ignores_invalid_numeric_fields_without_wrapping() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            blue_score: 2,
            orange_score: 1,
            time_seconds: Some(42),
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "TimeSeconds": -5,
                "Teams": [
                    {"TeamNum": 0, "Score": -1},
                    {"TeamNum": 1, "Score": 9223372036854775807_i64},
                    {"TeamNum": 256, "Score": 9}
                ],
                "bHasWinner": false
            }
        });

        session.handle_update_state(&data, None, SessionMode::Twos);

        assert_eq!(session.blue_score, 2);
        assert_eq!(session.orange_score, 1);
        assert_eq!(session.time_seconds, Some(0));
    }

    #[test]
    fn player_round_stats_require_positive_values() {
        assert!(!player_has_round_stats(&json!({
            "Score": 0,
            "Touches": -1,
            "Goals": 0,
            "Saves": 0,
            "Demos": 0
        })));
        assert!(player_has_round_stats(&json!({"Touches": 1})));
        assert!(player_has_round_stats(&json!({"goals": 1})));
    }

    #[test]
    fn payload_team_scores_preserves_zero_and_ignores_invalid_values() {
        let data = json!({
            "Teams": [
                {"TeamNum": 0, "Score": 0},
                {"TeamNum": 1, "Score": -1},
                {"TeamNum": 2, "Score": 8},
                {"TeamNum": 256, "Score": 9}
            ]
        });

        assert_eq!(payload_team_scores(&data), (Some(0), None));
    }

    #[test]
    fn match_ended_ignores_invalid_winner_team_num_without_wrapping() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Twos,
            local_team: Some(255),
            ..Default::default()
        };

        session.handle_match_ended(
            &json!({
                "MatchGuid": "abc",
                "WinnerTeamNum": 0,
                "Winner": "Blue",
                "Game": {
                    "Teams": [
                        {"TeamNum": 0, "Score": 2},
                        {"TeamNum": 1, "Score": 1}
                    ]
                }
            }),
            None,
        );

        assert_eq!(session.last_result, MatchResult::Unknown);
        assert_eq!(session.matches_played, 0);
        assert!(!session.result_recorded_for_match);
    }

    #[test]
    fn unknown_result_does_not_block_later_known_result() {
        let mut session = SessionState::default();
        let unknown = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": true,
                "Winner": ""
            }
        });
        let known = json!({
            "MatchGuid": "abc",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 1},
                    {"TeamNum": 1, "Score": 2}
                ],
                "bHasWinner": true,
                "Winner": "Orange"
            }
        });

        session.handle_update_state(&unknown, Some(0), SessionMode::Hoops);
        session.handle_update_state(&known, Some(0), SessionMode::Hoops);

        assert_eq!(session.losses, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.last_result, MatchResult::Loss);
        assert_eq!(session.mode_records[&SessionMode::Hoops].losses, 1);
    }

    #[test]
    fn records_match_ended_winner_team_num() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Hoops,
            local_team: Some(0),
            ..Default::default()
        };

        session.handle_match_ended(
            &json!({
                "MatchGuid": "abc",
                "WinnerTeamNum": 1
            }),
            None,
        );

        assert_eq!(session.losses, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.last_result, MatchResult::Loss);
        assert_eq!(session.mode_records[&SessionMode::Hoops].losses, 1);
    }

    #[test]
    fn match_ended_scores_preserve_missing_and_invalid_team_values() {
        for data in [
            json!({"Teams": [{"TeamNum": 0, "Score": 0}, {"TeamNum": 1, "Score": -1}]}),
            json!({"game": {"teams": [{"teamNum": 0, "score": 0}]}}),
        ] {
            let mut session = SessionState {
                active_match_id: "partial-final".into(),
                local_team: Some(0),
                blue_score: 2,
                orange_score: 3,
                ..Default::default()
            };
            session.handle_match_ended(&data, None);
            assert_eq!((session.blue_score, session.orange_score), (0, 3));
            assert_eq!(session.last_result, MatchResult::Loss);
        }
    }

    #[test]
    fn match_ended_explicit_winner_keeps_final_scores_on_forfeit() {
        let mut session = SessionState {
            local_team: Some(0),
            ..Default::default()
        };
        session.handle_match_ended(
            &json!({
                "MatchGuid": "forfeit", "WinnerTeamNum": 0,
                "Game": {"Teams": [{"TeamNum": 0, "Score": 1}, {"TeamNum": 1, "Score": 3}]}
            }),
            None,
        );
        assert_eq!(session.last_result, MatchResult::Win);
        assert_eq!((session.blue_score, session.orange_score), (1, 3));
    }

    #[test]
    fn test_early_leave_win() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            active_mode: SessionMode::Threes,
            local_team: Some(0),
            blue_score: 3,
            orange_score: 1,
            round_started: true,
            ..Default::default()
        };
        session.record_early_leave();
        assert_eq!(session.wins, 1);
        assert_eq!(session.losses, 0);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.last_result, MatchResult::Win);
        assert_eq!(session.best_win_streak, 1);
        assert_eq!(session.mode_records[&SessionMode::Threes].wins, 1);
        assert!(session.result_recorded_for_match);
    }

    #[test]
    fn test_early_leave_loss() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            active_mode: SessionMode::Twos,
            local_team: Some(0),
            blue_score: 1,
            orange_score: 3,
            round_started: true,
            ..Default::default()
        };
        session.record_early_leave();
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.last_result, MatchResult::Loss);
        assert_eq!(session.worst_loss_streak, 1);
        assert_eq!(session.mode_records[&SessionMode::Twos].losses, 1);
        assert!(session.result_recorded_for_match);
    }

    #[test]
    fn test_early_leave_tie_defaults_to_loss() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            local_team: Some(0),
            blue_score: 2,
            orange_score: 2,
            round_started: true,
            ..Default::default()
        };
        session.record_early_leave();
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 1);
        assert_eq!(session.matches_played, 1);
        assert_eq!(session.last_result, MatchResult::Loss);
        assert!(session.result_recorded_for_match);
    }

    #[test]
    fn test_early_leave_unknown_team_ignored() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            local_team: None,
            blue_score: 1,
            orange_score: 3,
            ..Default::default()
        };
        session.record_early_leave();
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 0);
        assert_eq!(session.matches_played, 0);
        assert_eq!(session.last_result, MatchResult::Unknown);
        assert!(!session.result_recorded_for_match);
    }

    #[test]
    fn unknown_mode_updates_overall_only() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            active_mode: SessionMode::Unknown,
            local_team: Some(0),
            blue_score: 0,
            orange_score: 1,
            round_started: true,
            ..Default::default()
        };
        session.record_early_leave();
        assert_eq!(session.losses, 1);
        assert!(session.mode_records.is_empty());
    }

    #[test]
    fn tracks_best_and_worst_streaks_across_results() {
        let mut session = SessionState {
            active_match_id: "a".to_string(),
            active_mode: SessionMode::Ones,
            local_team: Some(0),
            blue_score: 1,
            orange_score: 0,
            round_started: true,
            ..Default::default()
        };
        session.record_early_leave();
        session.active_match_id = "b".to_string();
        session.result_recorded_for_match = false;
        session.record_early_leave();
        session.active_match_id = "c".to_string();
        session.result_recorded_for_match = false;
        session.blue_score = 0;
        session.orange_score = 1;
        session.record_early_leave();

        assert_eq!(session.best_win_streak, 2);
        assert_eq!(session.worst_loss_streak, 1);
    }

    #[test]
    fn formats_win_rate() {
        assert_eq!(format_win_rate(0, 0), "0%");
        assert_eq!(format_win_rate(4, 0), "100%");
        assert_eq!(format_win_rate(0, 3), "0%");
        assert_eq!(format_win_rate(3, 2), "60%");
    }

    #[test]
    fn infers_extra_modes_from_arena_name() {
        assert_eq!(
            SessionMode::infer(Some("HoopsStadium_P"), Some(4)),
            SessionMode::Hoops
        );
        assert_eq!(
            SessionMode::infer(Some("GameInfo_Basketball"), Some(1)),
            SessionMode::Hoops
        );
        assert_eq!(
            SessionMode::infer(Some("BasketStreet_P"), Some(4)),
            SessionMode::Hoops
        );
        assert_eq!(
            SessionMode::infer(Some("ShatterShot_P"), Some(6)),
            SessionMode::Dropshot
        );
        assert_eq!(
            SessionMode::infer(Some("KO_Calavera_P"), Some(8)),
            SessionMode::Knockout
        );
        assert_eq!(
            SessionMode::infer(Some("ThrowbackHockey_P"), Some(6)),
            SessionMode::Snowday
        );
        assert_eq!(
            SessionMode::infer(Some("Park_Snowy_P"), Some(6)),
            SessionMode::Snowday
        );
        assert_eq!(
            SessionMode::infer(Some("Stadium_Winter_P"), Some(6)),
            SessionMode::Snowday
        );
        assert_eq!(
            SessionMode::infer(Some("UtopiaStadium_Snow_P"), Some(6)),
            SessionMode::Snowday
        );
    }

    #[test]
    fn unrecognized_arena_falls_back_to_player_count() {
        assert_eq!(
            SessionMode::infer(Some("Stadium_P"), Some(4)),
            SessionMode::Twos
        );
        assert_eq!(
            SessionMode::infer(Some("Stadium_P"), Some(1)),
            SessionMode::Unknown
        );
        assert_eq!(
            SessionMode::infer(Some("Stadium_P"), None),
            SessionMode::Unknown
        );
    }

    #[test]
    fn infers_standard_modes_from_playlist_hints() {
        assert_eq!(
            SessionMode::infer(Some("Ranked Duel 1v1"), Some(4)),
            SessionMode::Ones
        );
        assert_eq!(
            SessionMode::infer(Some("Ranked Doubles 2v2"), Some(2)),
            SessionMode::Twos
        );
        assert_eq!(
            SessionMode::infer(Some("Ranked Standard 3v3"), Some(2)),
            SessionMode::Threes
        );
    }

    #[test]
    fn labels_freeplay_mode() {
        assert_eq!(SessionMode::Freeplay.label(), "Freeplay");
        assert_eq!(SessionMode::Snowday.label(), "Snow Day");
    }

    #[test]
    fn locks_gamemode_after_round_started() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Threes,
            active_mode_source: SessionModeSource::PlayerCount,
            round_started: true,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": false,
            }
        });
        session.handle_update_state_with_mode_source(
            &data,
            None,
            SessionMode::Twos,
            SessionModeSource::ActivePlayerCount,
        );
        assert_eq!(session.active_mode, SessionMode::Threes);
        assert_eq!(
            session.active_mode_source,
            SessionModeSource::PreviousLocked
        );
    }

    #[test]
    fn upgrades_mode_source_when_metadata_confirms_current_mode() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Twos,
            active_mode_source: SessionModeSource::TeamCapacity,
            round_started: true,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": false,
            }
        });

        session.handle_update_state_with_mode_source(
            &data,
            None,
            SessionMode::Twos,
            SessionModeSource::PlaylistMetadata,
        );

        assert_eq!(session.active_mode, SessionMode::Twos);
        assert_eq!(
            session.active_mode_source,
            SessionModeSource::PlaylistMetadata
        );
    }

    #[test]
    fn corrects_standard_mode_up_after_round_started() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Ones,
            round_started: true,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": false,
            }
        });

        session.handle_update_state(&data, None, SessionMode::Twos);

        assert_eq!(session.active_mode, SessionMode::Twos);
    }

    #[test]
    fn locks_standard_mode_after_first_goal() {
        let mut session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Twos,
            blue_score: 1,
            round_started: true,
            ..Default::default()
        };
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 1},
                    {"TeamNum": 1, "Score": 0}
                ],
                "bHasWinner": false,
            }
        });

        session.handle_update_state(&data, None, SessionMode::Threes);

        assert_eq!(session.active_mode, SessionMode::Twos);
    }

    #[test]
    fn does_not_downgrade_standard_mode_after_round_started() {
        let data = json!({
            "MatchGuid": "abc",
            "Game": {
                "bHasWinner": false,
            }
        });
        let mut twos_session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Twos,
            round_started: true,
            ..Default::default()
        };
        let mut threes_session = SessionState {
            active_match_id: "abc".to_string(),
            active_mode: SessionMode::Threes,
            round_started: true,
            ..Default::default()
        };

        twos_session.handle_update_state(&data, None, SessionMode::Ones);
        threes_session.handle_update_state(&data, None, SessionMode::Twos);

        assert_eq!(twos_session.active_mode, SessionMode::Twos);
        assert_eq!(threes_session.active_mode, SessionMode::Threes);
    }

    #[test]
    fn test_watching_replay_bypasses_all_updates() {
        let mut session = SessionState {
            active_match_id: "xyz".to_string(),
            active_mode: SessionMode::Twos,
            local_team: Some(0),
            blue_score: 3,
            orange_score: 1,
            round_started: true,
            is_watching_replay: true,
            ..Default::default()
        };

        // 1. Verify early leave does nothing
        session.record_early_leave();
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 0);
        assert_eq!(session.matches_played, 0);

        // 2. Verify match ended does nothing
        session.handle_match_ended(
            &json!({
                "MatchGuid": "xyz",
                "WinnerTeamNum": 0
            }),
            None,
        );
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 0);
        assert_eq!(session.matches_played, 0);

        // 3. Verify handle_update_state with winner does nothing
        let data = json!({
            "MatchGuid": "xyz",
            "Game": {
                "Teams": [
                    {"TeamNum": 0, "Score": 3},
                    {"TeamNum": 1, "Score": 1}
                ],
                "bHasWinner": true,
                "Winner": "Blue"
            }
        });
        session.handle_update_state(&data, Some(0), SessionMode::Twos);
        assert_eq!(session.wins, 0);
        assert_eq!(session.losses, 0);
        assert_eq!(session.matches_played, 0);
    }
    #[test]
    fn custom_team_forfeit_winner_overrides_score() {
        let mut session = SessionState::default();
        session.handle_update_state(
            &json!({
                "MatchGuid": "forfeit", "Game": {
                    "Teams": [{"TeamNum": 0, "Name": "Comets", "Score": 0},
                              {"TeamNum": 1, "Name": "Rockets", "Score": 2}],
                    "bReplay": false, "bHasWinner": true, "Winner": "Comets"
                }
            }),
            Some(0),
            SessionMode::Twos,
        );
        session.handle_match_ended(
            &json!({"MatchGuid": "forfeit", "WinnerTeamNum": 0}),
            Some(0),
        );
        assert_eq!(session.last_result, MatchResult::Win);
        assert_eq!(
            (session.matches_played, session.wins, session.losses),
            (1, 1, 0)
        );
    }

    #[test]
    fn ffa_team_winner_and_early_leave_do_not_invent_results() {
        for mode in [SessionMode::BulletBall, SessionMode::Knockout] {
            for early_leave in [false, true] {
                let mut session = SessionState {
                    active_match_id: "ffa".into(),
                    active_mode: mode,
                    local_team: Some(0),
                    round_started: true,
                    ..Default::default()
                };
                if early_leave {
                    session.record_early_leave();
                }
                session
                    .handle_match_ended(&json!({"MatchGuid": "ffa", "WinnerTeamNum": 0}), Some(0));
                session.record_early_leave();
                assert_eq!(session.last_result, MatchResult::Unknown);
                assert_eq!(
                    (session.matches_played, session.wins, session.losses),
                    (1, 0, 0)
                );
            }
        }
    }
}
