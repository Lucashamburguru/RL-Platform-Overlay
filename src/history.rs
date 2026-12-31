mod database;
use crate::session::{MatchResult, SessionMode, SessionState};
use crate::state::{AppState, NO_TEAM, PlayerInfo, PlayerKey, config_dir, standard_team};
#[cfg(test)]
use database::{
    cleanup_local_history_rows, init_schema, is_corruption_error, migrate_database_platforms,
};
pub use database::{
    initialize_database, initialize_database_at, initialize_database_at_with_recovery,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(thiserror::Error, Debug)]
pub enum HistoryError {
    #[error("The player or note changed. Reload history before editing again.")]
    StaleNote,
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Config directory error: {0}")]
    ConfigDir(String),
    #[error("Mutex lock poisoned: {0}")]
    MutexPoisoned(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerHistorySummary {
    pub player_key: String,
    // Populated only for the History page. Lobby snapshots omit the database ID.
    pub(crate) history_id: i64,
    pub(crate) note: String,
    pub name: String,
    pub platform: String,
    pub name_normalized: String,
    pub platform_normalized: String,
    pub games_with: u32,
    pub games_against: u32,
    pub wins_with: u32,
    pub losses_with: u32,
    pub wins_against: u32,
    pub losses_against: u32,
    pub last_seen_unix_ms: i64,
}

impl PlayerHistorySummary {
    pub fn total_games(&self) -> u32 {
        self.games_with + self.games_against
    }
}

fn player_history_summary_from_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<PlayerHistorySummary> {
    let name: String = row.get(1)?;
    let platform: String = row.get(2)?;
    Ok(PlayerHistorySummary {
        player_key: row.get(0)?,
        history_id: 0,
        note: String::new(),
        name_normalized: name.to_ascii_lowercase(),
        platform_normalized: crate::stats_api_parser::format_platform(&platform)
            .to_ascii_lowercase(),
        name,
        platform,
        games_with: row.get(3)?,
        games_against: row.get(4)?,
        wins_with: row.get(5)?,
        losses_with: row.get(6)?,
        wins_against: row.get(7)?,
        losses_against: row.get(8)?,
        last_seen_unix_ms: row.get(9)?,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryTotals {
    pub matches: u32,
    pub players: u32,
    pub wins: u32,
    pub losses: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryPlayersSnapshot {
    pub players: Vec<PlayerHistorySummary>,
    pub revision: u64,
    pub refreshing: bool,
    pub loaded: bool,
    pub error: String,
}

pub fn player_key(player: &PlayerInfo) -> Option<PlayerKey> {
    PlayerKey::from_account(player)
}

fn with_connection<F, T>(state: &AppState, f: F) -> Result<T, HistoryError>
where
    F: FnOnce(&Connection) -> Result<T, HistoryError>,
{
    with_connection_mut(state, |conn| f(conn))
}

fn with_connection_mut<F, T>(state: &AppState, f: F) -> Result<T, HistoryError>
where
    F: FnOnce(&mut Connection) -> Result<T, HistoryError>,
{
    let mut guard = state
        .history
        .conn
        .lock()
        .map_err(|e| HistoryError::MutexPoisoned(e.to_string()))?;
    if guard.is_none() {
        match initialize_database_at_with_recovery(state.paths.config_dir.clone()) {
            Ok((conn, recovery_message)) => {
                *guard = Some(conn);
                if let Some(message) = recovery_message
                    && let Ok(mut status) = state.history.status.lock()
                {
                    *status = message;
                }
            }
            Err(e) => return Err(e),
        }
    }
    if let Some(conn) = guard.as_mut() {
        f(conn)
    } else {
        Err(HistoryError::ConfigDir(
            "Database connection is missing".to_string(),
        ))
    }
}

pub(crate) fn invalidate_lobby_history(state: &AppState) {
    let mut generation = state
        .history
        .lobby_generation
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *generation += 1;
    state
        .history
        .player_summaries
        .store(Arc::new(HashMap::new()));
}

pub fn refresh_lobby_history(state: &Arc<AppState>) {
    let request = {
        let mut generation = state
            .history
            .lobby_generation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *generation += 1;
        *generation
    };
    let config = state.system.config.load();
    if !config.history_enabled
        || (!config.lobby_history_indicators_enabled
            && !config.encounter_notices_enabled
            && !config.lobby_notes_enabled)
    {
        let generation = state
            .history
            .lobby_generation
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *generation == request {
            state
                .history
                .player_summaries
                .store(Arc::new(HashMap::new()));
        }
        return;
    }
    drop(config);

    let players = state.game.players.load();
    let local_identity = state.game.local_player_identity.load();
    let local_player_name = state.game.local_player_name.load();
    let keys: Vec<String> = players
        .values()
        .filter(|player| !is_local_history_player(player, &local_identity, &local_player_name))
        .filter_map(player_key)
        .map(|key| key.as_str().to_string())
        .collect();

    let state_clone = state.clone();
    let revision = state.history.revision.load(Ordering::SeqCst);
    let run = move || {
        let result = load_summaries(&state_clone, &keys);
        publish_lobby_history(&state_clone, request, revision, result);
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(run);
    } else {
        run();
    }
}

fn publish_lobby_history(
    state: &Arc<AppState>,
    request: u64,
    revision: u64,
    result: Result<HashMap<String, PlayerHistorySummary>, HistoryError>,
) {
    let publication = state
        .history
        .publication_mutex
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let generation = state
        .history
        .lobby_generation
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if request != *generation || revision != state.history.revision.load(Ordering::SeqCst) {
        return;
    }
    let status = match result {
        Ok(summaries) => {
            state.history.player_summaries.store(Arc::new(summaries));
            "History ready.".to_owned()
        }
        Err(error) => format!("History error: {error}"),
    };
    drop(generation);
    drop(publication);
    set_status(state, &status);
}

fn is_local_history_player(
    player: &PlayerInfo,
    local_identity: &crate::state::LocalPlayerIdentity,
    local_player_name: &str,
) -> bool {
    if player.is_local {
        return true;
    }

    let player_name = player.name.trim();
    if !local_player_name.trim().is_empty()
        && player_name.eq_ignore_ascii_case(local_player_name.trim())
    {
        return true;
    }

    if !local_identity.is_known() {
        return false;
    }

    let same_account = !player.primary_id.trim().is_empty()
        && !player.platform.trim().is_empty()
        && local_identity
            .primary_id
            .eq_ignore_ascii_case(player.primary_id.trim())
        && local_identity
            .platform
            .eq_ignore_ascii_case(player.platform.trim());

    same_account || player_name.eq_ignore_ascii_case(local_identity.name.trim())
}

pub fn refresh_totals(state: &Arc<AppState>) {
    if !state.system.config.load().history_enabled {
        state
            .history
            .totals
            .store(Arc::new(HistoryTotals::default()));
        set_status(state, "History disabled.");
        return;
    }

    let state_clone = state.clone();
    let revision = state.history.revision.load(Ordering::SeqCst);
    let run = move || {
        let result = load_totals(&state_clone);
        let _publication = state_clone
            .history
            .publication_mutex
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if revision != state_clone.history.revision.load(Ordering::SeqCst) {
            return;
        }
        match result {
            Ok(totals) => {
                state_clone.history.totals.store(Arc::new(totals));
                set_status(&state_clone, "History ready.");
            }
            Err(error) => set_status(&state_clone, &format!("History error: {error}")),
        }
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(run);
    } else {
        run();
    }
}

pub fn request_all_player_history_refresh(state: &Arc<AppState>, force: bool) {
    if !state.system.config.load().history_enabled {
        state
            .history
            .all_players_snapshot
            .store(Arc::new(HistoryPlayersSnapshot::default()));
        return;
    }

    let revision = state.history.revision.load(Ordering::SeqCst);
    let current = state.history.all_players_snapshot.load();
    if !force && current.loaded && current.revision == revision {
        return;
    }
    if state
        .history
        .all_players_refresh_running
        .swap(true, Ordering::SeqCst)
    {
        return;
    }

    state
        .history
        .all_players_snapshot
        .store(Arc::new(HistoryPlayersSnapshot {
            refreshing: true,
            ..(**current).clone()
        }));

    let state_clone = state.clone();
    let run = move || {
        let snapshot = match load_all_player_summaries(&state_clone) {
            Ok(players) => {
                set_status(&state_clone, "History ready.");
                HistoryPlayersSnapshot {
                    players,
                    revision,
                    refreshing: false,
                    loaded: true,
                    error: String::new(),
                }
            }
            Err(error) => {
                let previous = state_clone.history.all_players_snapshot.load();
                set_status(&state_clone, &format!("History error: {error}"));
                HistoryPlayersSnapshot {
                    refreshing: false,
                    error: error.to_string(),
                    ..(**previous).clone()
                }
            }
        };
        publish_player_snapshot(&state_clone, revision, snapshot);
        state_clone
            .history
            .all_players_refresh_running
            .store(false, Ordering::SeqCst);
        refresh_totals(&state_clone);
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(run);
    } else {
        run();
    }
}

pub fn record_completed_match(state: &Arc<AppState>, session: &SessionState) {
    if !state.system.config.load().history_enabled {
        return;
    }
    if (session.last_result == MatchResult::Unknown && !session.active_mode.is_free_for_all())
        || session.active_match_id.trim().is_empty()
        || session.local_team.and_then(standard_team).is_none()
    {
        return;
    }

    let match_roster = state.game.match_roster.load();
    let live_players = state.game.players.load();
    let players = if match_roster.is_empty() {
        live_players.values().cloned().collect::<Vec<_>>()
    } else {
        match_roster.values().cloned().collect::<Vec<_>>()
    };

    let state_clone = state.clone();
    let session_clone = session.clone();

    let run = move || match insert_completed_match(&state_clone, &session_clone, players.iter()) {
        Ok(inserted) => {
            if inserted {
                set_status(&state_clone, "Match saved to history.");
                state_clone.history.revision.fetch_add(1, Ordering::SeqCst);
                refresh_totals(&state_clone);
                refresh_lobby_history(&state_clone);
            }
        }
        Err(error) => set_status(&state_clone, &format!("History save failed: {error}")),
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(run);
    } else {
        run();
    }
}

fn publish_player_snapshot(state: &AppState, revision: u64, snapshot: HistoryPlayersSnapshot) {
    let _publication = state
        .history
        .publication_mutex
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if revision == state.history.revision.load(Ordering::SeqCst) {
        state.history.all_players_snapshot.store(Arc::new(snapshot));
        state.request_ui_repaint();
    }
}

pub fn load_all_player_summaries(
    state: &AppState,
) -> Result<Vec<PlayerHistorySummary>, HistoryError> {
    with_connection(state, load_all_player_summaries_on_conn)
}

const SUMMARY_COLUMNS: &str = "SELECT
                p.player_key,
                p.latest_name,
                p.platform,
                COALESCE(SUM(CASE WHEN mp.role = 'teammate' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN mp.role = 'opponent' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN mp.role = 'teammate' AND m.result = 'win' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN mp.role = 'teammate' AND m.result = 'loss' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN mp.role = 'opponent' AND m.result = 'win' THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN mp.role = 'opponent' AND m.result = 'loss' THEN 1 ELSE 0 END), 0),
                p.last_seen_unix_ms";

fn load_all_player_summaries_on_conn(
    conn: &Connection,
) -> Result<Vec<PlayerHistorySummary>, HistoryError> {
    let mut stmt = conn.prepare(&format!(
        "{SUMMARY_COLUMNS},
                p.id,
                COALESCE(n.note, '')
             FROM players p
             LEFT JOIN player_notes n ON n.player_id = p.id
             JOIN match_players mp ON mp.player_id = p.id
                AND mp.role IN ('teammate', 'opponent')
             LEFT JOIN matches m ON m.id = mp.match_id
             GROUP BY p.id
             ORDER BY p.last_seen_unix_ms DESC, p.latest_name COLLATE NOCASE",
    ))?;

    let rows = stmt.query_map([], |row| {
        let mut summary = player_history_summary_from_row(row)?;
        summary.history_id = row.get(10)?;
        summary.note = row.get(11)?;
        Ok(summary)
    })?;

    let mut summaries = Vec::new();
    for row in rows {
        summaries.push(row?);
    }

    Ok(summaries)
}

pub fn load_totals(state: &AppState) -> Result<HistoryTotals, HistoryError> {
    with_connection(state, load_totals_on_conn)
}

fn load_totals_on_conn(conn: &Connection) -> Result<HistoryTotals, HistoryError> {
    let (matches, wins, losses) = conn.query_row(
        "SELECT COUNT(*),
                COUNT(CASE WHEN result = 'win' THEN 1 END),
                COUNT(CASE WHEN result = 'loss' THEN 1 END)
         FROM matches",
        [],
        |row| {
            Ok((
                row.get::<_, u32>(0)?,
                row.get::<_, u32>(1)?,
                row.get::<_, u32>(2)?,
            ))
        },
    )?;
    let players = conn.query_row(
        "SELECT COUNT(DISTINCT p.id)
             FROM players p
             JOIN match_players mp ON mp.player_id = p.id
             WHERE mp.role IN ('teammate', 'opponent')",
        [],
        |row| row.get::<_, u32>(0),
    )?;
    Ok(HistoryTotals {
        matches,
        players,
        wins,
        losses,
    })
}

pub(crate) type NoteSave = Arc<std::sync::OnceLock<Result<u64, String>>>;

fn save_note(
    state: &AppState,
    id: i64,
    key: &str,
    expected: &str,
    text: &str,
) -> Result<u64, HistoryError> {
    with_connection_mut(state, |conn| {
        let tx = conn.transaction()?;
        // Require the same row as well as the account. A draft from before
        // Clear History must not be attached to a newly encountered player.
        let current: Option<String> = tx
            .query_row(
                "SELECT COALESCE(n.note,'') FROM players p
             LEFT JOIN player_notes n ON n.player_id=p.id
             WHERE p.id=?1 AND p.player_key=?2",
                params![id, key],
                |row| row.get(0),
            )
            .optional()?;
        if current.as_deref() != Some(expected) {
            return Err(HistoryError::StaleNote);
        }
        if text.trim().is_empty() {
            tx.execute("DELETE FROM player_notes WHERE player_id=?1", [id])?;
        } else {
            tx.execute(
                "INSERT INTO player_notes(player_id,note) VALUES (?1,?2)
                ON CONFLICT(player_id) DO UPDATE SET note=excluded.note",
                params![id, text],
            )?;
        }
        tx.commit()?;
        Ok(state.history.revision.fetch_add(1, Ordering::SeqCst) + 1)
    })
}

pub(crate) fn start_save_note(
    state: &Arc<AppState>,
    player: &PlayerHistorySummary,
    text: String,
) -> NoteSave {
    let result = NoteSave::default();
    let state = state.clone();
    let id = player.history_id;
    let key = player.player_key.clone();
    let expected = player.note.clone();
    let done = result.clone();
    tokio::task::spawn_blocking(move || {
        let saved = save_note(&state, id, &key, &expected, &text).map_err(|e| e.to_string());
        if saved.is_ok() && state.system.config.load().lobby_notes_enabled {
            refresh_lobby_history(&state);
        }
        let _ = done.set(saved);
        state.request_ui_repaint();
    });
    result
}

pub fn clear_history(state: &AppState) -> Result<(), HistoryError> {
    let _publication = state
        .history
        .publication_mutex
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    with_connection_mut(state, |conn| {
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM match_players", [])?;
        tx.execute("DELETE FROM matches", [])?;
        tx.execute("DELETE FROM players", [])?;
        tx.commit()?;
        let revision = state.history.revision.fetch_add(1, Ordering::SeqCst) + 1;
        state
            .history
            .player_summaries
            .store(Arc::new(HashMap::new()));
        state
            .history
            .totals
            .store(Arc::new(HistoryTotals::default()));
        state
            .history
            .all_players_snapshot
            .store(Arc::new(HistoryPlayersSnapshot {
                loaded: true,
                revision,
                ..Default::default()
            }));
        Ok(())
    })
}

pub fn start_clear_history(state: Arc<AppState>) {
    if state.history.clear_running.swap(true, Ordering::SeqCst) {
        return;
    }
    state
        .history
        .clear_status
        .store(Arc::new(crate::state::MaintenanceStatus::Running));
    tokio::task::spawn_blocking(move || {
        let result = match clear_history(&state) {
            Ok(()) => crate::state::MaintenanceStatus::Success(
                "History and notes cleared. New completed matches will still be recorded.".into(),
            ),
            Err(error) => crate::state::MaintenanceStatus::Failed(error.to_string()),
        };
        state.history.clear_status.store(Arc::new(result));
        state.history.clear_running.store(false, Ordering::SeqCst);
    });
}

fn load_summaries(
    state: &AppState,
    keys: &[String],
) -> Result<HashMap<String, PlayerHistorySummary>, HistoryError> {
    if keys.is_empty() {
        return Ok(HashMap::new());
    }

    let config = state.system.config.load();
    let notes = config.history_enabled && config.lobby_notes_enabled;
    with_connection(state, |conn| load_summaries_on_conn(conn, keys, notes))
}

fn load_summaries_on_conn(
    conn: &Connection,
    keys: &[String],
    notes: bool,
) -> Result<HashMap<String, PlayerHistorySummary>, HistoryError> {
    let placeholders = vec!["?"; keys.len()].join(", ");
    let note_column = if notes {
        ", (SELECT note FROM player_notes WHERE player_id = p.id)"
    } else {
        ""
    };
    let sql = format!(
        "{SUMMARY_COLUMNS}{note_column}
             FROM players p
             JOIN match_players mp ON mp.player_id = p.id
                AND mp.role IN ('teammate', 'opponent')
             LEFT JOIN matches m ON m.id = mp.match_id
             WHERE p.player_key IN ({placeholders})
             GROUP BY p.id"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(keys), |row| {
        let mut summary = player_history_summary_from_row(row)?;
        if notes && let Some(note) = row.get::<_, Option<String>>(10)? {
            summary.note = note.split_whitespace().collect::<Vec<_>>().join(" ");
        }
        Ok(summary)
    })?;

    let mut summaries = HashMap::new();
    for row in rows {
        let summary = row?;
        summaries.insert(summary.player_key.clone(), summary);
    }
    Ok(summaries)
}

fn insert_completed_match<'a>(
    state: &AppState,
    session: &SessionState,
    players: impl Iterator<Item = &'a PlayerInfo>,
) -> Result<bool, HistoryError> {
    with_connection_mut(state, |conn| {
        insert_completed_match_on_conn(conn, session, players, current_unix_ms())
    })
}

fn insert_completed_match_on_conn<'a>(
    conn: &mut Connection,
    session: &SessionState,
    players: impl Iterator<Item = &'a PlayerInfo>,
    ended_unix_ms: i64,
) -> Result<bool, HistoryError> {
    let tx = conn.transaction()?;
    let local_team = session
        .local_team
        .and_then(standard_team)
        .unwrap_or(NO_TEAM);

    let inserted = tx.execute(
        "INSERT OR IGNORE INTO matches
             (match_guid, mode, result, blue_score, orange_score, local_team, ended_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            session.active_match_id,
            mode_key(session.active_mode),
            result_key(session.last_result),
            session.blue_score,
            session.orange_score,
            local_team,
            ended_unix_ms,
        ],
    )?;

    if inserted == 0 {
        return Ok(false);
    }

    let match_id = tx.last_insert_rowid();
    for player in players {
        if player.is_local {
            continue;
        }
        let Some(key) = player_key(player) else {
            continue;
        };
        tx.execute(
            "INSERT INTO players
             (player_key, latest_name, platform, primary_id, first_seen_unix_ms, last_seen_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT(player_key) DO UPDATE SET
                latest_name=excluded.latest_name,
                platform=excluded.platform,
                primary_id=excluded.primary_id,
                last_seen_unix_ms=excluded.last_seen_unix_ms",
            params![
                key.as_str(),
                player.name.trim(),
                player.platform.trim(),
                player.primary_id.trim(),
                ended_unix_ms,
            ],
        )?;

        let player_id = tx.query_row(
            "SELECT id FROM players WHERE player_key = ?1",
            params![key.as_str()],
            |row| row.get::<_, i64>(0),
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO match_players
             (match_id, player_id, team, role, score, goals, saves, touches, demos)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                match_id,
                player_id,
                player.team,
                player_role(player, local_team, session.active_mode),
                player.score,
                player.goals,
                player.saves,
                player.touches,
                player.demos,
            ],
        )?;
    }

    tx.commit()?;
    Ok(true)
}

fn player_role(player: &PlayerInfo, local_team: u8, mode: SessionMode) -> &'static str {
    if player.is_local {
        "local"
    } else if standard_team(player.team).is_none() || standard_team(local_team).is_none() {
        "unknown"
    } else if mode.is_free_for_all() {
        "opponent"
    } else if player.team == local_team {
        "teammate"
    } else {
        "opponent"
    }
}

fn mode_key(mode: SessionMode) -> &'static str {
    match mode {
        SessionMode::Ones => "ones",
        SessionMode::Twos => "twos",
        SessionMode::Threes => "threes",
        SessionMode::Hoops => "hoops",
        SessionMode::Dropshot => "dropshot",
        SessionMode::Snowday => "snowday",
        SessionMode::Knockout => "knockout",
        SessionMode::BulletBall => "bullet_ball",
        SessionMode::Quads => "quads",
        SessionMode::Rumble => "rumble",
        SessionMode::Heatseeker => "heatseeker",
        SessionMode::OtherPlaylist(_) => mode.other_playlist_key(),
        SessionMode::Freeplay => "freeplay",
        SessionMode::Unknown => "unknown",
    }
}

fn result_key(result: MatchResult) -> &'static str {
    match result {
        MatchResult::Win => "win",
        MatchResult::Loss => "loss",
        MatchResult::Unknown => "unknown",
    }
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(duration_millis_i64)
        .unwrap_or_default()
}

