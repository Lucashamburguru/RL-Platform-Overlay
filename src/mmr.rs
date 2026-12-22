use crate::state::{AppState, LocalPlayerIdentity, PlayerInfo, PlayerKey, PlayerMap};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::time::sleep;

const MMR_TRACKER_API_HOST: &str = "https://api.tracker.gg";
const MMR_API_V2_HOST: &str = "https://mmr.kmdw.dev";
const MMR_TRACKED_PLAYLIST_IDS: [i32; 12] = [0, 10, 11, 12, 13, 27, 28, 29, 30, 34, 61, 63];
const MMR_CACHE_TTL: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
struct MmrCacheEntry {
    snapshot: MmrSnapshot,
    fetched_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmrPlayer {
    pub platform: String,
    pub player_name: String,
    pub player_id: String,
    pub primary_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MmrPlaylistSnapshot {
    pub name: String,
    pub rating: i32,
    #[serde(default)]
    pub matches: Option<i32>,
    pub tier_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MmrPeakRating {
    pub playlist_name: String,
    pub rating: i32,
    pub tier_name: String,
    pub season: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeasonRewards {
    pub level: u8,
    pub wins: u8,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MmrSnapshot {
    #[serde(default)]
    pub rewards: Option<SeasonRewards>,
    #[serde(default)]
    pub sigma_milli: HashMap<i32, u32>,
    pub playlists: HashMap<i32, MmrPlaylistSnapshot>,
    #[serde(default)]
    pub peak_rating: Option<MmrPeakRating>,
    pub last_updated: Option<String>,
    pub current_season: Option<i32>,
}

// Compatibility aliases keep the existing rendering modules source-compatible while the
// provider boundary uses provider-neutral names.
pub type TrackerPlayer = MmrPlayer;
pub type TrackerPlaylistSnapshot = MmrPlaylistSnapshot;
pub type TrackerSnapshot = MmrSnapshot;

type MmrProviderFuture<'a> =
    Pin<Box<dyn Future<Output = Result<MmrSnapshot, MmrError>> + Send + 'a>>;

pub(crate) trait MmrProvider: Send + Sync {
    fn name(&self) -> &'static str;

    fn fetch<'a>(
        &'a self,
        client: &'a wreq::Client,
        xuid_cache: Option<&'a std::sync::Mutex<HashMap<String, String>>>,
        player: &'a MmrPlayer,
    ) -> MmrProviderFuture<'a>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MmrProviderId {
    Hosted,
    MmrApiV2,
    Tracker,
}

const DEFAULT_MMR_PROVIDER: MmrProviderId = MmrProviderId::Hosted;
// Disabled while the fallback provider restricts automated traffic.
const MMR_FALLBACK_ENABLED: bool = false;

struct MmrApiV2Provider;
struct TrackerProvider;
struct HostedProvider;

static MMR_API_V2_PROVIDER: MmrApiV2Provider = MmrApiV2Provider;
static TRACKER_PROVIDER: TrackerProvider = TrackerProvider;
static HOSTED_PROVIDER: HostedProvider = HostedProvider;
static PRIMARY_RETRY_AFTER: Mutex<Option<Instant>> = Mutex::new(None);
static TRACKER_CLIENT: LazyLock<Result<wreq::Client, String>> =
    LazyLock::new(|| build_tracker_client().map_err(|error| error.to_string()));

fn build_tracker_client() -> Result<wreq::Client, wreq::Error> {
    let mut emulation = wreq::IntoEmulation::into_emulation(
        wreq_util::Emulation::builder()
            .profile(wreq_util::Profile::Chrome137)
            .platform(wreq_util::Platform::Windows)
            .build(),
    );
    // Tracker requests are cross-site JSON fetches, not top-level navigation.
    // wreq-util 0.2 adds these navigation-only defaults; retaining them with
    // Sec-Fetch-Mode: cors caused Tracker to reject the request with HTTP 403.
    emulation.headers.remove("upgrade-insecure-requests");
    emulation.headers.remove("sec-fetch-user");

    wreq::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(wreq::redirect::Policy::none())
        .emulation(emulation)
        .build()
}

fn mmr_provider(id: MmrProviderId) -> &'static dyn MmrProvider {
    match id {
        MmrProviderId::Hosted => &HOSTED_PROVIDER,
        MmrProviderId::MmrApiV2 => &MMR_API_V2_PROVIDER,
        MmrProviderId::Tracker => &TRACKER_PROVIDER,
    }
}

fn default_mmr_provider() -> &'static dyn MmrProvider {
    mmr_provider(selected_provider())
}

fn selected_provider() -> MmrProviderId {
    if self_hosted_mmr_api_host().is_some() {
        return MmrProviderId::MmrApiV2;
    }
    if std::env::var("RL_OVERLAY_MMR_PROVIDER").is_ok_and(|value| value == "tracker") {
        return MmrProviderId::Tracker;
    }
    DEFAULT_MMR_PROVIDER
}

fn self_hosted_mmr_api_host() -> Option<String> {
    std::env::var("RL_OVERLAY_MMR_API_URL")
        .ok()
        .map(|host| host.trim().trim_end_matches('/').to_string())
        .filter(|host| !host.is_empty())
}

fn is_tracked_playlist(playlist_id: i32) -> bool {
    MMR_TRACKED_PLAYLIST_IDS.contains(&playlist_id)
}

fn epic_tracker_account<'a>(name: &'a str, account_id: &'a str) -> &'a str {
    // Rocket League can censor the display name while still exposing PrimaryId.
    // Keep normal name lookups, but never search for a censored Epic name when
    // we have its account ID. Tracker accepts both compact and dashed Epic IDs.
    let valid_id = (account_id.len() == 32 && account_id.bytes().all(|b| b.is_ascii_hexdigit()))
        || (account_id.len() == 36
            && account_id.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            }));
    if name.contains('*') && valid_id {
        account_id
    } else {
        name
    }
}

fn tracker_api_url(player: &TrackerPlayer) -> String {
    let (tracker_platform, use_id) = match player.platform.to_lowercase().as_str() {
        "steam" => ("steam", true),
        "ps4" | "ps5" | "psn" | "playstation" => ("psn", false),
        "xbox" | "xbl" | "xboxone" | "xboxseries" => ("xbl", false),
        "switch" | "nintendo" => ("switch", false),
        _ => ("epic", false),
    };

    let search_term = if use_id {
        &player.player_id
    } else if tracker_platform == "epic" {
        epic_tracker_account(&player.player_name, &player.player_id)
    } else {
        &player.player_name
    };
    let encoded = urlencoding::encode(search_term);
    format!(
        "{MMR_TRACKER_API_HOST}/api/v2/rocket-league/standard/profile/{tracker_platform}/{encoded}"
    )
}

pub(crate) fn tracker_profile_url(info: &PlayerInfo) -> Option<String> {
    if info.is_bot {
        return None;
    }
    let (platform, account) = match info.platform.to_ascii_lowercase().as_str() {
        "steam" => {
            let mut parts = info.primary_id.split('|');
            if !parts.next()?.eq_ignore_ascii_case("steam") {
                return None;
            }
            let id = parts.next()?.trim();
            if id.len() != 17
                || !id.bytes().all(|b| b.is_ascii_digit())
                || id.parse::<u64>().ok()? == 0
            {
                return None;
            }
            ("steam", id)
        }
        "epic" => {
            let mut parts = info.primary_id.split('|');
            let account_id = if parts.next().is_some_and(|p| p.eq_ignore_ascii_case("epic")) {
                parts.next().unwrap_or("").trim()
            } else {
                ""
            };
            ("epic", epic_tracker_account(info.name.trim(), account_id))
        }
        "ps4" | "ps5" | "psn" | "playstation" => ("psn", info.name.trim()),
        "xbox" | "xbl" | "xboxone" | "xboxseries" => ("xbl", info.name.trim()),
        "switch" | "nintendo" => ("switch", info.name.trim()),
        _ => return None,
    };
    if account.is_empty() {
        return None;
    }
    Some(format!(
        "https://rocketleague.tracker.network/rocket-league/profile/{platform}/{}/overview",
        urlencoding::encode(account)
    ))
}

