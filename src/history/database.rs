use super::*;
pub fn initialize_database() -> Result<Connection, HistoryError> {
    let config_dir = config_dir().ok_or_else(|| {
        HistoryError::ConfigDir("Could not resolve config directory.".to_string())
    })?;
    initialize_database_at(config_dir)
}

pub fn initialize_database_at(config_dir: PathBuf) -> Result<Connection, HistoryError> {
    initialize_database_at_with_recovery(config_dir).map(|(conn, _)| conn)
}

pub fn initialize_database_at_with_recovery(
    config_dir: PathBuf,
) -> Result<(Connection, Option<String>), HistoryError> {
    let path = config_dir.join("history.sqlite3");
    match initialize_database_path(&path) {
        Ok(conn) => Ok((conn, None)),
        Err(error) if is_corruption_error(&error) && path.exists() => {
            let corrupt_path = move_corrupt_database(&path)?;
            let conn = initialize_database_path(&path)?;
            Ok((
                conn,
                Some(format!(
                    "History database was corrupt and was moved to {}. A fresh database was created.",
                    corrupt_path.display()
                )),
            ))
        }
        Err(error) => Err(error),
    }
}

fn initialize_database_path(path: &std::path::Path) -> Result<Connection, HistoryError> {
    let mut conn = open_connection_path(path.to_path_buf())?;
    init_schema(&conn)?;
    run_versioned_migrations(&mut conn)?;
    Ok(conn)
}

fn open_connection_path(path: PathBuf) -> Result<Connection, HistoryError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(path)?;
    Ok(conn)
}

pub(super) fn is_corruption_error(error: &HistoryError) -> bool {
    match error {
        HistoryError::Database(rusqlite::Error::SqliteFailure(sqlite_error, message)) => {
            matches!(
                sqlite_error.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            ) || message
                .as_deref()
                .is_some_and(|message| message.to_ascii_lowercase().contains("not a database"))
        }
        _ => false,
    }
}

fn move_corrupt_database(path: &std::path::Path) -> Result<PathBuf, HistoryError> {
    let parent = path
        .parent()
        .ok_or_else(|| HistoryError::ConfigDir("History database path is invalid.".to_string()))?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    let corrupt_path = parent.join(format!("history.corrupt-{timestamp}.sqlite3"));
    std::fs::rename(path, &corrupt_path)?;
    Ok(corrupt_path)
}

pub(super) fn init_schema(conn: &Connection) -> Result<(), HistoryError> {
    conn.execute_batch(
        "
        PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS players (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            player_key TEXT NOT NULL UNIQUE,
            latest_name TEXT NOT NULL,
            platform TEXT NOT NULL,
            primary_id TEXT NOT NULL,
            first_seen_unix_ms INTEGER NOT NULL,
            last_seen_unix_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS player_notes (
            player_id INTEGER PRIMARY KEY REFERENCES players(id) ON DELETE CASCADE,
            note TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS matches (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            match_guid TEXT NOT NULL UNIQUE,
            mode TEXT NOT NULL,
            result TEXT NOT NULL,
            blue_score INTEGER NOT NULL,
            orange_score INTEGER NOT NULL,
            local_team INTEGER NOT NULL,
            ended_unix_ms INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS match_players (
            match_id INTEGER NOT NULL,
            player_id INTEGER NOT NULL,
            team INTEGER NOT NULL,
            role TEXT NOT NULL,
            score INTEGER NOT NULL,
            goals INTEGER NOT NULL,
            saves INTEGER NOT NULL,
            touches INTEGER NOT NULL,
            demos INTEGER NOT NULL,
            PRIMARY KEY (match_id, player_id),
            FOREIGN KEY(match_id) REFERENCES matches(id) ON DELETE CASCADE,
            FOREIGN KEY(player_id) REFERENCES players(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_match_players_player_id ON match_players(player_id);
        CREATE INDEX IF NOT EXISTS idx_players_last_seen ON players(last_seen_unix_ms);
        ",
    )?;
    Ok(())
}

fn run_versioned_migrations(conn: &mut Connection) -> Result<(), HistoryError> {
    let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 1 {
        migrate_database_platforms(conn)?;
        cleanup_local_history_rows(conn)?;
        conn.pragma_update(None, "user_version", 1_u32)?;
    }
    Ok(())
}

pub(super) fn migrate_database_platforms(conn: &mut Connection) -> Result<(), HistoryError> {
    let mut stmt = conn.prepare("SELECT id, player_key, platform, primary_id FROM players")?;
    let mut rows = stmt.query([])?;
    let mut updates = Vec::new();
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let key: String = row.get(1)?;
        let platform: String = row.get(2)?;
        let primary_id: String = row.get(3)?;

        let norm_platform = crate::stats_api_parser::format_platform(&platform);
        let norm_key = format!(
            "{}:{}",
            norm_platform.to_lowercase(),
            primary_id.to_lowercase()
        );

        if norm_platform != platform || norm_key != key {
            updates.push((id, norm_key, norm_platform.to_string()));
        }
    }
    drop(rows);
    drop(stmt);

    if updates.is_empty() {
        return Ok(());
    }

    log::info!(
        "Migrating {} history database players to normalized platforms...",
        updates.len()
    );

    let tx = conn.transaction()?;
    for (id, new_key, norm_platform) in updates {
        let existing_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM players WHERE player_key = ?1 AND id != ?2",
                params![&new_key, id],
                |r| r.get(0),
            )
            .optional()?;

        if let Some(target_id) = existing_id {
            // Collision! Merge 'id' into 'target_id'.
            tx.execute(
                "DELETE FROM match_players
                 WHERE player_id = ?1
                   AND match_id IN (SELECT match_id FROM match_players WHERE player_id = ?2)",
                params![id, target_id],
            )?;

            tx.execute(
                "UPDATE match_players SET player_id = ?1 WHERE player_id = ?2",
                params![target_id, id],
            )?;

            tx.execute("DELETE FROM players WHERE id = ?1", params![id])?;
        } else {
            tx.execute(
                "UPDATE players SET player_key = ?1, platform = ?2 WHERE id = ?3",
                params![&new_key, &norm_platform, id],
            )?;
        }
    }
    tx.commit()?;

    Ok(())
}

pub(super) fn cleanup_local_history_rows(conn: &mut Connection) -> Result<(), HistoryError> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM match_players WHERE role = 'local'", [])?;
    tx.execute(
        "DELETE FROM players
         WHERE NOT EXISTS (
            SELECT 1 FROM match_players mp WHERE mp.player_id = players.id
         )",
        [],
    )?;
    tx.commit()?;
    Ok(())
}