fn duration_millis_i64(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

fn set_status(state: &Arc<AppState>, message: &str) {
    if let Ok(mut status) = state.history.status.lock() {
        *status = message.to_string();
    }
    state.request_ui_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_lobby_results_cannot_replace_newer_or_disabled_views() {
        let state = AppState::new();
        let revision = state.history.revision.load(Ordering::SeqCst);
        state.update_config(|config| config.history_enabled = true);
        let rows = |key: &str| {
            Ok(HashMap::from([(
                key.to_owned(),
                PlayerHistorySummary::default(),
            )]))
        };
        invalidate_lobby_history(&state);
        let old = *state.history.lobby_generation.lock().unwrap();
        invalidate_lobby_history(&state);
        publish_lobby_history(&state, old + 1, revision, rows("new"));
        publish_lobby_history(&state, old, revision, rows("old"));
        assert!(state.history.player_summaries.load().contains_key("new"));
        state.update_config(|config| config.history_enabled = false);
        publish_lobby_history(&state, old + 1, revision, rows("old"));
        assert!(state.history.player_summaries.load().is_empty());
    }

    #[tokio::test]
    async fn clear_returns_without_waiting_for_database_and_rejects_stale_views() {
        let state = AppState::new();
        let old_revision = state.history.revision.load(Ordering::SeqCst);
        {
            let _database_busy = state.history.conn.lock().unwrap();
            start_clear_history(state.clone());
            start_clear_history(state.clone());
            assert!(state.history.clear_running.load(Ordering::SeqCst));
            assert!(matches!(
                &**state.history.clear_status.load(),
                crate::state::MaintenanceStatus::Running
            ));
        }
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.history.clear_running.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            state.history.revision.load(Ordering::SeqCst),
            old_revision + 1
        );
        assert!(matches!(
            &**state.history.clear_status.load(),
            crate::state::MaintenanceStatus::Success(_)
        ));
        publish_player_snapshot(
            &state,
            old_revision,
            HistoryPlayersSnapshot {
                loaded: true,
                revision: old_revision,
                players: vec![PlayerHistorySummary {
                    name: "stale result".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        assert!(state.history.all_players_snapshot.load().players.is_empty());
    }
    use crate::session::{MatchResult, SessionMode, SessionState};
    use crate::state::PlayerInfo;

    fn query_summary(
        conn: &Connection,
        player_key: &str,
    ) -> Result<Option<PlayerHistorySummary>, HistoryError> {
        Ok(load_summaries_on_conn(conn, &[player_key.to_owned()], false)?.remove(player_key))
    }

    #[test]
    fn player_key_skips_bots_and_unknown_players() {
        let bot = PlayerInfo {
            name: "Bot".to_string(),
            primary_id: "BOT|1|0".to_string(),
            platform: "BOT".to_string(),
            is_bot: true,
            ..Default::default()
        };
        let unknown = PlayerInfo {
            name: "Unknown".to_string(),
            primary_id: "Unknown|0|0".to_string(),
            platform: "Unknown".to_string(),
            ..Default::default()
        };
        let human = PlayerInfo {
            name: "Player".to_string(),
            primary_id: "Steam|ABC|0".to_string(),
            platform: "Steam".to_string(),
            ..Default::default()
        };

        assert!(player_key(&bot).is_none());
        assert!(player_key(&unknown).is_none());
        assert_eq!(player_key(&human).unwrap().as_str(), "steam:steam|abc|0");
    }

    #[test]
    fn unknown_team_players_are_not_classified_as_opponents() {
        let unknown_player = PlayerInfo {
            team: NO_TEAM,
            ..Default::default()
        };
        let opponent = PlayerInfo {
            team: 1,
            ..Default::default()
        };

        assert_eq!(
            player_role(&unknown_player, 0, SessionMode::Twos),
            "unknown"
        );
        assert_eq!(
            player_role(&opponent, NO_TEAM, SessionMode::Twos),
            "unknown"
        );
        assert_eq!(player_role(&opponent, 0, SessionMode::Twos), "opponent");
    }

    #[test]
    fn duration_millis_i64_saturates_when_duration_exceeds_i64() {
        assert_eq!(duration_millis_i64(Duration::from_millis(123)), 123);
        assert_eq!(
            duration_millis_i64(
                Duration::from_millis(i64::MAX as u64).saturating_add(Duration::from_millis(1))
            ),
            i64::MAX
        );
    }

    #[test]
    fn local_history_player_matches_flag_identity_or_local_name() {
        let identity = crate::state::LocalPlayerIdentity {
            name: "CachedName".to_string(),
            primary_id: "Steam|123|0".to_string(),
            platform: "Steam".to_string(),
        };
        let local_by_flag = PlayerInfo {
            is_local: true,
            ..PlayerInfo::default()
        };
        let local_by_identity = PlayerInfo {
            name: "Renamed".to_string(),
            primary_id: "steam|123|0".to_string(),
            platform: "steam".to_string(),
            ..Default::default()
        };
        let local_by_name = PlayerInfo {
            name: "CurrentName".to_string(),
            primary_id: "Epic|999|0".to_string(),
            platform: "Epic".to_string(),
            ..Default::default()
        };
        let opponent = PlayerInfo {
            name: "Opponent".to_string(),
            primary_id: "Steam|999|0".to_string(),
            platform: "Steam".to_string(),
            ..Default::default()
        };

        assert!(is_local_history_player(&local_by_flag, &identity, ""));
        assert!(is_local_history_player(&local_by_identity, &identity, ""));
        assert!(is_local_history_player(
            &local_by_name,
            &crate::state::LocalPlayerIdentity::default(),
            "currentname"
        ));
        assert!(!is_local_history_player(
            &opponent,
            &identity,
            "CurrentName"
        ));
    }

    #[test]
    fn corrupt_history_database_is_moved_and_recreated() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("history.sqlite3");
        std::fs::write(&db_path, b"not sqlite").unwrap();

        let (_conn, recovery) =
            initialize_database_at_with_recovery(temp.path().to_path_buf()).unwrap();

        let message = recovery.expect("expected recovery message");
        assert!(message.contains("was corrupt"));
        assert!(message.contains(".corrupt-"));
        assert!(db_path.exists());
        assert_eq!(
            std::fs::read_dir(temp.path())
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
                .count(),
            1
        );
    }

    #[test]
    fn non_corrupt_history_open_failure_is_not_moved() {
        let temp = tempfile::tempdir().unwrap();
        let db_path = temp.path().join("history.sqlite3");
        std::fs::create_dir(&db_path).unwrap();

        let error = initialize_database_at_with_recovery(temp.path().to_path_buf()).unwrap_err();

        assert!(!is_corruption_error(&error));
        assert!(db_path.is_dir());
        assert_eq!(
            std::fs::read_dir(temp.path())
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn history_note_persists_by_account_and_clears_with_history() {
        let state = AppState::new();
        let mut session = SessionState::default();
        session.active_match_id = "note-test".into();
        session.local_team = Some(0);
        session.active_mode = SessionMode::Twos;
        session.last_result = MatchResult::Win;
        let mut roster = [
            player("Sam", "Steam|one|0", 0, false),
            player("Sam", "Steam|two|0", 1, false),
        ];
        insert_completed_match(&state, &session, roster.iter()).unwrap();
        let key = "steam:steam|one|0";
        let find = || {
            load_all_player_summaries(&state)
                .unwrap()
                .into_iter()
                .find(|p| p.player_key == key)
                .unwrap()
        };
        let first = find();
        let text = "Good passes!\nDon't forget the kickoff ⚽";
        let save = start_save_note(&state, &first, text.to_owned());
        tokio::time::timeout(Duration::from_secs(5), async {
            while save.get().is_none() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(save.get().unwrap().is_ok());
        assert!(
            load_all_player_summaries(&state)
                .unwrap()
                .iter()
                .any(|p| p.player_key != key && p.note.is_empty())
        );
        assert!(
            load_summaries(&state, &[key.into()]).unwrap()[key]
                .note
                .is_empty()
        );
        state.system.config.store(Arc::new(crate::state::Config {
            history_enabled: true,
            lobby_notes_enabled: true,
            lobby_history_indicators_enabled: false,
            ..Default::default()
        }));
        assert_eq!(
            load_summaries(&state, &[key.into()]).unwrap()[key].note,
            text.replace('\n', " ")
        );
        state.history.conn.lock().unwrap().take();
        roster[0].name = "New name".into();
        session.active_match_id = "note-test-2".into();
        insert_completed_match(&state, &session, roster.iter()).unwrap();
        let renamed = find();
        assert_eq!(renamed.note, text);
        assert_eq!(renamed.name, "New name");
        assert!(matches!(
            save_note(&state, first.history_id, key, "", "stale"),
            Err(HistoryError::StaleNote)
        ));
        save_note(&state, first.history_id, key, text, "updated").unwrap();
        assert_eq!(find().note, "updated");
        save_note(&state, first.history_id, key, "updated", "  ").unwrap();
        assert!(find().note.is_empty());
        assert!(
            load_summaries(&state, &[key.into()]).unwrap()[key]
                .note
                .is_empty()
        );
        save_note(&state, first.history_id, key, "", "another note").unwrap();
        clear_history(&state).unwrap();
        let count: i64 = with_connection(&state, |conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM player_notes", [], |r| r.get(0))?)
        })
        .unwrap();
        assert_eq!(count, 0);
        insert_completed_match(&state, &session, roster.iter()).unwrap();
        assert!(matches!(
            save_note(&state, first.history_id, key, "", "stale"),
            Err(HistoryError::StaleNote)
        ));
        assert!(find().note.is_empty());
    }

    #[test]
    fn inserts_match_and_summarizes_relationships() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.active_match_id = "match-a".to_string();
        session.active_mode = SessionMode::Hoops;
        session.local_team = Some(0);
        session.blue_score = 2;
        session.orange_score = 1;
        session.last_result = MatchResult::Win;
        let players = [
            player("Me", "Steam|me|0", 0, true),
            player("Friend", "Steam|friend|0", 0, false),
            player("Opponent", "Steam|opponent|0", 1, false),
        ];

        assert!(insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap());
        let friend = query_summary(&conn, "steam:steam|friend|0")
            .unwrap()
            .unwrap();
        let opponent = query_summary(&conn, "steam:steam|opponent|0")
            .unwrap()
            .unwrap();

        assert_eq!(friend.games_with, 1);
        assert_eq!(friend.wins_with, 1);
        assert_eq!(opponent.games_against, 1);
        assert_eq!(opponent.wins_against, 1);
        assert!(query_summary(&conn, "steam:steam|me|0").unwrap().is_none());
    }

    #[test]
    fn history_records_final_event_score_instead_of_previous_tie() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.handle_update_state(
            &serde_json::json!({
                "MatchGuid": "overtime-final", "Game": {"bReplay": false,
                    "Teams": [{"TeamNum": 0, "Score": 2}, {"TeamNum": 1, "Score": 2}]}
            }),
            Some(0),
            SessionMode::Twos,
        );
        session.handle_match_ended(
            &serde_json::json!({
                "MatchGuid": "overtime-final", "Game": {
                    "Teams": [{"TeamNum": 0, "Score": 3}, {"TeamNum": 1, "Score": 2}]}
            }),
            Some(0),
        );
        assert!(
            insert_completed_match_on_conn(&mut conn, &session, std::iter::empty(), 1000).unwrap()
        );
        let saved: (String, u32, u32) = conn.query_row(
            "SELECT result, blue_score, orange_score FROM matches WHERE match_guid = 'overtime-final'",
            [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).unwrap();
        assert_eq!(saved, ("win".into(), 3, 2));
    }

    #[test]
    fn totals_count_results_once_per_match() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        assert_eq!(
            load_totals_on_conn(&conn).unwrap(),
            HistoryTotals::default()
        );
        let players = [
            player("Me", "Steam|me|0", 0, true),
            player("Friend", "Steam|friend|0", 0, false),
            player("Opponent", "Steam|opponent|0", 1, false),
        ];
        let mut session = SessionState::default();
        session.local_team = Some(0);
        session.active_mode = SessionMode::Twos;
        for (index, result) in [MatchResult::Win, MatchResult::Loss, MatchResult::Win]
            .into_iter()
            .enumerate()
        {
            session.active_match_id = format!("match-{index}");
            session.last_result = result;
            assert!(
                insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap()
            );
            assert!(
                !insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap()
            );
        }
        // Legacy unknown results count as matches, but never as wins or losses.
        conn.execute("INSERT INTO matches (match_guid, mode, result, blue_score, orange_score, local_team, ended_unix_ms)
                      VALUES ('unknown', 'twos', 'unknown', 0, 0, 0, 1000)", []).unwrap();
        assert_eq!(
            load_totals_on_conn(&conn).unwrap(),
            HistoryTotals {
                matches: 4,
                players: 2,
                wins: 2,
                losses: 1,
            }
        );
    }

    #[test]
    fn all_player_summaries_and_totals_exclude_local_player() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.active_match_id = "match-a".to_string();
        session.active_mode = SessionMode::Twos;
        session.local_team = Some(0);
        session.blue_score = 3;
        session.orange_score = 1;
        session.last_result = MatchResult::Win;
        let players = [
            player("Me", "Steam|me|0", 0, true),
            player("Friend", "Steam|friend|0", 0, false),
            player("Opponent", "Steam|opponent|0", 1, false),
        ];

        assert!(insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap());
        let summaries = load_all_player_summaries_on_conn(&conn).unwrap();
        let totals = load_totals_on_conn(&conn).unwrap();

        assert_eq!(summaries.len(), 2);
        assert!(summaries.iter().all(|summary| summary.name != "Me"));
        assert_eq!(totals.matches, 1);
        assert_eq!(totals.players, 2);
        let friend = summaries
            .iter()
            .find(|summary| summary.name == "Friend")
            .unwrap();
        let opponent = summaries
            .iter()
            .find(|summary| summary.name == "Opponent")
            .unwrap();
        assert_eq!(friend.games_with, 1);
        assert_eq!(friend.wins_with, 1);
        assert_eq!(opponent.games_against, 1);
        assert_eq!(opponent.wins_against, 1);
    }

    #[test]
    fn cleanup_removes_legacy_local_rows_and_preserves_encounters() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.active_match_id = "match-a".to_string();
        session.active_mode = SessionMode::Twos;
        session.local_team = Some(0);
        session.blue_score = 0;
        session.orange_score = 2;
        session.last_result = MatchResult::Loss;
        let players = [
            player("Me", "Steam|me|0", 0, true),
            player("Friend", "Steam|friend|0", 0, false),
            player("Opponent", "Steam|opponent|0", 1, false),
        ];

        insert_legacy_completed_match_with_local_rows(&mut conn, &session, players.iter(), 1000)
            .unwrap();
        cleanup_local_history_rows(&mut conn).unwrap();

        let summaries = load_all_player_summaries_on_conn(&conn).unwrap();
        let totals = load_totals_on_conn(&conn).unwrap();

        assert_eq!(summaries.len(), 2);
        assert!(summaries.iter().all(|summary| summary.name != "Me"));
        assert_eq!(totals.players, 2);
        let friend = query_summary(&conn, "steam:steam|friend|0")
            .unwrap()
            .unwrap();
        let opponent = query_summary(&conn, "steam:steam|opponent|0")
            .unwrap()
            .unwrap();
        assert_eq!(friend.games_with, 1);
        assert_eq!(friend.losses_with, 1);
        assert_eq!(opponent.games_against, 1);
        assert_eq!(opponent.losses_against, 1);
        assert!(query_summary(&conn, "steam:steam|me|0").unwrap().is_none());
    }

    #[test]
    fn duplicate_match_guid_is_ignored() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.active_match_id = "match-a".to_string();
        session.active_mode = SessionMode::Twos;
        session.local_team = Some(0);
        session.blue_score = 1;
        session.orange_score = 0;
        session.last_result = MatchResult::Win;
        let players = [player("Me", "Steam|me|0", 0, true)];

        assert!(insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap());
        assert!(
            !insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1001).unwrap()
        );
        let count = conn
            .query_row("SELECT COUNT(*) FROM matches", [], |row| {
                row.get::<_, u32>(0)
            })
            .unwrap();
        assert_eq!(count, 1);
    }

    fn player(name: &str, primary_id: &str, team: u8, is_local: bool) -> PlayerInfo {
        PlayerInfo {
            name: name.to_string(),
            primary_id: primary_id.to_string(),
            platform: "Steam".to_string(),
            team,
            is_local,
            score: 100,
            ..Default::default()
        }
    }

    fn insert_legacy_completed_match_with_local_rows<'a>(
        conn: &mut Connection,
        session: &SessionState,
        players: impl Iterator<Item = &'a PlayerInfo>,
        ended_unix_ms: i64,
    ) -> Result<bool, HistoryError> {
        let tx = conn.transaction()?;
        let local_team = session.local_team.unwrap_or(NO_TEAM);
        let inserted = tx.execute(
            "INSERT OR IGNORE INTO matches
                 (match_guid, mode, result, blue_score, orange_score, local_team, ended_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.active_match_id,
                mode_key(session.active_mode),
                result_key(session.last_result),
                session.blue_score,
                session.orange_score,
                local_team,
                ended_unix_ms,
            ],
        )?;

        if inserted == 0 {
            return Ok(false);
        }

        let match_id = tx.last_insert_rowid();
        for player in players {
            let Some(key) = player_key(player) else {
                continue;
            };
            tx.execute(
                "INSERT INTO players
                 (player_key, latest_name, platform, primary_id, first_seen_unix_ms, last_seen_unix_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                params![
                    key.as_str(),
                    player.name.trim(),
                    player.platform.trim(),
                    player.primary_id.trim(),
                    ended_unix_ms,
                ],
            )?;
            let player_id = tx.query_row(
                "SELECT id FROM players WHERE player_key = ?1",
                params![key.as_str()],
                |row| row.get::<_, i64>(0),
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO match_players
                 (match_id, player_id, team, role, score, goals, saves, touches, demos)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    match_id,
                    player_id,
                    player.team,
                    player_role(player, local_team, session.active_mode),
                    player.score,
                    player.goals,
                    player.saves,
                    player.touches,
                    player.demos,
                ],
            )?;
        }

        tx.commit()?;
        Ok(true)
    }

    #[test]
    fn test_database_platform_migration_and_merge() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();

        // 1. Insert a player on a legacy platform "PS4"
        conn.execute(
            "INSERT INTO players (player_key, latest_name, platform, primary_id, first_seen_unix_ms, last_seen_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params!["ps4:123", "Bob", "PS4", "123", 1000],
        ).unwrap();
        let bob_ps4_id: i64 = conn
            .query_row(
                "SELECT id FROM players WHERE player_key = 'ps4:123'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        // 2. Insert another player on a newer normalized platform "PlayStation" with same primary ID (collision target)
        conn.execute(
            "INSERT INTO players (player_key, latest_name, platform, primary_id, first_seen_unix_ms, last_seen_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params!["playstation:123", "Bob", "PlayStation", "123", 2000],
        ).unwrap();
        let _bob_playstation_id: i64 = conn
            .query_row(
                "SELECT id FROM players WHERE player_key = 'playstation:123'",
                [],
                |r| r.get(0),
            )
            .unwrap();

        // 3. Insert a third player who does NOT collide (e.g. XboxOne which should become Xbox)
        conn.execute(
            "INSERT INTO players (player_key, latest_name, platform, primary_id, first_seen_unix_ms, last_seen_unix_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params!["xboxone:456", "Alice", "XboxOne", "456", 1500],
        ).unwrap();

        // Let's add matches/match_players for them
        conn.execute(
            "INSERT INTO matches (match_guid, mode, result, blue_score, orange_score, local_team, ended_unix_ms)
             VALUES ('match1', 'ones', 'win', 1, 0, 0, 1000)",
            [],
        ).unwrap();
        conn.execute(
            "INSERT INTO match_players (match_id, player_id, team, role, score, goals, saves, touches, demos)
             VALUES (1, ?1, 1, 'opponent', 100, 0, 0, 0, 0)",
            params![bob_ps4_id],
        ).unwrap();

        // Perform migration
        migrate_database_platforms(&mut conn).unwrap();

        // Assertions:
        // Alice should be updated to "Xbox" and key "xbox:456"
        let alice_platform: String = conn
            .query_row(
                "SELECT platform FROM players WHERE primary_id = '456'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let alice_key: String = conn
            .query_row(
                "SELECT player_key FROM players WHERE primary_id = '456'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(alice_platform, "Xbox");
        assert_eq!(alice_key, "xbox:456");

        // Bob should be merged into a single player row. One of the duplicate player IDs should be deleted.
        // Let's count how many Bobs exist.
        let bob_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM players WHERE primary_id = '123'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bob_count, 1);

        // The remaining Bob should have platform "PSN" and player_key "psn:123"
        let bob_platform: String = conn
            .query_row(
                "SELECT platform FROM players WHERE primary_id = '123'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let bob_key: String = conn
            .query_row(
                "SELECT player_key FROM players WHERE primary_id = '123'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bob_platform, "PSN");
        assert_eq!(bob_key, "psn:123");

        // The match_players references should have been updated to the remaining Bob's ID
        let remaining_bob_id: i64 = conn
            .query_row("SELECT id FROM players WHERE primary_id = '123'", [], |r| {
                r.get(0)
            })
            .unwrap();
        let match_player_pid: i64 = conn
            .query_row(
                "SELECT player_id FROM match_players WHERE match_id = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(match_player_pid, remaining_bob_id);
    }
    #[test]
    fn ffa_shared_team_players_are_opponents_with_unknown_result() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_schema(&conn).unwrap();
        let mut session = SessionState::default();
        session.active_match_id = "ffa".into();
        session.active_mode = SessionMode::BulletBall;
        session.local_team = Some(0);
        session.last_result = MatchResult::Unknown;
        let players = [
            player("Me", "Steam|me|0", 0, true),
            player("Other", "Steam|other|0", 0, false),
        ];
        assert!(insert_completed_match_on_conn(&mut conn, &session, players.iter(), 1000).unwrap());
        let other = query_summary(&conn, "steam:steam|other|0")
            .unwrap()
            .unwrap();
        assert_eq!((other.games_with, other.games_against), (0, 1));
        assert_eq!((other.wins_against, other.losses_against), (0, 0));
        let totals = load_totals_on_conn(&conn).unwrap();
        assert_eq!((totals.matches, totals.wins, totals.losses), (1, 0, 0));
    }
}
