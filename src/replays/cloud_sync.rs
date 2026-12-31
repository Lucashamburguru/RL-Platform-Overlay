use super::{mark_replays_uploaded_if, set_status, usize_to_u32_saturating};
use crate::json_utils::number_field_i32;
use crate::state::AppState;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use url::Url;

const BALLCHASING_API_BASE: &str = "https://ballchasing.com/api/";

pub fn maybe_start_initial_replay_cache_sync(state: &Arc<AppState>) -> bool {
    start_sync(state.clone(), true)
}

pub fn start_sync_replays_task(state: Arc<AppState>) -> bool {
    start_sync(state, false)
}

fn start_sync(state: Arc<AppState>, initial: bool) -> bool {
    let Ok(operation_guard) = state.replays.maintenance_gate.clone().try_read_owned() else {
        return false;
    };
    let (generation, config) = {
        let mut publication = state
            .replays
            .publication
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let config = state.system.config.load_full();
        if (initial && publication.initial_sync_started)
            || config.ballchasing_api_key.trim().is_empty()
            || state.replays.sync_running.swap(true, Ordering::SeqCst)
        {
            return false;
        }
        publication.initial_sync_started = true;
        let message = "Syncing from ballchasing.com...";
        set_status(&state, message);
        publication.last_sync_status = Some(message.into());
        (publication.account_generation, config)
    };

    tokio::spawn(async move {
        let _operation_guard = operation_guard;
        let result =
            run_sync_replays(state.clone(), generation, config.ballchasing_api_key.trim()).await;
        let mut publication = state
            .replays
            .publication
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if publication.account_generation == generation {
            let message = result.unwrap_or_else(|error| format!("Error: Sync failed ({error})"));
            set_status(&state, &message);
            publication.last_sync_status = Some(message);
        }
        state.replays.sync_running.store(false, Ordering::SeqCst);
        drop(publication);
        state.request_ui_repaint();
    });
    true
}

fn current_account(state: &AppState, generation: u64) -> bool {
    state
        .replays
        .publication
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .account_generation
        == generation
}

