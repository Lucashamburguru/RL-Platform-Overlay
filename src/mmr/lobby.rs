use super::*;
use crate::state::{PlayerKey, PlayerMap};

const MMR_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
struct MmrCacheEntry {
    snapshot: MmrSnapshot,
    fetched_at: Instant,
}

type LobbyTarget = (PlayerKey, String, MmrPlayer);

#[derive(Default)]
struct LobbyLookups {
    cached: Vec<(PlayerKey, MmrSnapshot)>,
    pending: Vec<LobbyTarget>,
}

fn lobby_lookups(
    players: &PlayerMap,
    cache: &HashMap<String, MmrCacheEntry>,
    failed: &HashMap<String, Instant>,
) -> LobbyLookups {
    let mut lookups = LobbyLookups::default();
    if players.len() <= 1 {
        return lookups;
    }
    // The single worker expires cache and cooldown entries before selection.
    for (key, info) in players.iter() {
        let Some((id, player)) = tracker_player_from_info(info) else {
            continue;
        };
        if let Some(entry) = cache.get(&id) {
            if info.mmr.is_none() {
                lookups.cached.push((key.clone(), entry.snapshot.clone()));
            }
        } else if lookups.pending.len() < 8
            && !failed.contains_key(&id)
            && !lookups
                .pending
                .iter()
                .any(|(_, existing, _)| existing == &id)
        {
            lookups.pending.push((key.clone(), id, player));
        }
    }
    lookups
}

fn parse_batch(body: &str, ids: &[String]) -> Result<HashMap<String, MmrSnapshot>, MmrError> {
    let payload: Value = serde_json::from_str(body)?;
    let mut snapshots = HashMap::new();
    for id in ids {
        if let Some(row) = payload["players"].get(id)
            && let Ok(response) = serde_json::from_value(row.clone())
            && let Ok(snapshot) = mmr_api_v2_snapshot(response)
        {
            snapshots.insert(id.clone(), snapshot);
        }
    }
    Ok(snapshots)
}

fn apply_player_mmr(
    state: &AppState,
    player_key: &PlayerKey,
    snapshot: MmrSnapshot,
    only_if_missing: bool,
) {
    state.game.players.rcu(|players| {
        let mut players_map = (**players).clone();
        if let Some(player_info) = players_map
            .get_mut(player_key)
            .filter(|p| !p.is_local && (!only_if_missing || p.mmr.is_none()))
        {
            player_info.mmr = Some(snapshot.clone());
        }
        Arc::new(players_map)
    });
    state.request_ui_repaint();
}

#[derive(Default)]
struct Scheduler {
    cache: HashMap<String, MmrCacheEntry>,
    failed: Arc<HashMap<String, Instant>>,
    cooldown: Option<Instant>,
    retry_batch: Option<Instant>,
}

// An unavailable batch endpoint can fall back to singles. An access or rate
// limit applies across both routes, regardless of which one encountered it.
fn provider_cooldown(error: &MmrError) -> Option<Duration> {
    match error {
        MmrError::HttpStatus(401 | 403 | 429) => Some(Duration::from_secs(60)),
        MmrError::ProviderResponse(message) if provider_access_denied(message) => {
            Some(Duration::from_secs(300))
        }
        _ => None,
    }
}

impl Scheduler {
    fn expire(&mut self, state: &AppState, now: Instant) {
        if self.failed.values().any(|deadline| *deadline <= now) {
            Arc::make_mut(&mut self.failed).retain(|_, deadline| *deadline > now);
            self.publish_failures(state);
        }
        self.cache
            .retain(|_, entry| now.duration_since(entry.fetched_at) < MMR_CACHE_TTL);
        if self.cache.len() > 2000 {
            let mut oldest: Vec<_> = self
                .cache
                .iter()
                .map(|(key, entry)| (entry.fetched_at, key.clone()))
                .collect();
            oldest.sort_unstable();
            for (_, key) in oldest.into_iter().take(500) {
                self.cache.remove(&key);
            }
        }
    }

    fn publish_failures(&self, state: &AppState) {
        state.mmr.failed_lobby_lookups.store(self.failed.clone());
        state.request_ui_repaint();
    }

    fn remember(&mut self, state: &AppState, key: &PlayerKey, id: String, snapshot: MmrSnapshot) {
        apply_player_mmr(state, key, snapshot.clone(), false);
        self.cache.insert(
            id,
            MmrCacheEntry {
                snapshot,
                fetched_at: Instant::now(),
            },
        );
    }

