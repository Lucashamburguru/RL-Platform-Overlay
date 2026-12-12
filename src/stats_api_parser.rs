use crate::json_utils::{
    bool_field, checked_u8, decode_json_string_value, number_field, number_field_u8,
    number_field_u32, string_field,
};
use crate::session::{MatchResult, SessionMode, SessionModeSource};
use crate::state::{LocalPlayerIdentity, NO_TEAM, PlayerInfo, PlayerKey, PlayerMap, standard_team};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct StatsApiParseContext<'a> {
    pub current_local_name: &'a str,
    pub cached_identity: &'a LocalPlayerIdentity,
    pub previous_players: &'a PlayerMap,
    pub fallback_match_scope: &'a str,
    pub previous_match_scope: &'a str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatsApiEvent {
    pub event_name: String,
    pub data: Value,
    pub match_guid: Option<String>,
    pub players: Arc<PlayerMap>,
    pub player_count: Option<usize>,
    pub local_player_hint: Option<LocalPlayerHint>,
    pub session_mode_hint: Option<String>,
    pub winner_hint: Option<String>,
    pub winner_team_num: Option<u8>,
    pub has_winner: bool,
    pub is_replay: bool,
    pub target_name: Option<String>,
    pub target_team: Option<u8>,
    pub has_target: bool,
    pub score: ScoreSignature,
    pub mode: ModeSignature,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPlayerHint {
    pub name: String,
    pub team: u8,
    pub identity: LocalPlayerIdentity,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RosterSignature(pub Vec<RosterPlayerSignature>);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RosterPlayerSignature {
    pub key: String,
    pub team: u8,
    pub is_local: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScoreSignature {
    pub match_guid: String,
    pub blue_score: u32,
    pub orange_score: u32,
    pub has_winner: bool,
    pub winner: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultSignature {
    pub mode: SessionMode,
    pub local_team: u8,
    pub blue_score: u32,
    pub orange_score: u32,
    pub result: MatchResult,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModeSignature {
    pub match_guid: String,
    pub mode_hint: Option<String>,
    pub mode_hint_source: SessionModeSource,
    pub player_count: Option<usize>,
    pub player_count_source: SessionModeSource,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModeInference {
    pub mode: SessionMode,
    pub source: SessionModeSource,
}

pub fn parse_stats_api_event(raw: &Value, context: StatsApiParseContext<'_>) -> StatsApiEvent {
    let event_name = string_field(raw, &["Event", "event"])
        .unwrap_or("Unknown")
        .to_string();
    let data = raw
        .get("Data")
        .or_else(|| raw.get("data"))
        .map(|data| decode_json_string_value(data).into_owned())
        .unwrap_or_else(|| decode_json_string_value(raw).into_owned());
    parse_stats_api_data(event_name, data, context)
}

/// Consumes transport-owned JSON instead of cloning its complete Data object.
pub fn parse_owned_stats_api_event(
    mut raw: Value,
    context: StatsApiParseContext<'_>,
) -> StatsApiEvent {
    let event_name = string_field(&raw, &["Event", "event"])
        .unwrap_or("Unknown")
        .to_string();
    let data = raw
        .as_object_mut()
        .and_then(|object| object.remove("Data").or_else(|| object.remove("data")))
        .unwrap_or(raw);
    let data = match data {
        Value::String(encoded) => serde_json::from_str(&encoded).unwrap_or(Value::String(encoded)),
        other => other,
    };
    parse_stats_api_data(event_name, data, context)
}

impl StatsApiEvent {
    pub fn game(&self) -> Option<&Value> {
        self.data.get("Game").or_else(|| self.data.get("game"))
    }
}

pub fn parse_stats_api_data(
    event_name: String,
    data: Value,
    context: StatsApiParseContext<'_>,
) -> StatsApiEvent {
    let game = data.get("Game").or_else(|| data.get("game"));
    let match_guid = string_field(&data, &["MatchGuid", "matchGuid"])
        .map(str::to_string)
        .unwrap_or_default();
    let player_scope = if match_guid.is_empty() {
        context.fallback_match_scope
    } else {
        &match_guid
    };
    let preserve_previous_teams = player_scope == context.previous_match_scope;
    let hints = game.map(extract_game_hints).unwrap_or_default();
    let effective_local_name = hints
        .local_name
        .as_deref()
        .or_else(|| {
            let name = context.current_local_name.trim();
            (!name.is_empty()).then_some(name)
        })
        .unwrap_or("");
    let players = parse_players(
        &data,
        effective_local_name,
        hints.has_target,
        context.cached_identity,
        context.previous_players,
        player_scope,
        preserve_previous_teams,
    );
    let local_player_hint = players
        .values()
        .find(|player| player.is_local)
        .map(|player| LocalPlayerHint {
            name: player.name.clone(),
            team: player.team,
            identity: LocalPlayerIdentity {
                name: player.name.clone(),
                primary_id: player.primary_id.clone(),
                platform: player.platform.clone(),
            },
        });
    let player_count = data
        .get("Players")
        .or_else(|| data.get("players"))
        .and_then(Value::as_array)
        .map(|players| players.len());
    let player_count_inference = mode_player_count(&data)
        .or_else(|| player_count.map(|count| (count, SessionModeSource::PlayerCount)));
    let (mode_player_count, player_count_source) = player_count_inference
        .map(|(count, source)| (Some(count), source))
        .unwrap_or((None, SessionModeSource::Unknown));
    let (session_mode_hint, mode_hint_source) = game
        .and_then(session_mode_hint_with_source)
        .map(|(hint, source)| (Some(hint.to_string()), source))
        .unwrap_or((None, SessionModeSource::Unknown));
    let winner_hint = game
        .and_then(|game| string_field(game, &["Winner", "winner"]))
        .map(str::to_string);
    let winner_team_num = number_field(
        &data,
        &["WinnerTeamNum", "winnerTeamNum", "WinnerTeam", "winnerTeam"],
    )
    .and_then(checked_u8)
    .and_then(standard_team);
    let has_winner = game
        .and_then(|game| bool_field(game, &["bHasWinner", "hasWinner"]))
        .unwrap_or(false);
    let is_replay = game
        .and_then(|game| bool_field(game, &["bReplay", "b_replay", "replay"]))
        .unwrap_or(false);
    let (blue_score, orange_score) = game.map(team_scores).unwrap_or((0, 0));
    let score = ScoreSignature {
        match_guid: match_guid.clone(),
        blue_score,
        orange_score,
        has_winner,
        winner: winner_hint.clone().unwrap_or_default(),
    };
    let mode = ModeSignature {
        match_guid: match_guid.clone(),
        mode_hint: session_mode_hint.clone(),
        mode_hint_source,
        player_count: mode_player_count,
        player_count_source,
    };

    StatsApiEvent {
        event_name,
        data,
        match_guid: (!match_guid.is_empty()).then_some(match_guid),
        players: Arc::new(players),
        player_count,
        local_player_hint,
        session_mode_hint,
        winner_hint,
        winner_team_num,
        has_winner,
        is_replay,
        target_name: hints.target_name,
        target_team: hints.target_team,
        has_target: hints.has_target,
        score,
        mode,
    }
}

impl RosterSignature {
    pub fn from_players(players: &PlayerMap) -> Self {
        let mut signature: Vec<_> = players
            .values()
            .filter_map(|player| {
                crate::history::player_key(player).map(|key| RosterPlayerSignature {
                    key: key.as_str().to_string(),
                    team: player.team,
                    is_local: player.is_local,
                })
            })
            .collect();
        signature.sort();
        Self(signature)
    }
}

impl ScoreSignature {
    pub fn from_event(event: &StatsApiEvent) -> Self {
        event.score.clone()
    }
}

impl ModeSignature {
    pub fn session_mode(&self) -> SessionMode {
        self.inference().mode
    }

    pub fn inference(&self) -> ModeInference {
        if self.match_guid.is_empty() && self.player_count == Some(1) {
            return ModeInference {
                mode: SessionMode::Freeplay,
                source: SessionModeSource::FreeplayShape,
            };
        }

        if let Some(mode) = self.mode_hint.as_deref().and_then(SessionMode::from_hint) {
            return ModeInference {
                mode,
                source: self.mode_hint_source,
            };
        }

        ModeInference {
            mode: SessionMode::infer(None, self.player_count),
            source: self.player_count_source,
        }
    }
}

pub fn result_signature(
    mode: SessionMode,
    local_team: Option<u8>,
    blue_score: u32,
    orange_score: u32,
    winner: &str,
) -> Option<ResultSignature> {
    let local_team = standard_team(local_team?)?;
    let result = result_from_winner(winner, local_team)
        .or_else(|| result_from_score(blue_score, orange_score, local_team))?;

    Some(ResultSignature {
        mode,
        local_team,
        blue_score,
        orange_score,
        result,
    })
}

pub fn result_from_winner(winner: &str, local_team: u8) -> Option<MatchResult> {
    let local_team = standard_team(local_team)?;
    let normalized = winner.trim().to_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let winner_team = match normalized.as_str() {
        "blue" => Some(0),
        "orange" => Some(1),
        _ => None,
    }?;
    Some(if winner_team == local_team {
        MatchResult::Win
    } else {
        MatchResult::Loss
    })
}

pub fn result_from_score(blue: u32, orange: u32, local_team: u8) -> Option<MatchResult> {
    let local_team = standard_team(local_team)?;
    if blue == orange {
        return None;
    }
    let local_won = (local_team == 0 && blue > orange) || (local_team == 1 && orange > blue);
    Some(if local_won {
        MatchResult::Win
    } else {
        MatchResult::Loss
    })
}

pub fn team_scores(game: &Value) -> (u32, u32) {
    let mut blue_score = 0;
    let mut orange_score = 0;
    if let Some(teams) = game
        .get("Teams")
        .or_else(|| game.get("teams"))
        .and_then(Value::as_array)
    {
        for team in teams {
            let team_num = number_field_u8(team, &["TeamNum", "teamNum", "Team", "team"]);
            let score = number_field_u32(team, &["Score", "score"]);
            match (team_num, score) {
                (Some(0), Some(score)) => blue_score = score,
                (Some(1), Some(score)) => orange_score = score,
                _ => {}
            }
        }
    }
    (blue_score, orange_score)
}

#[derive(Default)]
struct GameHints {
    local_name: Option<String>,
    target_name: Option<String>,
    target_shortcut: Option<i64>,
    target_team: Option<u8>,
    has_target: bool,
}

fn extract_game_hints(game: &Value) -> GameHints {
    let mut hints = GameHints {
        has_target: bool_field(game, &["bHasTarget", "hasTarget"]).unwrap_or(false),
        ..Default::default()
    };
    if let Some(client) = string_field(game, &["client", "Client"]) {
        hints.local_name = Some(client.to_string());
    } else if let Some(me) = string_field(game, &["me", "Me"]) {
        hints.local_name = Some(me.to_string());
    }

    if let Some(target) = game.get("target").or_else(|| game.get("Target")) {
        hints.target_name = string_field(target, &["Name", "name"]).map(str::to_string);
        hints.target_shortcut = number_field(target, &["Shortcut", "shortcut"]);
        hints.target_team = number_field_u8(target, &["TeamNum", "teamNum", "Team", "team"])
            .and_then(standard_team);
    }

    hints
}

fn parse_players(
    data: &Value,
    current_local_name: &str,
    has_target: bool,
    cached_identity: &LocalPlayerIdentity,
    previous_players: &PlayerMap,
    match_scope: &str,
    preserve_previous_teams: bool,
) -> PlayerMap {
    let Some(players) = data
        .get("Players")
        .or_else(|| data.get("players"))
        .and_then(Value::as_array)
    else {
        return HashMap::new();
    };

    let mut parsed = HashMap::new();
    for (roster_index, player_payload) in players.iter().enumerate() {
        let Some(mut player) = parse_player_info(
            player_payload,
            current_local_name,
            has_target,
            cached_identity,
        ) else {
            continue;
        };
        let shortcut = number_field(player_payload, &["Shortcut", "shortcut"]);
        let key = PlayerKey::for_match(&player, match_scope, shortcut, roster_index);
        if let Some(previous) = previous_players.get(&key) {
            if preserve_previous_teams
                && player.team == NO_TEAM
                && let Some(previous_team) = standard_team(previous.team)
            {
                player.team = previous_team;
            }
            player.mmr.clone_from(&previous.mmr);
        }
        parsed.insert(key, player);
    }
    parsed
}

fn mode_player_count(data: &Value) -> Option<(usize, SessionModeSource)> {
    let players = data
        .get("Players")
        .or_else(|| data.get("players"))
        .and_then(Value::as_array)?;

    let has_active_flags = players
        .iter()
        .any(|player| bool_field(player, &["bHasCar", "hasCar", "has_car"]).is_some());
    let mut active_total = 0;
    let mut active_teams = [0_usize; 2];
    let mut roster_teams = [0_usize; 2];

    for player in players {
        let team = number_field_u8(player, &["TeamNum", "teamNum", "Team", "team"])
            .filter(|team| *team <= 1)
            .map(usize::from);
        if let Some(team) = team {
            roster_teams[team] += 1;
        }

        let active = !has_active_flags
            || bool_field(player, &["bHasCar", "hasCar", "has_car"]).unwrap_or(false);
        if active {
            active_total += 1;
            if let Some(team) = team {
                active_teams[team] += 1;
            }
        }
    }

    if !has_active_flags {
        active_total = players.len();
    }

    // A frame containing two players on one team is already enough to prove
    // that the match is at least 2v2, even if the opposing roster is late.
    let largest_active_team = active_teams.iter().copied().max().unwrap_or(0);
    let active_team_capacity = if largest_active_team >= 2 {
        largest_active_team * 2
    } else {
        0
    };
    // When a replaced bot remains in the payload, the smaller populated team
    // still reflects the actual playlist size (for example 2 vs 3 in 2v2).
    let roster_team_capacity = match roster_teams {
        [blue, orange] if blue > 0 && orange > 0 => blue.min(orange) * 2,
        [blue, 0] if blue >= 2 => blue * 2,
        [0, orange] if orange >= 2 => orange * 2,
        _ => 0,
    };
    let inferred = active_total
        .max(active_team_capacity)
        .max(roster_team_capacity);

    if inferred == 0 {
        return None;
    }

    let source = if inferred > active_total {
        SessionModeSource::TeamCapacity
    } else if has_active_flags {
        SessionModeSource::ActivePlayerCount
    } else {
        SessionModeSource::PlayerCount
    };
    Some((inferred, source))
}

fn parse_player_info(
    player_payload: &Value,
    current_local_name: &str,
    has_target: bool,
    cached_identity: &LocalPlayerIdentity,
) -> Option<PlayerInfo> {
    let name = string_field(player_payload, &["Name", "name"])
        .unwrap_or("")
        .trim()
        .to_string();
    if name.is_empty() {
        return None;
    }

    let primary_id =
        string_field(player_payload, &["PrimaryId", "primaryId", "primary_id"]).unwrap_or("");
    let (platform, is_bot) = parse_platform(primary_id);
    let player_identity = LocalPlayerIdentity {
        name: name.clone(),
        primary_id: primary_id.to_string(),
        platform: platform.clone(),
    };
    let mut is_local = bool_field(player_payload, &["IsLocalPlayer", "isLocalPlayer", "isMe"])
        .unwrap_or(false)
        || (!cached_identity.is_known()
            && !current_local_name.is_empty()
            && name.eq_ignore_ascii_case(current_local_name))
        || (cached_identity.is_known() && cached_identity.same_account(&player_identity));

    if has_target && cached_identity.is_known() && !cached_identity.same_account(&player_identity) {
        is_local = false;
    }

    let team = number_field_u8(player_payload, &["TeamNum", "teamNum", "Team", "team"])
        .and_then(standard_team)
        .unwrap_or(NO_TEAM);

    let boost = number_field(player_payload, &["Boost", "boost"]);

    Some(PlayerInfo {
        name: name.clone(),
        primary_id: primary_id.to_string(),
        platform,
        team,
        is_bot,
        is_local,
        boost: boost.and_then(checked_u8).unwrap_or(0),
        boost_known: boost.is_some(),
        score: number_field_u32(player_payload, &["Score", "score"]).unwrap_or(0),
        goals: number_field_u32(player_payload, &["Goals", "goals"]).unwrap_or(0),
        assists: number_field_u32(player_payload, &["Assists", "assists"]).unwrap_or(0),
        saves: number_field_u32(player_payload, &["Saves", "saves"]).unwrap_or(0),
        // Optional extension. Only the Dropshot dashboard consumes these values.
        dropshot_damage: number_field_u32(
            player_payload,
            &[
                "MatchBreakoutDamage",
                "BreakoutDamage",
                "DropshotDamage",
                "Damage",
                "matchBreakoutDamage",
                "breakoutDamage",
                "dropshotDamage",
                "damage",
            ],
        ),
        shots: number_field_u32(player_payload, &["Shots", "shots"]).unwrap_or(0),
        touches: number_field_u32(player_payload, &["Touches", "touches"]).unwrap_or(0),
        car_touches: number_field_u32(player_payload, &["CarTouches", "carTouches", "car_touches"])
            .unwrap_or(0),
        demos: number_field_u32(player_payload, &["Demos", "demos"]).unwrap_or(0),
        mmr: None,
    })
}

pub fn session_mode_hint_from_game(game: &Value) -> Option<&str> {
    session_mode_hint_with_source(game).map(|(hint, _)| hint)
}

fn session_mode_hint_with_source(game: &Value) -> Option<(&str, SessionModeSource)> {
    if let Some(mode) = number_field(
        game,
        &["PlaylistId", "PlaylistID", "playlistId", "playlist_id"],
    )
    .and_then(SessionMode::from_playlist_id)
    {
        return Some((mode.label(), SessionModeSource::PlaylistId));
    }

    const MODE_FIELDS: &[(&str, SessionModeSource)] = &[
        ("Playlist", SessionModeSource::PlaylistMetadata),
        ("playlist", SessionModeSource::PlaylistMetadata),
        ("PlaylistName", SessionModeSource::PlaylistMetadata),
        ("playlistName", SessionModeSource::PlaylistMetadata),
        ("GameMode", SessionModeSource::PlaylistMetadata),
        ("gameMode", SessionModeSource::PlaylistMetadata),
        ("Arena", SessionModeSource::MapIdentifier),
        ("arena", SessionModeSource::MapIdentifier),
        ("Map", SessionModeSource::MapIdentifier),
        ("map", SessionModeSource::MapIdentifier),
        ("MapName", SessionModeSource::MapIdentifier),
        ("mapName", SessionModeSource::MapIdentifier),
        ("GameInfo", SessionModeSource::MapIdentifier),
        ("gameInfo", SessionModeSource::MapIdentifier),
        ("Mutator", SessionModeSource::MapIdentifier),
        ("mutator", SessionModeSource::MapIdentifier),
        ("MutatorName", SessionModeSource::MapIdentifier),
        ("mutatorName", SessionModeSource::MapIdentifier),
        ("Rules", SessionModeSource::MapIdentifier),
        ("rules", SessionModeSource::MapIdentifier),
    ];

    MODE_FIELDS
        .iter()
        .filter_map(|(field, source)| string_field(game, &[*field]).map(|hint| (hint, *source)))
        .find(|(hint, _)| SessionMode::from_hint(hint).is_some())
        .or_else(|| {
            MODE_FIELDS.iter().find_map(|(field, source)| {
                string_field(game, &[*field]).map(|hint| (hint, *source))
            })
        })
}

pub fn parse_platform(id: &str) -> (String, bool) {
    if id.is_empty() {
        return ("Unknown".to_string(), false);
    }
    if id.eq_ignore_ascii_case("Unknown|0|0") {
        return ("BOT".to_string(), true);
    }
    // Avoid collecting split parts into a Vec
    let platform = id.split('|').next().unwrap_or("Unknown");

    // Use eq_ignore_ascii_case to avoid allocating a new String with to_lowercase
    if platform.eq_ignore_ascii_case("steam") {
        ("Steam".to_string(), false)
    } else if platform.eq_ignore_ascii_case("epic") {
        ("Epic".to_string(), false)
    } else if platform.eq_ignore_ascii_case("ps4")
        || platform.eq_ignore_ascii_case("ps5")
        || platform.eq_ignore_ascii_case("playstation")
        || platform.eq_ignore_ascii_case("psn")
    {
        ("PSN".to_string(), false)
    } else if platform.eq_ignore_ascii_case("xbox")
        || platform.eq_ignore_ascii_case("xboxone")
        || platform.eq_ignore_ascii_case("xboxseries")
        || platform.eq_ignore_ascii_case("xbl")
    {
        ("Xbox".to_string(), false)
    } else if platform.eq_ignore_ascii_case("switch") || platform.eq_ignore_ascii_case("nintendo") {
        ("Switch".to_string(), false)
    } else if platform.eq_ignore_ascii_case("bot") {
        ("BOT".to_string(), true)
    } else {
        (platform.to_string(), false)
    }
}

pub fn format_platform(platform: &str) -> &str {
    // Avoid allocating string in hot path by using eq_ignore_ascii_case
    if platform.eq_ignore_ascii_case("ps4")
        || platform.eq_ignore_ascii_case("ps5")
        || platform.eq_ignore_ascii_case("playstation")
        || platform.eq_ignore_ascii_case("psn")
    {
        "PSN"
    } else if platform.eq_ignore_ascii_case("xbox")
        || platform.eq_ignore_ascii_case("xboxone")
        || platform.eq_ignore_ascii_case("xboxseries")
        || platform.eq_ignore_ascii_case("xbl")
    {
        "Xbox"
    } else if platform.eq_ignore_ascii_case("steam") {
        "Steam"
    } else if platform.eq_ignore_ascii_case("epic") {
        "Epic"
    } else if platform.eq_ignore_ascii_case("switch") || platform.eq_ignore_ascii_case("nintendo") {
        "Switch"
    } else if platform.eq_ignore_ascii_case("bot") {
        "BOT"
    } else if platform.eq_ignore_ascii_case("unknown") {
        "Unknown"
    } else {
        platform
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn player_named<'a>(players: &'a PlayerMap, name: &str) -> &'a PlayerInfo {
        players
            .values()
            .find(|player| player.name == name)
            .unwrap_or_else(|| panic!("missing player {name}"))
    }

    fn player_named_mut<'a>(players: &'a mut PlayerMap, name: &str) -> &'a mut PlayerInfo {
        players
            .values_mut()
            .find(|player| player.name == name)
            .unwrap_or_else(|| panic!("missing player {name}"))
    }

    fn player_map(player: PlayerInfo) -> PlayerMap {
        let key = PlayerKey::from_account(&player).expect("test player needs account identity");
        HashMap::from([(key, player)])
    }

    fn context<'a>(
        cached_identity: &'a LocalPlayerIdentity,
        previous_players: &'a PlayerMap,
    ) -> StatsApiParseContext<'a> {
        StatsApiParseContext {
            current_local_name: "",
            cached_identity,
            previous_players,
            fallback_match_scope: "test-epoch",
            previous_match_scope: "guid123",
        }
    }

    #[test]
    fn parses_data_object_and_json_string() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let object = parse_stats_api_event(
            &json!({"Event": "UpdateState", "Data": {"MatchGuid": "abc"}}),
            context(&identity, &previous),
        );
        let encoded = parse_stats_api_event(
            &json!({"Event": "UpdateState", "Data": "{\"MatchGuid\":\"abc\"}"}),
            context(&identity, &previous),
        );

        assert_eq!(object.event_name, "UpdateState");
        assert_eq!(object.match_guid.as_deref(), Some("abc"));
        assert_eq!(encoded.match_guid.as_deref(), Some("abc"));
    }

    #[test]
    fn owned_parser_preserves_schema_fallbacks_and_moves_json_allocations() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let data = json!({
            "MatchGuid": "owned-test",
            "Game": {"Arena": "A long arena name whose allocation should be retained"},
            "Players": [{"Name": "Player", "PrimaryId": "Steam|1|0", "TeamNum": 0}]
        });
        for raw in [
            json!({"Event": "UpdateState", "Data": data}),
            json!({"Event": "UpdateState", "Data": data.to_string()}),
            json!({"event": "UpdateState", "data": data}),
            json!({"Event": "UpdateState", "Data": null, "data": data}),
            json!({"Event": "UpdateState", "Data": "malformed JSON"}),
            data.clone(),
            Value::String(data.to_string()),
        ] {
            let expected = parse_stats_api_event(&raw, context(&identity, &previous));
            let actual = parse_owned_stats_api_event(raw, context(&identity, &previous));
            assert_eq!(actual, expected);
        }
        let raw = json!({"Event": "UpdateState", "Data": data});
        let arena = raw["Data"]["Game"]["Arena"].as_str().unwrap().as_ptr();
        let actual = parse_owned_stats_api_event(raw, context(&identity, &previous));
        assert_eq!(
            actual.game().unwrap()["Arena"].as_str().unwrap().as_ptr(),
            arena
        );
    }

    #[test]
    fn normalizes_common_update_state_fields() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Game": {
                        "client": "Me",
                        "Arena": "HoopsStadium_P",
                        "Teams": [{"TeamNum": 0, "Score": 2}, {"TeamNum": 1, "Score": 1}],
                        "bHasWinner": true,
                        "Winner": "Blue"
                    },
                    "players": [
                        {"name": "Me", "primaryId": "Steam|1|0", "team": 0, "boost": 82},
                        {"name": "Opponent", "primaryId": "Epic|2|0", "team": 1}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(event.match_guid.as_deref(), Some("guid123"));
        assert_eq!(event.session_mode_hint.as_deref(), Some("HoopsStadium_P"));
        assert_eq!(event.score.blue_score, 2);
        assert_eq!(event.score.orange_score, 1);
        assert_eq!(event.winner_hint.as_deref(), Some("Blue"));
        assert_eq!(event.local_player_hint.as_ref().unwrap().name, "Me");
        assert_eq!(player_named(&event.players, "Me").boost, 82);
    }

    #[test]
    fn dropshot_damage_distinguishes_zero_from_unknown() {
        let identity = LocalPlayerIdentity::default();
        let previous = PlayerMap::new();
        let event = parse_stats_api_event(
            &json!({"Event":"UpdateState","Data":{"Game":{"Arena":"ShatterShot_P"},"Players":[
                {"Name":"A","TeamNum":0,"Damage":0},
                {"Name":"B","TeamNum":1,"MatchBreakoutDamage":17},
                {"Name":"C","TeamNum":1,"Damage":-1},
                {"Name":"D","TeamNum":0,"Shots":8}
            ]}}),
            context(&identity, &previous),
        );
        for (name, value) in [("A", Some(0)), ("B", Some(17)), ("C", None), ("D", None)] {
            assert_eq!(player_named(&event.players, name).dropshot_damage, value);
        }
    }

    #[test]
    fn duplicate_display_names_keep_distinct_account_keys() {
        let identity = LocalPlayerIdentity::default();
        let previous = PlayerMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "same-name-match",
                    "Players": [
                        {"Name": "Duplicate", "PrimaryId": "Steam|111|0", "TeamNum": 0},
                        {"Name": "Duplicate", "PrimaryId": "Epic|222|0", "TeamNum": 1}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(event.players.len(), 2);
        assert!(
            event
                .players
                .values()
                .all(|player| player.name == "Duplicate")
        );
        assert!(
            event
                .players
                .keys()
                .any(|key| key.as_str() == "steam:steam|111|0")
        );
        assert!(
            event
                .players
                .keys()
                .any(|key| key.as_str() == "epic:epic|222|0")
        );
    }

    #[test]
    fn incomplete_identity_fallbacks_are_distinct_and_match_scoped() {
        fn parse_fallbacks(match_guid: &str) -> Arc<PlayerMap> {
            let identity = LocalPlayerIdentity::default();
            let previous = PlayerMap::new();
            parse_stats_api_event(
                &json!({
                    "Event": "UpdateState",
                    "Data": {
                        "MatchGuid": match_guid,
                        "Players": [
                            {"Name": "Bot", "PrimaryId": "Unknown|0|0", "Shortcut": 7, "TeamNum": 0},
                            {"Name": "Bot", "PrimaryId": "Unknown|0|0", "Shortcut": 8, "TeamNum": 0}
                        ]
                    }
                }),
                context(&identity, &previous),
            )
            .players
        }

        let first = parse_fallbacks("match-a");
        let second = parse_fallbacks("match-b");
        assert_eq!(first.len(), 2);
        assert_eq!(second.len(), 2);
        assert!(first.keys().all(|key| !second.contains_key(key)));
    }

    #[test]
    fn numeric_fields_do_not_wrap_invalid_values() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "WinnerTeamNum": 2,
                    "Game": {
                        "Teams": [
                            {"TeamNum": 0, "Score": -1},
                            {"TeamNum": 1, "Score": 2}
                        ],
                        "Target": {"Name": "Me", "TeamNum": 2}
                    },
                    "Players": [
                        {
                            "Name": "Me",
                            "PrimaryId": "Steam|1|0",
                            "TeamNum": 2,
                            "Boost": 300,
                            "Score": -5,
                            "Goals": -1,
                            "Touches": -10
                        }
                    ]
                }
            }),
            context(&identity, &previous),
        );

        let player = player_named(&event.players, "Me");
        assert_eq!(event.winner_team_num, None);
        assert_eq!(event.score.blue_score, 0);
        assert_eq!(event.score.orange_score, 2);
        assert_eq!(event.target_team, None);
        assert_eq!(player.team, NO_TEAM);
        assert_eq!(player.boost, 0);
        assert!(player.boost_known);
        assert_eq!(player.score, 0);
        assert_eq!(player.goals, 0);
        assert_eq!(player.touches, 0);
    }

    #[test]
    fn partial_player_frames_preserve_known_team_by_player_key() {
        let identity = LocalPlayerIdentity::default();
        let previous = player_map(PlayerInfo {
            name: "Player".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
            team: 1,
            ..Default::default()
        });
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Players": [
                        {"Name": "Player", "PrimaryId": "Steam|1|0"},
                        {"Name": "Unknown", "PrimaryId": "Epic|2|0", "TeamNum": 2}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(player_named(&event.players, "Player").team, 1);
        assert_eq!(player_named(&event.players, "Unknown").team, NO_TEAM);
    }

    #[test]
    fn previous_match_team_is_not_carried_into_a_new_match() {
        let identity = LocalPlayerIdentity::default();
        let previous = player_map(PlayerInfo {
            name: "Player".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
            team: 1,
            ..Default::default()
        });
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "new-guid",
                    "Players": [
                        {"Name": "Player", "PrimaryId": "Steam|1|0"}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(player_named(&event.players, "Player").team, NO_TEAM);
    }

    #[test]
    fn unknown_team_fallback_key_stays_stable_across_partial_frames() {
        let identity = LocalPlayerIdentity::default();
        let first = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Players": [
                        {"Name": "Bot", "PrimaryId": "Unknown|0|0", "Shortcut": 7, "TeamNum": 1}
                    ]
                }
            }),
            context(&identity, &PlayerMap::new()),
        );
        let second = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Players": [
                        {"Name": "Bot", "PrimaryId": "Unknown|0|0", "Shortcut": 7}
                    ]
                }
            }),
            context(&identity, &first.players),
        );

        assert_eq!(first.players.keys().next(), second.players.keys().next());
        assert_eq!(player_named(&second.players, "Bot").team, 1);
    }

    #[test]
    fn marks_replay_update_state() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "Game": {
                        "bReplay": true
                    }
                }
            }),
            context(&identity, &previous),
        );

        assert!(event.is_replay);
    }

    #[test]
    fn local_player_resolves_through_cached_identity_without_flag() {
        let identity = LocalPlayerIdentity {
            name: "CachedName".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
        };
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "Players": [
                        {"Name": "Renamed", "PrimaryId": "Steam|1|0", "TeamNum": 1},
                        {"Name": "Opponent", "PrimaryId": "Epic|2|0", "TeamNum": 0}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert!(player_named(&event.players, "Renamed").is_local);
        assert_eq!(event.local_player_hint.as_ref().unwrap().team, 1);
    }

    #[test]
    fn spectator_target_does_not_establish_local_player() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "Players": [
                        {"Name": "cyberPeng", "PrimaryId": "Steam|1|0", "TeamNum": 0},
                        {"Name": "Opponent", "PrimaryId": "Epic|2|0", "TeamNum": 1}
                    ],
                    "Game": {
                        "bHasTarget": true,
                        "Target": {"Name": "cyberPeng", "TeamNum": 0}
                    }
                }
            }),
            context(&identity, &previous),
        );

        assert!(!player_named(&event.players, "cyberPeng").is_local);
        assert!(!player_named(&event.players, "Opponent").is_local);
        assert!(event.local_player_hint.is_none());
    }

    #[test]
    fn spectator_shortcut_does_not_establish_local_player() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "Players": [
                        {
                            "Name": "WindowsPlayer",
                            "PrimaryId": "Steam|1|0",
                            "Shortcut": 5,
                            "TeamNum": 1
                        },
                        {
                            "Name": "Opponent",
                            "PrimaryId": "Epic|2|0",
                            "Shortcut": 6,
                            "TeamNum": 0
                        }
                    ],
                    "Game": {
                        "bHasTarget": true,
                        "Target": {"Shortcut": 5, "TeamNum": 1}
                    }
                }
            }),
            context(&identity, &previous),
        );

        assert!(!player_named(&event.players, "WindowsPlayer").is_local);
        assert!(!player_named(&event.players, "Opponent").is_local);
        assert!(event.local_player_hint.is_none());
    }

    #[test]
    fn freeplay_shape_maps_to_freeplay_mode() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "",
                    "Players": [{"Name": "Me", "PrimaryId": "Steam|1|0", "TeamNum": 0}]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(
            event.mode.inference(),
            ModeInference {
                mode: SessionMode::Freeplay,
                source: SessionModeSource::FreeplayShape,
            }
        );
    }

    #[test]
    fn mode_uses_active_players_when_roster_contains_inactive_replacement() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Game": {
                        "Arena": "Stadium_P"
                    },
                    "Players": [
                        {"Name": "Me", "PrimaryId": "Steam|1|0", "TeamNum": 0, "bHasCar": true},
                        {"Name": "Mate", "PrimaryId": "Epic|2|0", "TeamNum": 0, "bHasCar": true},
                        {"Name": "Opp1", "PrimaryId": "Xbox|3|0", "TeamNum": 1, "bHasCar": true},
                        {"Name": "Opp2", "PrimaryId": "PS4|4|0", "TeamNum": 1, "bHasCar": true},
                        {"Name": "StaleBot", "PrimaryId": "Unknown|0|0", "TeamNum": 1, "bHasCar": false}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(event.player_count, Some(5));
        assert_eq!(event.mode.player_count, Some(4));
        assert_eq!(event.mode.session_mode(), SessionMode::Twos);
        assert_eq!(
            event.mode.inference().source,
            SessionModeSource::ActivePlayerCount
        );
    }

    #[test]
    fn bullet_ball_uses_playlist_metadata_without_claiming_shared_labs_arena() {
        for game in [
            json!({"PlaylistId": 92, "Arena": "Labs_Octagon_Vent_P"}),
            json!({"playlistId": "92", "Arena": "Stadium_P"}),
            json!({"GameMode": "BulletBall", "Arena": "Stadium_P"}),
            json!({"PlaylistName": "Bullet Ball", "Arena": "Stadium_P"}),
        ] {
            let (hint, source) = session_mode_hint_with_source(&game).unwrap();
            assert_eq!(SessionMode::from_hint(hint), Some(SessionMode::BulletBall));
            assert_eq!(
                source,
                if game.get("PlaylistId").is_some() || game.get("playlistId").is_some() {
                    SessionModeSource::PlaylistId
                } else {
                    SessionModeSource::PlaylistMetadata
                }
            );
        }
        assert_eq!(SessionMode::from_hint("Labs_Octagon_Vent_P"), None);
        assert_eq!(
            SessionMode::from_hint("Bullet-Ball"),
            Some(SessionMode::BulletBall)
        );
    }

    #[test]
    fn mode_uses_playlist_hint_over_generic_arena_and_partial_roster() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Game": {
                        "Arena": "Stadium_P",
                        "PlaylistName": "Ranked Doubles 2v2"
                    },
                    "Players": [
                        {"Name": "Me", "PrimaryId": "Steam|1|0", "TeamNum": 0},
                        {"Name": "Opp1", "PrimaryId": "Xbox|3|0", "TeamNum": 1}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(
            event.session_mode_hint.as_deref(),
            Some("Ranked Doubles 2v2")
        );
        assert_eq!(event.mode.session_mode(), SessionMode::Twos);
        assert_eq!(
            event.mode.inference().source,
            SessionModeSource::PlaylistMetadata
        );
    }

    #[test]
    fn mode_uses_team_capacity_when_opposing_roster_is_late() {
        let identity = LocalPlayerIdentity::default();
        let previous = HashMap::new();
        let event = parse_stats_api_event(
            &json!({
                "Event": "UpdateState",
                "Data": {
                    "MatchGuid": "guid123",
                    "Game": {"Arena": "Stadium_P"},
                    "Players": [
                        {"Name": "Me", "PrimaryId": "Steam|1|0", "TeamNum": 0},
                        {"Name": "Mate", "PrimaryId": "Epic|2|0", "TeamNum": 0}
                    ]
                }
            }),
            context(&identity, &previous),
        );

        assert_eq!(event.player_count, Some(2));
        assert_eq!(event.mode.player_count, Some(4));
        assert_eq!(event.mode.session_mode(), SessionMode::Twos);
        assert_eq!(
            event.mode.inference().source,
            SessionModeSource::TeamCapacity
        );
    }

    #[test]
    fn roster_signature_ignores_boost_and_stats() {
        let first = player_map(PlayerInfo {
            name: "Me".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
            team: 0,
            is_local: true,
            boost: 12,
            score: 5,
            ..Default::default()
        });
        let mut second = first.clone();
        player_named_mut(&mut second, "Me").boost = 99;
        player_named_mut(&mut second, "Me").score = 500;
        player_named_mut(&mut second, "Me").touches = 40;

        assert_eq!(
            RosterSignature::from_players(&first),
            RosterSignature::from_players(&second)
        );
    }

    #[test]
    fn roster_signature_changes_on_identity_team_or_local_changes() {
        let first = player_map(PlayerInfo {
            name: "Me".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
            team: 0,
            is_local: true,
            ..Default::default()
        });
        let mut team_changed = first.clone();
        player_named_mut(&mut team_changed, "Me").team = 1;
        let mut local_changed = first.clone();
        player_named_mut(&mut local_changed, "Me").is_local = false;
        let identity_changed = player_map(PlayerInfo {
            name: "Other".to_string(),
            primary_id: "Steam|2|0".to_string(),
            platform: "Steam".to_string(),
            team: 0,
            is_local: true,
            ..Default::default()
        });

        let original = RosterSignature::from_players(&first);
        assert_ne!(original, RosterSignature::from_players(&team_changed));
        assert_ne!(original, RosterSignature::from_players(&local_changed));
        assert_ne!(original, RosterSignature::from_players(&identity_changed));
    }

    #[test]
    fn result_signature_matches_ready_up_duplicate_winner_frames() {
        let first = result_signature(SessionMode::Hoops, Some(0), 1, 0, "Blue");
        let ready_up = result_signature(SessionMode::Hoops, Some(0), 1, 0, "Blue");
        assert_eq!(first, ready_up);
    }
}