#[derive(thiserror::Error, Debug)]
pub enum MmrError {
    #[error("XUID resolution request failed: {0}")]
    XuidRequest(String),
    #[error("XUID resolution returned non-200 status: {0}")]
    XuidStatus(u16),
    #[error("XUID resolution decode error: {0}")]
    XuidDecode(String),
    #[error("XUID resolution json error: {0}")]
    XuidJson(String),
    #[error("API request error: {0}")]
    ApiRequest(#[from] wreq::Error),
    #[error("HTTP status error: {0}")]
    HttpStatus(u16),
    #[error("Decode error: {0}")]
    Decode(String),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Failed to extract stats")]
    ExtractStats,
    #[error("Provider response error: {0}")]
    ProviderResponse(String),
}

pub(crate) fn provider_access_denied(message: &str) -> bool {
    message.contains("psynet error") && message.contains("AccessDenied")
}

pub async fn resolve_xuid_to_gamertag(
    client: &wreq::Client,
    cache: Option<&std::sync::Mutex<HashMap<String, String>>>,
    xuid: &str,
) -> Result<String, MmrError> {
    if let Some(gamertag) = cache
        .and_then(|c| c.lock().ok())
        .and_then(|g| g.get(xuid).cloned())
    {
        return Ok(gamertag);
    }

    let url = format!("https://api.geysermc.org/v2/xbox/gamertag/{}", xuid);
    let response = client
        .get(&url)
        .send()
        .await
        .map_err(|e| MmrError::XuidRequest(e.to_string()))?;

    let status = response.status();
    if !status.is_success() {
        return Err(MmrError::XuidStatus(status.as_u16()));
    }

    #[derive(Deserialize)]
    struct GeyserResponse {
        gamertag: String,
    }

    let text = response
        .text()
        .await
        .map_err(|e| MmrError::XuidDecode(e.to_string()))?;

    let res: GeyserResponse =
        serde_json::from_str(&text).map_err(|e| MmrError::XuidJson(e.to_string()))?;

    if let Some(mut guard) = cache.and_then(|c| c.lock().ok()) {
        const MAX_XUID_CACHE_SIZE: usize = 2000;
        if guard.len() >= MAX_XUID_CACHE_SIZE {
            guard.clear();
        }
        guard.insert(xuid.to_string(), res.gamertag.clone());
    }

    Ok(res.gamertag)
}

async fn send_tracker_request(
    client: &wreq::Client,
    url: &str,
) -> Result<wreq::Response, wreq::Error> {
    tracker_request(client, url).send().await
}

fn tracker_request(client: &wreq::Client, url: &str) -> wreq::RequestBuilder {
    client
        .get(url)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Accept", "application/json, text/plain, */*")
        .header("Referer", "https://rocketleague.tracker.network/")
        .header("Origin", "https://rocketleague.tracker.network")
        .header("Sec-Fetch-Site", "cross-site")
        .header("Sec-Fetch-Mode", "cors")
        .header("Sec-Fetch-Dest", "empty")
}

pub async fn fetch_tracker_snapshot(
    client: &wreq::Client,
    cache: Option<&std::sync::Mutex<HashMap<String, String>>>,
    player: &TrackerPlayer,
) -> Result<TrackerSnapshot, MmrError> {
    let mut resolved_player = player.clone();
    let platform_lower = player.platform.to_lowercase();
    if (platform_lower == "xbox"
        || platform_lower == "xbl"
        || platform_lower == "xboxone"
        || platform_lower == "xboxseries")
        && player.player_id.parse::<u64>().is_ok()
    {
        match resolve_xuid_to_gamertag(client, cache, &player.player_id).await {
            Ok(gamertag) => {
                resolved_player.player_name = gamertag;
            }
            Err(err) => {
                log::error!(
                    "Failed to resolve Xbox XUID {} to gamertag: {}. Falling back to display name: {}",
                    player.player_id,
                    err,
                    player.player_name
                );
            }
        }
    }

    let api_url = tracker_api_url(&resolved_player);
    let tracker_client = TRACKER_CLIENT.as_ref().map_err(|error| {
        MmrError::ProviderResponse(format!("Could not initialize Tracker client: {error}"))
    })?;
    let mut response = send_tracker_request(tracker_client, &api_url).await?;

    let mut status = response.status();
    if status.as_u16() == 404
        && platform_lower == "steam"
        && resolved_player.player_id != resolved_player.player_name
    {
        let mut fallback_player = resolved_player.clone();
        fallback_player.player_id = fallback_player.player_name.clone();
        let fallback_url = tracker_api_url(&fallback_player);
        if let Ok(resp) = send_tracker_request(tracker_client, &fallback_url).await {
            let fallback_status = resp.status();
            if fallback_status.is_success() {
                response = resp;
                status = fallback_status;
            }
        }
    }

    if !status.is_success() {
        return Err(MmrError::HttpStatus(status.as_u16()));
    }

    let text = response
        .text()
        .await
        .map_err(|e| MmrError::Decode(e.to_string()))?;
    let payload: Value = serde_json::from_str(&text)?;

    extract_tracker_stats(&payload).ok_or(MmrError::ExtractStats)
}

fn extract_tracker_stats(payload: &Value) -> Option<TrackerSnapshot> {
    let data = payload.get("data")?;
    let metadata = data.get("metadata");
    let segments = data.get("segments")?.as_array()?;

    let mut snapshot = TrackerSnapshot {
        last_updated: metadata
            .and_then(|v| v.get("lastUpdated"))
            .and_then(|v| v.get("value"))
            .and_then(Value::as_str)
            .map(ToString::to_string),
        current_season: metadata
            .and_then(|v| v.get("currentSeason"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok()),
        ..Default::default()
    };

    for segment in segments {
        if segment.get("type").and_then(Value::as_str) == Some("peak-rating") {
            let playlist_id = segment
                .get("attributes")
                .and_then(|v| v.get("playlistId"))
                .and_then(Value::as_i64)
                .and_then(|id| i32::try_from(id).ok());
            if !playlist_id.is_some_and(|id| id != 0 && id != 34 && is_tracked_playlist(id)) {
                continue;
            }
            let stat = &segment["stats"]["peakRating"];
            let (Some(rating), Some(playlist_name), Some(tier_name)) = (
                stat.get("value")
                    .and_then(Value::as_i64)
                    .and_then(|v| i32::try_from(v).ok()),
                segment["metadata"]["name"].as_str(),
                stat["metadata"]["name"].as_str(),
            ) else {
                continue;
            };
            if rating <= 0 || tier_name.eq_ignore_ascii_case("Unranked") {
                continue;
            }
            let peak = MmrPeakRating {
                playlist_name: playlist_name.to_string(),
                rating,
                tier_name: tier_name.to_string(),
                season: stat["metadata"]["season"].as_str().map(str::to_string),
            };
            if snapshot
                .peak_rating
                .as_ref()
                .is_none_or(|current| rating > current.rating)
            {
                snapshot.peak_rating = Some(peak);
            }
            continue;
        }
        if segment.get("type").and_then(Value::as_str) != Some("playlist") {
            continue;
        }

        let playlist_id = segment
            .get("attributes")
            .and_then(|v| v.get("playlistId"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());
        let Some(playlist_id) = playlist_id else {
            continue;
        };
        if !is_tracked_playlist(playlist_id) {
            continue;
        }

        let stats = segment.get("stats");
        let rating = stats
            .and_then(|v| v.get("rating"))
            .and_then(|v| v.get("value"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok());
        let Some(rating) = rating else {
            continue;
        };

        let matches = stats
            .and_then(|v| v.get("matchesPlayed"))
            .and_then(|v| v.get("value"))
            .and_then(Value::as_i64)
            .and_then(|v| i32::try_from(v).ok())
            .filter(|matches| *matches >= 0);
        let name = segment
            .get("metadata")
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Playlist {playlist_id}"));
        let tier_name = stats
            .and_then(|v| v.get("tier"))
            .and_then(|v| v.get("metadata"))
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_default();

        snapshot.playlists.insert(
            playlist_id,
            TrackerPlaylistSnapshot {
                name,
                rating,
                matches,
                tier_name,
            },
        );
    }

    Some(snapshot)
}

impl MmrProvider for TrackerProvider {
    fn name(&self) -> &'static str {
        "Tracker Network"
    }

    fn fetch<'a>(
        &'a self,
        client: &'a wreq::Client,
        xuid_cache: Option<&'a std::sync::Mutex<HashMap<String, String>>>,
        player: &'a TrackerPlayer,
    ) -> MmrProviderFuture<'a> {
        Box::pin(fetch_tracker_snapshot(client, xuid_cache, player))
    }
}

impl MmrProvider for MmrApiV2Provider {
    fn name(&self) -> &'static str {
        "Rocket League MMR"
    }

    fn fetch<'a>(
        &'a self,
        client: &'a wreq::Client,
        _xuid_cache: Option<&'a std::sync::Mutex<HashMap<String, String>>>,
        player: &'a TrackerPlayer,
    ) -> MmrProviderFuture<'a> {
        Box::pin(fetch_mmr_api_v2_snapshot(client, player))
    }
}

impl MmrProvider for HostedProvider {
    fn name(&self) -> &'static str {
        "RL Platform rank service"
    }

    fn fetch<'a>(
        &'a self,
        _client: &'a wreq::Client,
        _xuid_cache: Option<&'a std::sync::Mutex<HashMap<String, String>>>,
        player: &'a TrackerPlayer,
    ) -> MmrProviderFuture<'a> {
        Box::pin(fetch_hosted(player, false))
    }
}

async fn fetch_hosted(player: &TrackerPlayer, progress: bool) -> Result<MmrSnapshot, MmrError> {
    let text = crate::mmr_service::fetch_skills(&rocket_league_player_id(player), progress).await?;
    mmr_api_v2_snapshot(serde_json::from_str(&text)?)
}

pub async fn fetch_mmr_snapshot(
    client: &wreq::Client,
    xuid_cache: Option<&std::sync::Mutex<HashMap<String, String>>>,
    player: &TrackerPlayer,
) -> Result<TrackerSnapshot, MmrError> {
    if !MMR_FALLBACK_ENABLED {
        return default_mmr_provider()
            .fetch(client, xuid_cache, player)
            .await;
    }
    fetch_with_fallback(
        default_mmr_provider(),
        mmr_provider(MmrProviderId::MmrApiV2),
        &PRIMARY_RETRY_AFTER,
        client,
        xuid_cache,
        player,
    )
    .await
}

async fn fetch_with_fallback(
    primary: &dyn MmrProvider,
    fallback: &dyn MmrProvider,
    retry_after: &Mutex<Option<Instant>>,
    client: &wreq::Client,
    xuid_cache: Option<&Mutex<HashMap<String, String>>>,
    player: &TrackerPlayer,
) -> Result<TrackerSnapshot, MmrError> {
    let cooling_down = retry_after
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|until| Instant::now() < until);
    if !cooling_down {
        match primary.fetch(client, xuid_cache, player).await {
            Ok(snapshot) if !snapshot.playlists.is_empty() || snapshot.peak_rating.is_some() => {
                return Ok(snapshot);
            }
            Ok(_) => {
                log::warn!(
                    "{} returned no playlist data; trying {}.",
                    primary.name(),
                    fallback.name()
                );
            }
            Err(MmrError::ProviderResponse(ref message)) if provider_access_denied(message) => {
                *retry_after.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_secs(300));
                log::warn!(
                    "{} received PsyNet AccessDenied; using {} for five minutes.",
                    primary.name(),
                    fallback.name()
                );
            }
            Err(MmrError::HttpStatus(status))
                if status == 403 || status == 429 || (500..=599).contains(&status) =>
            {
                *retry_after.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_secs(60));
                log::warn!(
                    "{} returned HTTP {status}; using {} for one minute.",
                    primary.name(),
                    fallback.name()
                );
            }
            Err(MmrError::ApiRequest(error)) => {
                *retry_after.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(Instant::now() + Duration::from_secs(60));
                log::warn!(
                    "{} request failed: {error}; using {} for one minute.",
                    primary.name(),
                    fallback.name()
                );
            }
            Err(error) => {
                log::warn!(
                    "{} failed: {error}; trying {}.",
                    primary.name(),
                    fallback.name()
                );
            }
        }
    }
    fallback
        .fetch(client, xuid_cache, player)
        .await
        .inspect_err(|error| log::warn!("{} fallback failed: {error}", fallback.name()))
}

#[derive(Deserialize)]
struct MmrApiV2Response {
    #[serde(default, rename = "rewardLevel")]
    reward_level: Value,
    #[serde(default, rename = "rewardWins")]
    reward_wins: Value,
    #[serde(default)]
    sigma: Value,
    playlists: Option<Vec<MmrApiV2Playlist>>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default, rename = "notice to people scraping")]
    traffic_notice: Option<String>,
}

#[derive(Deserialize)]
struct MmrApiV2Playlist {
    id: i32,
    mmr: i32,
    tier: i32,
    division: Option<i32>,
}

async fn fetch_mmr_api_v2_snapshot(
    client: &wreq::Client,
    player: &TrackerPlayer,
) -> Result<TrackerSnapshot, MmrError> {
    let primary_id = rocket_league_player_id(player);
    let host = self_hosted_mmr_api_host().unwrap_or_else(|| MMR_API_V2_HOST.to_string());
    let url = format!(
        "{host}/get-skills?playerId={}",
        urlencoding::encode(&primary_id)
    );
    let response = client
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        return Err(MmrError::HttpStatus(status.as_u16()));
    }
    let text = response
        .text()
        .await
        .map_err(|error| MmrError::Decode(error.to_string()))?;
    let response: MmrApiV2Response = serde_json::from_str(&text)?;
    mmr_api_v2_snapshot(response)
}

fn mmr_api_v2_snapshot(response: MmrApiV2Response) -> Result<TrackerSnapshot, MmrError> {
    if let Some(error) = response.error.filter(|error| !error.trim().is_empty()) {
        return Err(MmrError::ProviderResponse(error));
    }
    if response.traffic_notice.is_some() {
        return Err(MmrError::ProviderResponse(
            "Rocket League MMR is restricting automated traffic and returned a notice instead of ranks. Provider access must be restored before this fallback can supply rank data."
                .to_string(),
        ));
    }

    let playlists = response.playlists.ok_or_else(|| {
        MmrError::ProviderResponse(
            "Rocket League MMR response is missing playlist data.".to_string(),
        )
    })?;

    // Optional progress fields must never invalidate an otherwise usable rank.
    let rewards = match (
        response.reward_level.as_u64(),
        response.reward_wins.as_u64(),
    ) {
        (Some(level @ 0..=8), Some(wins @ 0..=10)) => Some(SeasonRewards {
            level: level as u8,
            wins: wins as u8,
        }),
        _ => None,
    };
    let mut snapshot = TrackerSnapshot {
        rewards,
        ..Default::default()
    };
    for playlist in playlists {
        if !is_tracked_playlist(playlist.id) {
            continue;
        }
        if let Some(sigma) = response
            .sigma
            .get(playlist.id.to_string())
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite() && *v > 0.)
        {
            snapshot
                .sigma_milli
                .insert(playlist.id, (sigma * 1000.).round() as u32);
        }
        snapshot.playlists.insert(
            playlist.id,
            TrackerPlaylistSnapshot {
                name: playlist_name(playlist.id).to_string(),
                rating: playlist.mmr,
                matches: None,
                tier_name: rank_label(playlist.tier, playlist.division),
            },
        );
    }
    if snapshot.playlists.is_empty() {
        return Err(MmrError::ProviderResponse(
            "Rocket League MMR returned no supported playlist data.".to_string(),
        ));
    }
    Ok(snapshot)
}

fn rocket_league_player_id(player: &TrackerPlayer) -> String {
    if player.primary_id.matches('|').count() >= 2 {
        return player.primary_id.clone();
    }
    let platform = match player.platform.to_ascii_lowercase().as_str() {
        "steam" => "Steam",
        "ps4" | "ps5" | "psn" | "playstation" => "PS4",
        "xbox" | "xbl" | "xboxone" | "xboxseries" => "XboxOne",
        "switch" | "nintendo" => "Switch",
        _ => "Epic",
    };
    format!("{platform}|{}|0", player.player_id)
}

fn playlist_name(playlist_id: i32) -> &'static str {
    match playlist_id {
        0 => "Casual",
        10 => "Ranked Duel 1v1",
        11 => "Ranked Doubles 2v2",
        12 => "Solo Standard 3v3",
        13 => "Ranked Standard 3v3",
        27 => "Ranked Hoops",
        28 => "Ranked Rumble",
        29 => "Ranked Dropshot",
        30 => "Ranked Snow Day",
        34 => "Tournament",
        61 => "Ranked Quads 4v4",
        63 => "Playlist 63",
        _ => "Unknown Playlist",
    }
}

fn rank_label(tier: i32, division: Option<i32>) -> String {
    let name = tier_name(tier);
    match (tier, division) {
        (1..=21, Some(d @ 0..=3)) => format!("{name} Div {}", ["I", "II", "III", "IV"][d as usize]),
        _ => name.to_owned(),
    }
}

fn tier_name(tier: i32) -> &'static str {
    const TIERS: [&str; 23] = [
        "Unranked",
        "Bronze I",
        "Bronze II",
        "Bronze III",
        "Silver I",
        "Silver II",
        "Silver III",
        "Gold I",
        "Gold II",
        "Gold III",
        "Platinum I",
        "Platinum II",
        "Platinum III",
        "Diamond I",
        "Diamond II",
        "Diamond III",
        "Champion I",
        "Champion II",
        "Champion III",
        "Grand Champion I",
        "Grand Champion II",
        "Grand Champion III",
        "Supersonic Legend",
    ];
    usize::try_from(tier)
        .ok()
        .and_then(|tier| TIERS.get(tier))
        .copied()
        .unwrap_or("Unknown Rank")
}

type LobbyTarget = (PlayerKey, String, TrackerPlayer);

#[derive(Default)]
struct LobbyLookups {
    cached: Vec<(PlayerKey, TrackerSnapshot)>,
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

fn parse_batch(body: &str, ids: &[String]) -> Result<HashMap<String, TrackerSnapshot>, MmrError> {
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
    snapshot: TrackerSnapshot,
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

pub fn start_mmr_fetch_task(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut batch_retry_after: Option<Instant> = None;
        let mut mmr_cache: HashMap<String, MmrCacheEntry> = HashMap::new();
        let mut failed_fetches = Arc::new(HashMap::<String, Instant>::new());
        let mut cooldown_until = None;

        loop {
            // Bound lookup frequency even when lobby state changes rapidly.
            sleep(Duration::from_secs(2)).await;

            let now = Instant::now();
            if failed_fetches.values().any(|&deadline| deadline <= now) {
                Arc::make_mut(&mut failed_fetches).retain(|_, deadline| *deadline > now);
                state.mmr.failed_lobby_lookups.store(failed_fetches.clone());
                state.request_ui_repaint();
            }

            // Clean up expired entries in mmr_cache
            mmr_cache.retain(|_, entry| entry.fetched_at.elapsed() < MMR_CACHE_TTL);

            // Bound MMR cache capacity
            const MAX_MMR_CACHE_SIZE: usize = 2000;
            if mmr_cache.len() > MAX_MMR_CACHE_SIZE {
                let mut entries: Vec<(String, Instant)> = mmr_cache
                    .iter()
                    .map(|(k, e)| (k.clone(), e.fetched_at))
                    .collect();
                entries.sort_by_key(|e| e.1);
                for (key, _) in entries.iter().take(500) {
                    mmr_cache.remove(key);
                }
            }

            if let Some(until) = cooldown_until {
                if Instant::now() < until {
                    continue;
                }
                cooldown_until = None;
            }

            if !state.system.config.load().show_lobby_ranks {
                continue;
            }

            let LobbyLookups {
                cached,
                mut pending,
            } = lobby_lookups(&state.game.players.load(), &mmr_cache, &failed_fetches);
            for (key, snapshot) in cached {
                apply_player_mmr(&state, &key, snapshot, true);
            }

            if pending.len() > 1
                && selected_provider() == MmrProviderId::Hosted
                && batch_retry_after.is_none_or(|until| Instant::now() >= until)
            {
                let ids: Vec<_> = pending
                    .iter()
                    .map(|(_, _, player)| rocket_league_player_id(player))
                    .collect();
                let result = crate::mmr_service::fetch_batch(&ids)
                    .await
                    .and_then(|body| parse_batch(&body, &ids));
                match result {
                    Ok(mut snapshots) => {
                        append_tracker_log(
                            &state,
                            format!(
                                "Lobby batch returned {} of {} ranks",
                                snapshots.len(),
                                ids.len()
                            ),
                        );
                        pending.retain(|(key, cache_key, player)| {
                            let Some(snapshot) = snapshots.remove(&rocket_league_player_id(player))
                            else {
                                return true;
                            };
                            apply_player_mmr(&state, key, snapshot.clone(), false);
                            mmr_cache.insert(
                                cache_key.clone(),
                                MmrCacheEntry {
                                    snapshot,
                                    fetched_at: Instant::now(),
                                },
                            );
                            false
                        });
                        if pending.is_empty() {
                            continue;
                        }
                    }
                    Err(MmrError::HttpStatus(401 | 403 | 429)) => {
                        cooldown_until = Some(Instant::now() + Duration::from_secs(60));
                        continue;
                    }
                    Err(_) => append_tracker_log(
                        &state,
                        "Batch unavailable, using individual lookups".into(),
                    ),
                }
                // Avoid repeating a partial batch or hammering an older gateway.
                batch_retry_after = Some(Instant::now() + Duration::from_secs(30));
            }
            if let Some((player_key, cache_key, tracker_player)) = pending.into_iter().next() {
                let name = tracker_player.player_name.clone();
                let provider = default_mmr_provider();

                append_tracker_log(
                    &state,
                    format!(
                        "Fetching MMR for {} ({}) via {}",
                        name,
                        tracker_player.platform,
                        provider.name()
                    ),
                );
                match fetch_mmr_snapshot(
                    &state.system.http_client,
                    Some(&state.mmr.xuid_gamertag_cache),
                    &tracker_player,
                )
                .await
                {
                    Ok(snapshot) => {
                        append_tracker_log(
                            &state,
                            format!(
                                "Success: Fetched {} ({}). Playlists: {}",
                                name,
                                tracker_player.platform,
                                snapshot.playlists.len()
                            ),
                        );
                        mmr_cache.insert(
                            cache_key.clone(),
                            MmrCacheEntry {
                                snapshot: snapshot.clone(),
                                fetched_at: Instant::now(),
                            },
                        );
                        apply_player_mmr(&state, &player_key, snapshot, false);
                    }
                    Err(e) => {
                        let backoff = match e {
                            MmrError::HttpStatus(404) => {
                                // Cache a missing profile so the lobby does not repeatedly query it.
                                // Cache an empty MMR snapshot so we don't query this player again.
                                append_tracker_log(
                                    &state,
                                    format!(
                                        "Cached empty MMR (404/not found) for {} ({})",
                                        name, tracker_player.platform
                                    ),
                                );
                                let snapshot = TrackerSnapshot::default();
                                mmr_cache.insert(
                                    cache_key.clone(),
                                    MmrCacheEntry {
                                        snapshot: snapshot.clone(),
                                        fetched_at: Instant::now(),
                                    },
                                );
                                apply_player_mmr(&state, &player_key, snapshot, false);
                                None
                            }
                            MmrError::HttpStatus(429) => {
                                append_tracker_log(
                                    &state,
                                    format!(
                                        "Error fetching {} ({}): Rate limited (429)",
                                        name, tracker_player.platform
                                    ),
                                );
                                log::warn!(
                                    "MMR fetching rate limited: 429. Cooling down for 60 seconds."
                                );
                                Some((60, 300))
                            }
                            MmrError::HttpStatus(403) => {
                                append_tracker_log(
                                    &state,
                                    format!(
                                        "Error fetching {} ({}): Blocked (403)",
                                        name, tracker_player.platform
                                    ),
                                );
                                log::warn!(
                                    "MMR fetching blocked: 403. Cooling down for 60 seconds."
                                );
                                Some((60, 300))
                            }
                            MmrError::ProviderResponse(ref message)
                                if provider_access_denied(message) =>
                            {
                                append_tracker_log(
                                    &state,
                                    format!(
                                        "MMR provider unavailable for {} ({}): upstream PsyNet access denied",
                                        name, tracker_player.platform
                                    ),
                                );
                                log::warn!(
                                    "MMR provider's upstream PsyNet access was denied. Cooling down for 5 minutes."
                                );
                                Some((300, 300))
                            }
                            other => {
                                let err_str = other.to_string();
                                append_tracker_log(
                                    &state,
                                    format!(
                                        "Error fetching {} ({}): {}",
                                        name, tracker_player.platform, err_str
                                    ),
                                );
                                Some((5, 120))
                            }
                        };
                        if let Some((global_delay, player_delay)) = backoff {
                            let now = Instant::now();
                            cooldown_until = Some(now + Duration::from_secs(global_delay));
                            Arc::make_mut(&mut failed_fetches)
                                .insert(cache_key.clone(), now + Duration::from_secs(player_delay));
                            state.mmr.failed_lobby_lookups.store(failed_fetches.clone());
                            state.request_ui_repaint();
                        }
                    }
                }
            }
        }
    });
}

fn tracker_player_from_info(info: &PlayerInfo) -> Option<(String, TrackerPlayer)> {
    let platform_lower = info.platform.to_lowercase();
    if info.is_local || info.is_bot || platform_lower == "bot" || platform_lower == "unknown" {
        return None;
    }

    // Extract the actual ID from PrimaryId, e.g. "Steam|76561197981997358|0".
    // Bolt: Avoid collecting string splits into a Vec
    let actual_id = info
        .primary_id
        .split('|')
        .nth(1)
        .filter(|id| !id.trim().is_empty())
        .map(|id| id.to_string())
        .unwrap_or_else(|| info.name.clone());
    Some((
        lobby_mmr_cache_key(info),
        TrackerPlayer {
            platform: info.platform.clone(),
            player_name: info.name.clone(),
            player_id: actual_id,
            primary_id: info.primary_id.clone(),
        },
    ))
}

fn lobby_mmr_cache_key(player: &PlayerInfo) -> String {
    if player.primary_id.trim().is_empty() {
        format!(
            "{}|{}",
            player.platform.to_lowercase(),
            player.name.to_lowercase()
        )
    } else {
        player.primary_id.to_lowercase()
    }
}

pub(crate) fn lobby_rank_lookup_failed(
    player: &PlayerInfo,
    failed_fetches: &HashMap<String, Instant>,
) -> bool {
    !player.is_bot
        && !failed_fetches.is_empty()
        && failed_fetches.contains_key(&lobby_mmr_cache_key(player))
}

fn claim_local_mmr_refresh(state: &AppState, identity: &LocalPlayerIdentity) -> Option<u64> {
    let mut coordinator = state
        .mmr
        .local_mmr_refresh
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let current_identity = state.game.local_player_identity.load();
    if !current_identity.same_account(identity) {
        return None;
    }

    let generation = coordinator.begin(identity)?;
    state.mmr.local_mmr.rcu(|current| {
        let mut next = (**current).clone();
        next.fetching = true;
        next.error.clear();
        Arc::new(next)
    });
    state.request_ui_repaint();
    Some(generation)
}

fn publish_local_mmr_start_error(
    state: &AppState,
    expected_identity: Option<&LocalPlayerIdentity>,
    message: String,
) {
    let coordinator = state
        .mmr
        .local_mmr_refresh
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let current_identity = state.game.local_player_identity.load();
    let identity_is_current = expected_identity.map_or_else(
        || !current_identity.is_known(),
        |identity| current_identity.same_account(identity),
    );
    if !identity_is_current || !coordinator.is_idle() {
        return;
    }

    state.mmr.local_mmr.rcu(|current| {
        let mut next = (**current).clone();
        next.fetching = false;
        next.error.clone_from(&message);
        Arc::new(next)
    });
    state.request_ui_repaint();
}

fn complete_local_mmr_refresh(
    state: &AppState,
    generation: u64,
    identity: &LocalPlayerIdentity,
    result: Result<TrackerSnapshot, String>,
) -> bool {
    let mut coordinator = state
        .mmr
        .local_mmr_refresh
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if !coordinator.is_current(generation, identity) {
        return false;
    }

    let current_identity = state.game.local_player_identity.load();
    let identity_is_current = current_identity.same_account(identity);
    coordinator.finish(generation, identity);

    state.mmr.local_mmr.rcu(|current| {
        let mut next = (**current).clone();
        next.fetching = false;
        if !identity_is_current {
            next.error = "Local player changed; discarded the previous rank refresh.".to_string();
            return Arc::new(next);
        }

        match &result {
            Ok(snapshot) => {
                next.observe_ratings(snapshot, state.game.session.load().matches_played);
                next.previous = next.current.take();
                next.current = Some(snapshot.clone());
                next.last_updated_unix_ms = crate::stats_api::now_ms();
                next.error.clear();
            }
            Err(error) => next.error.clone_from(error),
        }
        Arc::new(next)
    });
    state.request_ui_repaint();
    identity_is_current
}

pub fn start_local_mmr_refresh(state: Arc<AppState>) {
    if !state.system.config.load().show_lobby_ranks {
        return;
    }

    let identity = (*state.game.local_player_identity.load()).clone();
    if !identity.is_known() {
        publish_local_mmr_start_error(
            &state,
            None,
            "Waiting for local player identity from Stats API.".to_string(),
        );
        return;
    }

    let now = crate::stats_api::now_ms();
    let cooldown_ms = 15_000;
    let current_state = state.mmr.local_mmr.load();
    if now.saturating_sub(current_state.last_updated_unix_ms) < cooldown_ms {
        let remaining_secs =
            (cooldown_ms - now.saturating_sub(current_state.last_updated_unix_ms)) / 1000;
        publish_local_mmr_start_error(
            &state,
            Some(&identity),
            format!("Refresh on cooldown. Please wait {remaining_secs}s."),
        );
        return;
    }
    drop(current_state);

    let Some((_, tracker_player)) = tracker_player_from_identity(&identity) else {
        publish_local_mmr_start_error(
            &state,
            Some(&identity),
            "Local player platform is not supported by the MMR provider.".to_string(),
        );
        return;
    };

    let runtime = match tokio::runtime::Handle::try_current() {
        Ok(runtime) => runtime,
        Err(error) => {
            publish_local_mmr_start_error(
                &state,
                Some(&identity),
                format!("Could not start local MMR refresh: {error}"),
            );
            return;
        }
    };

    let Some(generation) = claim_local_mmr_refresh(&state, &identity) else {
        return;
    };

    runtime.spawn(async move {
        let provider = default_mmr_provider();
        append_tracker_log(
            &state,
            format!(
                "Fetching local player MMR for {} ({}) via {}",
                identity.name,
                identity.platform,
                provider.name()
            ),
        );
        let result = if selected_provider() == MmrProviderId::Hosted {
            fetch_hosted(&tracker_player, true).await
        } else {
            fetch_mmr_snapshot(
                &state.system.http_client,
                Some(&state.mmr.xuid_gamertag_cache),
                &tracker_player,
            )
            .await
        }
        .map_err(|error| error.to_string());

        let completion_log = match &result {
            Ok(snapshot) => format!(
                "Success: Fetched local player {} ({}). Playlists: {}",
                identity.name,
                identity.platform,
                snapshot.playlists.len()
            ),
            Err(error) => format!(
                "Error fetching local player {} ({}): {}",
                identity.name, identity.platform, error
            ),
        };
        if complete_local_mmr_refresh(&state, generation, &identity, result) {
            append_tracker_log(&state, completion_log);
        } else {
            append_tracker_log(
                &state,
                format!(
                    "Discarded stale local player MMR result for {} ({})",
                    identity.name, identity.platform
                ),
            );
        }
    });
}

fn tracker_player_from_identity(
    identity: &crate::state::LocalPlayerIdentity,
) -> Option<(String, TrackerPlayer)> {
    let info = PlayerInfo {
        name: identity.name.clone(),
        primary_id: identity.primary_id.clone(),
        platform: identity.platform.clone(),
        ..Default::default()
    };
    tracker_player_from_info(&info)
}

fn append_tracker_log(state: &AppState, message: String) {
    if let Ok(mut logs) = state.mmr.debug_tracker_logs.lock() {
        let time_str =
            if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                let secs = now.as_secs();
                let h = (secs / 3600) % 24;
                let m = (secs / 60) % 60;
                let s = secs % 60;
                format!("{:02}:{:02}:{:02}", h, m, s)
            } else {
                "00:00:00".to_string()
            };
        logs.push_back(format!("[{time_str}] {message}"));
        if logs.len() > 100 {
            logs.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{LocalPlayerIdentity, PlayerInfo, PlayerKey, PlayerMap};

    #[tokio::test]
    async fn tracker_client_preserves_windows_profile_and_decodes_gzip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/profile", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let mut buffer = [0; 4096];
                let count = socket.read(&mut buffer).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
            }
            let headers = String::from_utf8(request).unwrap().to_ascii_lowercase();
            assert!(headers.contains("windows nt 10.0"));
            assert!(headers.contains("chrome/137."));
            assert!(headers.contains("sec-ch-ua-platform: \"windows\""));
            assert!(!headers.contains("\r\nupgrade-insecure-requests:"));
            assert!(!headers.contains("\r\nsec-fetch-user:"));
            assert!(headers.contains("\r\nsec-fetch-mode: cors\r\n"));
            assert!(headers.contains("\r\nsec-fetch-dest: empty\r\n"));
            assert!(headers.contains("\r\naccept: application/json, text/plain, */*\r\n"));
            let encoding = headers
                .lines()
                .find_map(|line| line.strip_prefix("accept-encoding:"))
                .expect("browser profile must advertise response decompression");
            for supported in ["gzip", "deflate", "br", "zstd"] {
                assert!(encoding.split(',').any(|value| value.trim() == supported));
            }
            // Fixed gzip fixture containing {"ok":true}.
            let body = [
                31, 139, 8, 0, 0, 0, 0, 0, 2, 255, 171, 86, 202, 207, 86, 178, 42, 41, 42, 77, 173,
                5, 0, 144, 95, 212, 167, 11, 0, 0, 0,
            ];
            socket
                .write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await
                .unwrap();
            socket.write_all(&body).await.unwrap();
        });
        let client = build_tracker_client().unwrap();
        let response = tokio::time::timeout(
            Duration::from_secs(5),
            send_tracker_request(&client, &endpoint),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.text().await.unwrap(), r#"{"ok":true}"#);
        server.await.unwrap();
    }

    #[test]
    fn masked_epic_names_use_account_id_for_rank_requests_and_profile_links() {
        for account_id in [
            "6ab1738e78a24012843b95ed46742ab7",
            "6ab1738e-78a2-4012-843b-95ed46742ab7",
        ] {
            for name in ["*****", "Player***"] {
                let info = PlayerInfo {
                    name: name.into(),
                    platform: "Epic".into(),
                    primary_id: format!("Epic|{account_id}|0"),
                    ..Default::default()
                };
                let (_, player) = tracker_player_from_info(&info).unwrap();
                assert_eq!(
                    tracker_api_url(&player),
                    format!(
                        "{MMR_TRACKER_API_HOST}/api/v2/rocket-league/standard/profile/epic/{account_id}"
                    )
                );
                assert_eq!(
                    tracker_profile_url(&info).unwrap(),
                    format!(
                        "https://rocketleague.tracker.network/rocket-league/profile/epic/{account_id}/overview"
                    )
                );
                assert_eq!(rocket_league_player_id(&player), info.primary_id);
            }
            assert_eq!(
                epic_tracker_account("Visible Name", account_id),
                "Visible Name"
            );
        }
        for account_id in ["", "*****", "123", "not-an-epic-account-id"] {
            assert_eq!(epic_tracker_account("*****", account_id), "*****");
        }
        let steam = TrackerPlayer {
            platform: "Steam".into(),
            player_name: "*****".into(),
            player_id: "76561198000000000".into(),
            primary_id: "Steam|76561198000000000|0".into(),
        };
        assert!(tracker_api_url(&steam).ends_with("/steam/76561198000000000"));
    }

    #[test]
    fn tracker_profile_links_use_platform_identity_and_encode_names() {
        let steam = PlayerInfo {
            name: "Renamed player".into(),
            platform: "Steam".into(),
            primary_id: "Steam|76561198000000000|0".into(),
            is_local: true,
            ..Default::default()
        };
        assert_eq!(
            tracker_profile_url(&steam).unwrap(),
            "https://rocketleague.tracker.network/rocket-league/profile/steam/76561198000000000/overview"
        );
        for (platform, slug) in [
            ("Epic", "epic"),
            ("PS5", "psn"),
            ("Xbox", "xbl"),
            ("Nintendo", "switch"),
        ] {
            let info = PlayerInfo {
                platform: platform.into(),
                name: "Name / 漢字?".into(),
                ..Default::default()
            };
            assert_eq!(
                tracker_profile_url(&info).unwrap(),
                format!(
                    "https://rocketleague.tracker.network/rocket-league/profile/{slug}/Name%20%2F%20%E6%BC%A2%E5%AD%97%3F/overview"
                )
            );
        }
        for primary_id in [
            "",
            "Steam|display-name|0",
            "Epic|76561198000000000|0",
            "Steam|00000000000000000|0",
        ] {
            assert!(
                tracker_profile_url(&PlayerInfo {
                    primary_id: primary_id.into(),
                    ..steam.clone()
                })
                .is_none()
            );
        }
        assert!(
            tracker_profile_url(&PlayerInfo {
                is_bot: true,
                ..steam
            })
            .is_none()
        );
        for platform in ["Unknown", "Other"] {
            assert!(
                tracker_profile_url(&PlayerInfo {
                    platform: platform.into(),
                    name: "Player".into(),
                    ..Default::default()
                })
                .is_none()
            );
        }
        assert!(
            tracker_profile_url(&PlayerInfo {
                platform: "Epic".into(),
                ..Default::default()
            })
            .is_none()
        );
    }

    fn insert_player(players: &mut PlayerMap, player: PlayerInfo) -> PlayerKey {
        let key = PlayerKey::from_account(&player).expect("test player needs account identity");
        players.insert(key.clone(), player);
        key
    }

    fn local_identity(name: &str, account: &str) -> LocalPlayerIdentity {
        LocalPlayerIdentity {
            name: name.to_string(),
            primary_id: format!("Steam|{account}|0"),
            platform: "Steam".to_string(),
        }
    }

    fn local_snapshot(rating: i32) -> TrackerSnapshot {
        let mut snapshot = TrackerSnapshot::default();
        snapshot.playlists.insert(
            11,
            TrackerPlaylistSnapshot {
                name: "Ranked Doubles 2v2".to_string(),
                rating,
                matches: Some(0),
                tier_name: String::new(),
            },
        );
        snapshot
    }

    #[test]
    fn hosted_service_is_the_default_provider() {
        assert_eq!(DEFAULT_MMR_PROVIDER, MmrProviderId::Hosted);
        assert_eq!(default_mmr_provider().name(), "RL Platform rank service");
        assert_eq!(
            mmr_provider(MmrProviderId::Tracker).name(),
            "Tracker Network"
        );
        assert_eq!(
            mmr_provider(MmrProviderId::MmrApiV2).name(),
            "Rocket League MMR"
        );
    }

    #[test]
    fn mmr_api_v2_response_maps_to_existing_snapshot_model() {
        let response: MmrApiV2Response = serde_json::from_value(serde_json::json!({
            "playlists": [
                {"id": 11, "mmr": 1234, "tier": 16, "division": 2},
                {"id": 27, "mmr": 987, "tier": 14, "division": 0},
                {"id": 999, "mmr": 1, "tier": 1, "division": 0}
            ]
        }))
        .unwrap();

        let snapshot = mmr_api_v2_snapshot(response).unwrap();

        assert_eq!(snapshot.playlists.len(), 2);
        assert_eq!(snapshot.playlists[&11].rating, 1234);
        assert_eq!(snapshot.playlists[&11].matches, None);
        assert_eq!(snapshot.playlists[&11].name, "Ranked Doubles 2v2");
        assert_eq!(snapshot.playlists[&11].tier_name, "Champion I Div III");
        assert_eq!(snapshot.playlists[&27].tier_name, "Diamond II Div I");
        assert!(snapshot.peak_rating.is_none());
    }

    #[test]
    fn optional_progress_does_not_break_rank_lookups() {
        let parse = |level: Value, wins: Value| {
            let response = serde_json::json!({
                "playlists":[{"id":11,"mmr":1000,"tier":14},{"id":13,"mmr":1050,"tier":15}],
                "rewardLevel":level,"rewardWins":wins,"sigma":{"11":2.51,"13":-1,"99":4}
            });
            mmr_api_v2_snapshot(serde_json::from_value(response).unwrap()).unwrap()
        };
        let snapshot = parse(0.into(), 0.into());
        assert_eq!(snapshot.rewards, Some(SeasonRewards { level: 0, wins: 0 }));
        assert_eq!(snapshot.sigma_milli, HashMap::from([(11, 2510)]));
        assert_eq!(parse(4.into(), 11.into()).rewards, None);
        assert_eq!(parse(9.into(), 1.into()).rewards, None);
        assert_eq!(parse(3.into(), Value::Null).rewards, None);
    }

    #[test]
    fn tracker_match_counts_preserve_zero_and_missing_values() {
        for (value, expected) in [
            (serde_json::json!(null), None),
            (serde_json::json!(-1), None),
            (serde_json::json!(0), Some(0)),
            (serde_json::json!(42), Some(42)),
        ] {
            let payload = serde_json::json!({"data": {"segments": [{
                "type": "playlist", "attributes": {"playlistId": 11},
                "stats": {"rating": {"value": 1000}, "matchesPlayed": {"value": value}}
            }]}});
            let snapshot = extract_tracker_stats(&payload).unwrap();
            assert_eq!(snapshot.playlists[&11].matches, expected);
        }
        let old_snapshot = serde_json::json!({
            "name": "Ranked Doubles 2v2", "rating": 1000,
            "tier_name": "Diamond I", "matches": 42
        });
        let parsed: MmrPlaylistSnapshot = serde_json::from_value(old_snapshot).unwrap();
        assert_eq!(parsed.matches, Some(42));
    }

    #[test]
    fn tracker_extracts_recorded_peak_rating() {
        let payload = serde_json::json!({
            "data": {
                "segments": [
                    {
                        "type": "playlist",
                        "attributes": {"playlistId": 13},
                        "metadata": {"name": "Ranked Standard 3v3"},
                        "stats": {"rating": {"value": 900}, "tier": {"metadata": {"name": "Diamond I"}}}
                    },
                    {
                        "type": "peak-rating",
                        "attributes": {"playlistId": 13, "season": 14},
                        "metadata": {"name": "Ranked Standard 3v3"},
                        "stats": {"peakRating": {"value": 1642, "metadata": {"name": "Grand Champion I", "season": "Season 14"}}}
                    },
                    {
                        "type": "peak-rating",
                        "attributes": {"playlistId": 11},
                        "metadata": {"name": "Ranked Doubles 2v2"},
                        "stats": {"peakRating": {"value": 1500, "metadata": {"name": "Champion III"}}}
                    },
                    {
                        "type": "peak-rating",
                        "attributes": {"playlistId": 0},
                        "metadata": {"name": "Casual"},
                        "stats": {"peakRating": {"value": 3000, "metadata": {"name": "Unranked"}}}
                    }
                ]
            }
        });

        let snapshot = extract_tracker_stats(&payload).unwrap();
        assert_eq!(snapshot.playlists[&13].rating, 900);
        let peak = snapshot.peak_rating.unwrap();
        assert_eq!(peak.playlist_name, "Ranked Standard 3v3");
        assert_eq!(peak.rating, 1642);
        assert_eq!(peak.tier_name, "Grand Champion I");
        assert_eq!(peak.season.as_deref(), Some("Season 14"));
    }

    #[test]
    fn mmr_api_v2_surfaces_provider_errors() {
        let response: MmrApiV2Response = serde_json::from_value(serde_json::json!({
            "error": "Invalid credentials"
        }))
        .unwrap();

        assert!(matches!(
            mmr_api_v2_snapshot(response),
            Err(MmrError::ProviderResponse(message)) if message == "Invalid credentials"
        ));
    }

    #[test]
    fn mmr_api_v2_rejects_notices_and_empty_data() {
        for payload in [
            serde_json::json!({"notice to people scraping": "Traffic restriction"}),
            serde_json::json!({}),
            serde_json::json!({"playlists": null}),
            serde_json::json!({"playlists": []}),
            serde_json::json!({"playlists": [
                {"id": 999, "mmr": 1234, "tier": 16, "division": 2}
            ]}),
        ] {
            let response = serde_json::from_value(payload).unwrap();
            assert!(matches!(
                mmr_api_v2_snapshot(response),
                Err(MmrError::ProviderResponse(_))
            ));
        }
        let response = serde_json::from_value(serde_json::json!({
            "notice to people scraping": "Traffic restriction"
        }))
        .unwrap();
        assert!(
            mmr_api_v2_snapshot(response)
                .unwrap_err()
                .to_string()
                .contains("restricting automated traffic")
        );
    }

    #[test]
    fn provider_notice_preserves_previous_local_ranks() {
        let state = AppState::new();
        let identity = local_identity("Me", "76561198000000000");
        state
            .game
            .local_player_identity
            .store(Arc::new(identity.clone()));
        let current = local_snapshot(1234);
        let previous = local_snapshot(1225);
        state
            .mmr
            .local_mmr
            .store(Arc::new(crate::state::LocalMmrState {
                current: Some(current.clone()),
                previous: Some(previous.clone()),
                last_updated_unix_ms: 42,
                ..Default::default()
            }));
        let generation = claim_local_mmr_refresh(&state, &identity).unwrap();
        let response = serde_json::from_value(serde_json::json!({
            "notice to people scraping": "Traffic restriction"
        }))
        .unwrap();
        let result = mmr_api_v2_snapshot(response).map_err(|error| error.to_string());
        assert!(complete_local_mmr_refresh(
            &state, generation, &identity, result
        ));
        let mmr = state.mmr.local_mmr.load();
        assert!(!mmr.fetching);
        assert!(mmr.error.contains("restricting automated traffic"));
        assert_eq!(mmr.current.as_ref(), Some(&current));
        assert_eq!(mmr.previous.as_ref(), Some(&previous));
        assert_eq!(mmr.last_updated_unix_ms, 42);
    }

    #[test]
    fn detects_provider_psynet_access_denial() {
        assert!(provider_access_denied(
            "Provider response error: psynet error:{\"Error\":{\"Type\":\"AccessDenied\",\"Message\":\"\"}}"
        ));
        assert!(!provider_access_denied("HTTP status error: 403"));
        assert!(!provider_access_denied("Player was not found"));
    }

    #[tokio::test]
    async fn fallback_handles_primary_failures_and_empty_results() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct Stub {
            calls: AtomicUsize,
            status: u16,
        }
        impl MmrProvider for Stub {
            fn name(&self) -> &'static str {
                "stub"
            }
            fn fetch<'a>(
                &'a self,
                _: &'a wreq::Client,
                _: Option<&'a Mutex<HashMap<String, String>>>,
                _: &'a MmrPlayer,
            ) -> MmrProviderFuture<'a> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    match self.status {
                        200 => Ok(local_snapshot(1234)),
                        204 => Ok(TrackerSnapshot::default()),
                        206 => Ok(TrackerSnapshot {
                            peak_rating: Some(MmrPeakRating {
                                playlist_name: "Ranked Standard 3v3".into(),
                                rating: 1642,
                                tier_name: "Grand Champion I".into(),
                                season: None,
                            }),
                            ..Default::default()
                        }),
                        0 => Err(MmrError::ProviderResponse(
                            "psynet error:{\"Error\":{\"Type\":\"AccessDenied\"}}".into(),
                        )),
                        status => Err(MmrError::HttpStatus(status)),
                    }
                })
            }
        }
        let client = wreq::Client::new();
        let player = TrackerPlayer {
            platform: "Steam".into(),
            player_name: "Test".into(),
            player_id: "1".into(),
            primary_id: "Steam|1|0".into(),
        };
        let denied = Stub {
            calls: AtomicUsize::new(0),
            status: 0,
        };
        let healthy = Stub {
            calls: AtomicUsize::new(0),
            status: 200,
        };
        let missing = Stub {
            calls: AtomicUsize::new(0),
            status: 404,
        };
        let retry_after = Mutex::new(None);
        for _ in 0..2 {
            let snapshot =
                fetch_with_fallback(&denied, &healthy, &retry_after, &client, None, &player)
                    .await
                    .unwrap();
            assert_eq!(snapshot.playlists[&11].rating, 1234);
        }
        assert_eq!(denied.calls.load(Ordering::SeqCst), 1);
        assert_eq!(healthy.calls.load(Ordering::SeqCst), 2);
        *retry_after.lock().unwrap() = Some(Instant::now() - Duration::from_secs(1));
        fetch_with_fallback(&denied, &healthy, &retry_after, &client, None, &player)
            .await
            .unwrap();
        assert_eq!(denied.calls.load(Ordering::SeqCst), 2);

        let server_error = Stub {
            calls: AtomicUsize::new(0),
            status: 502,
        };
        let server_retry_after = Mutex::new(None);
        for _ in 0..2 {
            let snapshot = fetch_with_fallback(
                &server_error,
                &healthy,
                &server_retry_after,
                &client,
                None,
                &player,
            )
            .await
            .unwrap();
            assert_eq!(snapshot.playlists[&11].rating, 1234);
        }
        assert_eq!(server_error.calls.load(Ordering::SeqCst), 1);
        *server_retry_after.lock().unwrap() = Some(Instant::now() - Duration::from_secs(1));
        fetch_with_fallback(
            &server_error,
            &healthy,
            &server_retry_after,
            &client,
            None,
            &player,
        )
        .await
        .unwrap();
        assert_eq!(server_error.calls.load(Ordering::SeqCst), 2);

        // A missing player can still be found by the other provider; do not
        // disable the primary globally for a player-specific failure.
        let missing_retry_after = Mutex::new(None);
        for _ in 0..2 {
            fetch_with_fallback(
                &missing,
                &healthy,
                &missing_retry_after,
                &client,
                None,
                &player,
            )
            .await
            .unwrap();
        }
        assert_eq!(missing.calls.load(Ordering::SeqCst), 2);
        assert!(missing_retry_after.lock().unwrap().is_none());

        for status in [403, 429] {
            let blocked = Stub {
                calls: AtomicUsize::new(0),
                status,
            };
            let blocked_retry_after = Mutex::new(None);
            for _ in 0..2 {
                fetch_with_fallback(
                    &blocked,
                    &healthy,
                    &blocked_retry_after,
                    &client,
                    None,
                    &player,
                )
                .await
                .unwrap();
            }
            assert_eq!(blocked.calls.load(Ordering::SeqCst), 1);
        }

        let empty = Stub {
            calls: AtomicUsize::new(0),
            status: 204,
        };
        let empty_retry_after = Mutex::new(None);
        fetch_with_fallback(&empty, &healthy, &empty_retry_after, &client, None, &player)
            .await
            .unwrap();
        assert!(empty_retry_after.lock().unwrap().is_none());

        let peak_only = Stub {
            calls: AtomicUsize::new(0),
            status: 206,
        };
        let fallback_calls = healthy.calls.load(Ordering::SeqCst);
        let snapshot = fetch_with_fallback(
            &peak_only,
            &healthy,
            &Mutex::new(None),
            &client,
            None,
            &player,
        )
        .await
        .unwrap();
        assert_eq!(snapshot.peak_rating.unwrap().rating, 1642);
        assert_eq!(healthy.calls.load(Ordering::SeqCst), fallback_calls);

        // A working primary must not contact the fallback.
        let missing_calls = missing.calls.load(Ordering::SeqCst);
        fetch_with_fallback(
            &healthy,
            &missing,
            &Mutex::new(None),
            &client,
            None,
            &player,
        )
        .await
        .unwrap();
        assert_eq!(missing.calls.load(Ordering::SeqCst), missing_calls);
        // Propagate a denied fallback so the caller retains its existing backoff behavior.
        let blocked = Stub {
            calls: AtomicUsize::new(0),
            status: 403,
        };
        assert!(matches!(
            fetch_with_fallback(&denied, &blocked, &retry_after, &client, None, &player).await,
            Err(MmrError::HttpStatus(403))
        ));
    }

    #[test]
    fn mmr_api_v2_uses_primary_id_without_rewriting_it() {
        let player = TrackerPlayer {
            platform: "Steam".to_string(),
            player_name: "Display Name".to_string(),
            player_id: "76561198000000000".to_string(),
            primary_id: "Steam|76561198000000000|0".to_string(),
        };
        assert_eq!(
            rocket_league_player_id(&player),
            "Steam|76561198000000000|0"
        );
    }

    #[tokio::test]
    #[ignore = "hits the live default MMR provider"]
    async fn test_default_mmr_provider_live() {
        let player = TrackerPlayer {
            platform: "Steam".to_string(),
            player_name: "documented example".to_string(),
            player_id: "76561198144145654".to_string(),
            primary_id: "Steam|76561198144145654|0".to_string(),
        };
        println!("Fetching MMR from the default provider...");
        let client = wreq::Client::builder()
            .emulation(wreq_util::Profile::Chrome128)
            .build()
            .unwrap();
        let snapshot = fetch_mmr_snapshot(&client, None, &player)
            .await
            .expect("MMR provider chain must return a snapshot");
        assert!(
            !snapshot.playlists.is_empty(),
            "Provider chain returned no playlist data"
        );
        println!(
            "MMR provider chain returned {} playlists",
            snapshot.playlists.len()
        );
    }

    #[tokio::test]
    #[ignore = "diagnostic request to the live Tracker provider; requires network access"]
    async fn tracker_response_diagnostics_live() {
        let client = build_tracker_client().unwrap();
        let url = format!(
            "{MMR_TRACKER_API_HOST}/api/v2/rocket-league/standard/profile/steam/76561198144145654"
        );
        let response = send_tracker_request(&client, &url).await.unwrap();
        println!("Tracker status: {}", response.status());
        // Never print cookies or authentication headers.
        for name in [
            "server",
            "content-type",
            "retry-after",
            "cf-mitigated",
            "cf-ray",
            "x-ratelimit-limit",
            "x-ratelimit-remaining",
            "x-ratelimit-reset",
        ] {
            if let Some(value) = response.headers().get(name) {
                println!("{name}: {}", value.to_str().unwrap_or("<non-text>"));
            }
        }
        if !response.status().is_success() {
            let body = response.text().await.unwrap();
            println!(
                "Tracker error body (first 1500 chars): {}",
                body.chars().take(1500).collect::<String>()
            );
        }
    }

    #[tokio::test]
    #[ignore = "hits the live Tracker provider; requires network access"]
    async fn test_tracker_provider_live() {
        let player = TrackerPlayer {
            platform: "Steam".into(),
            player_name: "documented example".into(),
            player_id: "76561198144145654".into(),
            primary_id: "Steam|76561198144145654|0".into(),
        };
        let client = wreq::Client::builder()
            .timeout(Duration::from_secs(15))
            .build()
            .unwrap();
        let snapshot = fetch_tracker_snapshot(&client, None, &player)
            .await
            .expect("production Tracker client must return a snapshot");
        assert!(
            !snapshot.playlists.is_empty(),
            "Tracker returned no playlist data"
        );
        println!(
            "Production Tracker client returned {} playlists",
            snapshot.playlists.len()
        );
        let peak = snapshot
            .peak_rating
            .expect("Tracker sample has a peak rating");
        println!(
            "Tracker peak: {} {} ({})",
            peak.playlist_name, peak.tier_name, peak.rating
        );
    }

    #[test]
    fn local_mmr_refresh_without_runtime_reports_error() {
        let state = AppState::new();
        state
            .game
            .local_player_identity
            .store(Arc::new(LocalPlayerIdentity {
                name: "Me".to_string(),
                primary_id: "Steam|76561198000000000|0".to_string(),
                platform: "Steam".to_string(),
            }));

        start_local_mmr_refresh(state.clone());

        let local_mmr = state.mmr.local_mmr.load();
        assert!(!local_mmr.fetching);
        assert!(
            local_mmr
                .error
                .starts_with("Could not start local MMR refresh:")
        );
    }

    #[test]
    fn local_mmr_refresh_claim_is_atomic_for_the_same_account() {
        let state = AppState::new();
        let identity = local_identity("Me", "account-a");
        state
            .game
            .local_player_identity
            .store(Arc::new(identity.clone()));
        let barrier = Arc::new(std::sync::Barrier::new(9));
        let claims: Vec<_> = (0..8)
            .map(|_| {
                let state = state.clone();
                let identity = identity.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    claim_local_mmr_refresh(&state, &identity)
                })
            })
            .collect();
        barrier.wait();

        let claimed = claims
            .into_iter()
            .filter_map(|claim| claim.join().unwrap())
            .count();

        assert_eq!(claimed, 1);
        assert!(state.mmr.local_mmr.load().fetching);
    }

    #[test]
    fn superseded_local_mmr_result_cannot_publish_to_a_new_account() {
        let state = AppState::new();
        let first = local_identity("SameName", "account-a");
        let replacement = local_identity("SameName", "account-b");
        state
            .game
            .local_player_identity
            .store(Arc::new(first.clone()));
        let first_generation = claim_local_mmr_refresh(&state, &first).unwrap();

        assert!(state.update_local_player_identity(replacement.clone()));
        let replacement_generation = claim_local_mmr_refresh(&state, &replacement).unwrap();

        assert!(!complete_local_mmr_refresh(
            &state,
            first_generation,
            &first,
            Ok(local_snapshot(1000)),
        ));
        assert!(state.mmr.local_mmr.load().fetching);
        assert!(complete_local_mmr_refresh(
            &state,
            replacement_generation,
            &replacement,
            Ok(local_snapshot(1200)),
        ));

        let local_mmr = state.mmr.local_mmr.load();
        assert!(!local_mmr.fetching);
        assert_eq!(
            local_mmr.current.as_ref().unwrap().playlists[&11].rating,
            1200
        );
        assert!(local_mmr.previous.is_none());
    }

    #[test]
    fn tracker_player_from_info_skips_local_player() {
        let info = PlayerInfo {
            name: "Me".to_string(),
            primary_id: "Steam|1|0".to_string(),
            platform: "Steam".to_string(),
            is_local: true,
            ..Default::default()
        };

        assert!(tracker_player_from_info(&info).is_none());
    }

    #[test]
    fn tracker_player_from_info_uses_stable_primary_id_cache_key() {
        let info = PlayerInfo {
            name: "Opponent".to_string(),
            primary_id: "Steam|76561198000000000|0".to_string(),
            platform: "Steam".to_string(),
            ..Default::default()
        };

        let (cache_key, player) = tracker_player_from_info(&info).unwrap();

        assert_eq!(cache_key, "steam|76561198000000000|0");
        assert_eq!(player.player_id, "76561198000000000");
        assert_eq!(player.player_name, "Opponent");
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
            mmr: Some(TrackerSnapshot::default()),
            ..Default::default()
        };
        let (cache_key, _) = tracker_player_from_info(&opponent).unwrap();
        insert_player(&mut players, opponent);
        let mut cache = HashMap::from([(
            cache_key.clone(),
            MmrCacheEntry {
                snapshot: TrackerSnapshot::default(),
                fetched_at: Instant::now() - MMR_CACHE_TTL - Duration::from_secs(1),
            },
        )]);
        // Match the worker's eviction before selection, with a published snapshot
        // still present (including the empty snapshot used for a cached 404).
        cache.retain(|_, entry| entry.fetched_at.elapsed() < MMR_CACHE_TTL);

        let failures = HashMap::new();
        let next = lobby_lookups(&players, &cache, &failures).pending.pop();
        assert_eq!(next.unwrap().1, cache_key);
        cache.insert(
            cache_key,
            MmrCacheEntry {
                snapshot: TrackerSnapshot::default(),
                fetched_at: Instant::now(),
            },
        );
        let next = lobby_lookups(&players, &cache, &failures).pending.pop();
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

        apply_player_mmr(&state, &old_key, TrackerSnapshot::default(), false);

        let players = state.game.players.load();
        assert!(players[&replacement_key].mmr.is_none());
    }

    #[test]
    fn local_mmr_refresh_skips_when_show_lobby_ranks_is_false() {
        let state = AppState::new();
        let mut config = (**state.system.config.load()).clone();
        config.show_lobby_ranks = false;
        state.system.config.store(Arc::new(config));

        state
            .game
            .local_player_identity
            .store(Arc::new(LocalPlayerIdentity {
                name: "Me".to_string(),
                primary_id: "Steam|76561198000000000|0".to_string(),
                platform: "Steam".to_string(),
            }));

        start_local_mmr_refresh(state.clone());

        let local_mmr = state.mmr.local_mmr.load();
        assert!(!local_mmr.fetching);
        assert!(local_mmr.error.is_empty());
    }

    #[tokio::test]
    #[ignore = "hits live geysermc endpoint"]
    async fn test_resolve_xuid_to_gamertag() {
        let client = wreq::Client::builder()
            .emulation(wreq_util::Profile::Chrome128)
            .build()
            .unwrap();
        let res = resolve_xuid_to_gamertag(&client, None, "2535432196048835").await;
        assert_eq!(res.unwrap(), "Tim203");
    }
}