    async fn tick(&mut self, state: &AppState) {
        let now = Instant::now();
        self.expire(state, now);
        if !state.system.config.load().show_lobby_ranks {
            return;
        }
        let LobbyLookups {
            cached,
            mut pending,
        } = lobby_lookups(&state.game.players.load(), &self.cache, &self.failed);
        for (key, snapshot) in cached {
            apply_player_mmr(state, &key, snapshot, true);
        }
        if self.cooldown.is_some_and(|deadline| now < deadline) {
            return;
        }
        if pending.len() > 1
            && selected_provider() == MmrProviderId::Hosted
            && self.retry_batch.is_none_or(|deadline| now >= deadline)
        {
            self.fetch_batch(state, &mut pending).await;
            if self
                .cooldown
                .is_some_and(|deadline| Instant::now() < deadline)
            {
                return;
            }
        }
        if let Some(target) = pending.into_iter().next() {
            self.fetch_one(state, target).await;
        }
    }

    async fn fetch_batch(&mut self, state: &AppState, pending: &mut Vec<LobbyTarget>) {
        let ids: Vec<_> = pending
            .iter()
            .map(|(_, _, player)| rocket_league_player_id(player))
            .collect();
        match crate::mmr_service::fetch_batch(&ids)
            .await
            .and_then(|body| parse_batch(&body, &ids))
        {
            Ok(mut snapshots) => {
                append_tracker_log(
                    state,
                    format!(
                        "Lobby batch returned {} of {} ranks",
                        snapshots.len(),
                        ids.len()
                    ),
                );
                pending.retain(|(key, id, player)| {
                    let Some(snapshot) = snapshots.remove(&rocket_league_player_id(player)) else {
                        return true;
                    };
                    self.remember(state, key, id.clone(), snapshot);
                    false
                });
                if pending.is_empty() {
                    return;
                }
            }
            Err(error) => {
                if let Some(delay) = provider_cooldown(&error) {
                    self.cooldown = Some(Instant::now() + delay);
                    append_tracker_log(
                        state,
                        format!("Batch paused for {} seconds: {error}", delay.as_secs()),
                    );
                    return;
                }
                append_tracker_log(state, "Batch unavailable, using individual lookups".into());
            }
        }
        self.retry_batch = Some(Instant::now() + Duration::from_secs(30));
    }

    async fn fetch_one(&mut self, state: &AppState, (key, id, player): LobbyTarget) {
        let provider = default_mmr_provider();
        append_tracker_log(state, format!("Fetching MMR via {}", provider.name()));
        match provider
            .fetch(
                &state.system.http_client,
                Some(&state.mmr.xuid_gamertag_cache),
                &player,
            )
            .await
        {
            Ok(snapshot) => {
                append_tracker_log(
                    state,
                    format!("Fetched {} playlists", snapshot.playlists.len()),
                );
                self.remember(state, &key, id, snapshot);
            }
            Err(MmrError::HttpStatus(404)) => {
                append_tracker_log(state, "Cached missing profile (404)".into());
                self.remember(state, &key, id, MmrSnapshot::default());
            }
            Err(error) => {
                let now = Instant::now();
                let delay = provider_cooldown(&error);
                self.cooldown = Some(now + delay.unwrap_or(Duration::from_secs(5)));
                let player_delay = Duration::from_secs(if delay.is_some() { 300 } else { 120 });
                Arc::make_mut(&mut self.failed).insert(id, now + player_delay);
                self.publish_failures(state);
                append_tracker_log(state, format!("Error fetching MMR: {error}"));
            }
        }
    }
}