fn parse_cloud_metadata(
    item: &serde_json::Value,
) -> Option<crate::replay_metadata::ReplayMetadataEntry> {
    let id = item["id"].as_str()?;
    let filename = format!("{}.replay", id.to_lowercase());

    let display_name = item["replay_title"]
        .as_str()
        .or_else(|| item["title"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| id.to_string());

    let date = item["date"]
        .as_str()
        .or_else(|| item["match_date"].as_str())
        .or_else(|| item["created"].as_str())
        .unwrap_or("")
        .to_string();

    let map_name = item["map_name"]
        .as_str()
        .or_else(|| item["map_code"].as_str())
        .unwrap_or("")
        .to_string();

    let goals = |team: &serde_json::Value| {
        number_field_i32(team, &["goals", "score"])
            .or_else(|| number_field_i32(&team["stats"]["core"], &["goals"]))
    };
    let team0_score = goals(&item["blue"]);
    let team1_score = goals(&item["orange"]);

    let mut player_names = Vec::new();
    let mut players = Vec::new();
    for (team, side) in [(0, "blue"), (1, "orange")] {
        for player in item[side]["players"].as_array().into_iter().flatten() {
            let Some(name) = player["name"].as_str() else {
                continue;
            };
            player_names.push(name.to_owned());
            let core = &player["stats"]["core"];
            players.push(crate::replay_metadata::ReplayPlayerMetadata {
                name: name.to_owned(),
                team: Some(team),
                score: number_field_i32(core, &["score"]),
                goals: number_field_i32(core, &["goals"]),
                assists: number_field_i32(core, &["assists"]),
                saves: number_field_i32(core, &["saves"]),
                shots: number_field_i32(core, &["shots"]),
                is_bot: player["bot"].as_bool(),
            });
        }
    }

    let match_type = item["playlist_name"]
        .as_str()
        .or_else(|| item["playlist_id"].as_str())
        .unwrap_or("")
        .to_string();

    let player_name = item["uploader"]["name"].as_str().unwrap_or("").to_string();

    Some(crate::replay_metadata::ReplayMetadataEntry {
        filename,
        display_name,
        date,
        map_name,
        team0_score,
        team1_score,
        player_names,
        players,
        overtime: item["overtime"]
            .as_bool()
            .or_else(|| item["overtime_seconds"].as_u64().map(|s| s > 0)),
        goals: Vec::new(),
        replay_id: id.to_string(),
        cloud_replay_id: id.to_string(),
        game_replay_id: item["rocket_league_id"].as_str().unwrap_or("").to_string(),
        duration_seconds: item["duration"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok()),
        frame_count: None,
        file_size: 0, // Mark as cloud entry
        modified_unix_secs: None,
        error: String::new(),
        player_name,
        match_type,
    })
}

fn validated_ballchasing_api_url(raw: &str) -> Result<Url, String> {
    let base = Url::parse(BALLCHASING_API_BASE)
        .map_err(|error| format!("Ballchasing API base URL is invalid: {error}"))?;
    let url = base
        .join(raw)
        .map_err(|error| format!("Invalid Ballchasing pagination URL: {error}"))?;
    let valid_path = url.path() == "/api" || url.path().starts_with("/api/");
    if url.scheme() != "https"
        || url.host_str() != Some("ballchasing.com")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !valid_path
    {
        return Err(format!(
            "Rejected untrusted Ballchasing pagination URL: {url}"
        ));
    }
    Ok(url)
}

async fn run_sync_replays(
    state: Arc<AppState>,
    generation: u64,
    api_key: &str,
) -> Result<String, String> {
    let client = &state.system.ballchasing_client;

    let mut next_url = Some(validated_ballchasing_api_url(
        "replays?uploader=me&count=200",
    )?);
    let mut fetched_ids = Vec::new();
    let mut cloud_entries = Vec::new();
    let mut pages_fetched = 0;

    // Bound pagination even if the service repeats a page.
    while let Some(url) = next_url.take() {
        if pages_fetched >= 3 {
            break;
        }

        if !current_account(&state, generation) {
            return Err("Account changed".into());
        }
        let response = client
            .get(url.as_str())
            .header("Authorization", api_key)
            .send()
            .await
            .map_err(|e| format!("Network request failed: {e}"))?;

        let status = response.status();
        if !status.is_success() {
            return Err(format!("HTTP {status}"));
        }

        let body = response
            .text()
            .await
            .map_err(|e| format!("Failed to read body: {e}"))?;
        let json: serde_json::Value = serde_json::from_str(&body)
            .map_err(|e| format!("Failed to parse response JSON: {e}"))?;

        if let Some(list) = json["list"].as_array() {
            for item in list {
                if let Some(id) = item["id"].as_str() {
                    fetched_ids.push(id.to_string());
                }
                if let Some(entry) = parse_cloud_metadata(item) {
                    cloud_entries.push(entry);
                }
            }
        }

        next_url = json["next"]
            .as_str()
            .map(validated_ballchasing_api_url)
            .transpose()?;
        pages_fetched += 1;

        if next_url.is_some() && pages_fetched < 3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    let count = fetched_ids.len();
    tokio::task::spawn_blocking(move || {
        let entries = cloud_entries
            .into_iter()
            .map(|entry| (entry.filename.clone(), entry))
            .collect();
        {
            let publication = state
                .replays
                .publication
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if publication.account_generation != generation {
                return Err("Account changed".into());
            }
            state
                .replays
                .ballchasing_cloud_count
                .store(usize_to_u32_saturating(count), Ordering::SeqCst);
            state.replays.cloud_metadata_cache.store(Arc::new(entries));
        }
        crate::replay_metadata::refresh_merged_metadata_cache(&state);
        let filenames: Vec<_> = fetched_ids
            .into_iter()
            .map(|id| format!("{}.replay", id.to_lowercase()))
            .collect();
        if !current_account(&state, generation) {
            return Err("Account changed".into());
        }
        let added = mark_replays_uploaded_if(&state, &filenames, || {
            current_account(&state, generation)
        })
        .map_err(|error| {
            format!("Fetched {count} remote replays, but could not save upload membership: {error}")
        })?;
        Ok(format!(
            "Success: Synced {count} replays (added {added} new to local cache)"
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_gate_does_not_consume_initial_sync_and_key_reuse_invalidates_old_work() {
        let state = AppState::new();
        state.update_config(|c| c.ballchasing_api_key = "a".into());
        let _busy = state.replays.maintenance_gate.try_write().unwrap();
        assert!(!maybe_start_initial_replay_cache_sync(&state));
        let generation = {
            let mut publication = state.replays.publication.lock().unwrap();
            assert!(!publication.initial_sync_started);
            publication.initial_sync_started = true;
            publication.last_sync_status = Some("old sync".into());
            set_status(&state, "old sync");
            publication.account_generation
        };
        state.update_config(|c| c.ballchasing_api_key = "b".into());
        assert!(state.replays.ballchasing_status.lock().unwrap().is_empty());
        set_status(&state, "Uploading");
        state.update_config(|c| c.ballchasing_api_key = "a".into());
        assert!(!current_account(&state, generation));
        assert_eq!(
            *state.replays.ballchasing_status.lock().unwrap(),
            "Uploading"
        );
        assert!(
            !state
                .replays
                .publication
                .lock()
                .unwrap()
                .initial_sync_started
        );
    }

    #[test]
    fn cloud_metadata_keeps_game_identity_separate_from_download_identity() {
        let entry=parse_cloud_metadata(&serde_json::json!({"id":"969c37e6-f5c7-41bf-a0c0-21922df74469","rocket_league_id":"ECAF212F4E9154C5F5C2F681C5D891EE","duration":394})).unwrap();
        assert_eq!(
            entry.cloud_replay_id,
            "969c37e6-f5c7-41bf-a0c0-21922df74469"
        );
        assert_eq!(entry.game_replay_id, "ECAF212F4E9154C5F5C2F681C5D891EE");
        assert_eq!(entry.duration_seconds, Some(394));
    }

    #[test]
    fn cloud_scores_use_goals_including_zero() {
        let entry=parse_cloud_metadata(&serde_json::json!({"id":"match","blue":{"goals":4},"orange":{"stats":{"core":{"goals":0,"score":289}}}})).unwrap();
        assert_eq!((entry.team0_score, entry.team1_score), (Some(4), Some(0)));
    }

    #[test]
    fn parse_cloud_metadata_ignores_scores_that_do_not_fit_i32() {
        let normal = parse_cloud_metadata(&serde_json::json!({
            "id": "ABC123",
            "blue": {
                "score": 3,
                "players": [{"name": "Blue","stats":{"core":{"goals":2}}}]
            },
            "orange": {
                "score": 2,
                "players": [{"name": "Orange"}]
            }
        }))
        .expect("cloud metadata should parse");

        assert_eq!(normal.players[0].goals, Some(2));
        assert_eq!(normal.players[1].team, Some(1));
        assert_eq!(normal.players[1].goals, None);
        assert_eq!(normal.overtime, None);
        assert_eq!(normal.team0_score, Some(3));
        assert_eq!(normal.team1_score, Some(2));
        assert_eq!(normal.player_names, vec!["Blue", "Orange"]);

        let oversized = parse_cloud_metadata(&serde_json::json!({
            "id": "DEF456",
            "blue": {
                "score": i32::MAX as i64 + 1
            },
            "orange": {
                "score": i32::MIN as i64 - 1
            }
        }))
        .expect("cloud metadata should parse without score fields");

        assert_eq!(oversized.team0_score, None);
        assert_eq!(oversized.team1_score, None);
    }

    #[test]
    fn pagination_url_validation_stays_on_ballchasing_api() {
        assert_eq!(
            validated_ballchasing_api_url("replays?after=cursor")
                .unwrap()
                .as_str(),
            "https://ballchasing.com/api/replays?after=cursor"
        );
        assert!(
            validated_ballchasing_api_url("https://ballchasing.com/api/replays?after=cursor")
                .is_ok()
        );

        for untrusted in [
            "http://ballchasing.com/api/replays",
            "https://evil.example/api/replays",
            "https://api.ballchasing.com/api/replays",
            "https://user:password@ballchasing.com/api/replays",
            "https://ballchasing.com:444/api/replays",
            "//evil.example/api/replays",
            "https://ballchasing.com/upload",
            "https://ballchasing.com/api/replays#fragment",
        ] {
            assert!(
                validated_ballchasing_api_url(untrusted).is_err(),
                "accepted {untrusted}"
            );
        }
    }
}