pub fn start_mmr_fetch_task(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut scheduler = Scheduler::default();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            scheduler.tick(&state).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_limits_apply_to_both_routes() {
        for code in [401, 403, 429] {
            assert_eq!(
                provider_cooldown(&MmrError::HttpStatus(code)),
                Some(Duration::from_secs(60))
            );
        }
        assert_eq!(
            provider_cooldown(&MmrError::ProviderResponse(
                "psynet error AccessDenied".into()
            )),
            Some(Duration::from_secs(300))
        );
        assert_eq!(provider_cooldown(&MmrError::HttpStatus(404)), None);
    }

    fn insert_player(players: &mut PlayerMap, player: PlayerInfo) -> PlayerKey {
        let key = PlayerKey::from_account(&player).expect("test player needs account identity");
        players.insert(key.clone(), player);
        key
    }

    #[test]
    fn expired_published_mmr_is_selected_after_cache_cleanup() {
        let mut players = PlayerMap::new();
        insert_player(
            &mut players,
            PlayerInfo {
                name: "Local".into(),
                primary_id: "Epic|local|0".into(),
                platform: "Epic".into(),
                is_local: true,
                ..Default::default()
            },
        );
        let opponent = PlayerInfo {
            name: "Opponent".into(),
            primary_id: "Epic|opponent|0".into(),
            platform: "Epic".into(),
            mmr: Some(MmrSnapshot::default()),
            ..Default::default()
        };
        let (cache_key, _) = tracker_player_from_info(&opponent).unwrap();
        insert_player(&mut players, opponent);
        let mut scheduler = Scheduler::default();
        scheduler.cache.insert(
            cache_key.clone(),
            MmrCacheEntry {
                snapshot: MmrSnapshot::default(),
                fetched_at: Instant::now() - MMR_CACHE_TTL - Duration::from_secs(1),
            },
        );
        scheduler.expire(&AppState::new(), Instant::now());
        let cache = &mut scheduler.cache;
        let failures = HashMap::new();
        let next = lobby_lookups(&players, cache, &failures).pending.pop();
        assert_eq!(next.unwrap().1, cache_key);
        cache.insert(
            cache_key,
            MmrCacheEntry {
                snapshot: MmrSnapshot::default(),
                fetched_at: Instant::now(),
            },
        );
        let next = lobby_lookups(&players, cache, &failures).pending.pop();
        assert!(next.is_none());
    }

    #[test]
    fn batch_keeps_only_valid_requested_rows() {
        let row = serde_json::json!({"playlists":[{"id":11,"mmr":1200,"tier":16,"division":3}]});
        let data = serde_json::json!({"players":{"extra":row,"bad":{},"good":row}});
        let rows = parse_batch(
            &data.to_string(),
            &["bad".into(), "good".into(), "absent".into()],
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows["good"].playlists[&11].tier_name, "Champion I Div IV");
        assert_eq!(rank_label(22, Some(0)), "Supersonic Legend");
        assert_eq!(rank_label(0, Some(2)), "Unranked");
        assert_eq!(rank_label(16, Some(4)), "Champion I");
        assert_eq!(rank_label(16, None), "Champion I");
    }

    #[test]
    fn test_select_next_player_cooldown() {
        let mut players = PlayerMap::new();
        insert_player(
            &mut players,
            PlayerInfo {
                name: "Player1".to_string(),
                primary_id: "Epic|player1|0".to_string(),
                platform: "Epic".to_string(),
                ..Default::default()
            },
        );
        insert_player(
            &mut players,
            PlayerInfo {
                name: "Player2".to_string(),
                primary_id: "Epic|player2|0".to_string(),
                platform: "Epic".to_string(),
                ..Default::default()
            },
        );

        let mmr_cache = HashMap::new();
        let mut failed_fetches = HashMap::new();
        let mut targets = lobby_lookups(&players, &mmr_cache, &failed_fetches).pending;
        assert_eq!(targets.len(), 2);
        let (selected_key, selected_cache_key, _) = targets.pop().unwrap();
        failed_fetches.insert(selected_cache_key, Instant::now() + Duration::from_secs(60));
        let mut targets = lobby_lookups(&players, &mmr_cache, &failed_fetches).pending;
        assert_eq!(targets.len(), 1);
        let (second_key, _, second_player) = targets.pop().unwrap();
        assert_ne!(selected_key, second_key);
        assert!(second_player.player_name == "Player1" || second_player.player_name == "Player2");
    }

    #[test]
    fn player_mmr_result_is_discarded_after_same_name_identity_changes() {
        let state = AppState::new();
        let mut initial = PlayerMap::new();
        let old_key = insert_player(
            &mut initial,
            PlayerInfo {
                name: "SameName".to_string(),
                primary_id: "Epic|old-account|0".to_string(),
                platform: "Epic".to_string(),
                ..Default::default()
            },
        );
        state.game.players.store(Arc::new(initial));

        let mut replacement = PlayerMap::new();
        let replacement_key = insert_player(
            &mut replacement,
            PlayerInfo {
                name: "SameName".to_string(),
                primary_id: "Epic|new-account|0".to_string(),
                platform: "Epic".to_string(),
                ..Default::default()
            },
        );
        state.game.players.store(Arc::new(replacement));

        apply_player_mmr(&state, &old_key, MmrSnapshot::default(), false);

        let players = state.game.players.load();
        assert!(players[&replacement_key].mmr.is_none());
    }
}
