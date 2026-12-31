use super::set_status;
use crate::state::AppState;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::io::AsyncWriteExt;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};

use std::time::{Duration, Instant};

const API: &str = "https://ballchasing.com/api/replays";
const MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug)]
enum Failure {
    File(String),
    Stop(String),
    Limited(u64),
}

fn network_failure(error: wreq::Error) -> Failure {
    Failure::Stop(if error.is_timeout() {
        "Download timed out. Check your connection and retry.".into()
    } else {
        "Connection failed while downloading. Retry when online.".into()
    })
}

async fn fetch(
    client: &wreq::Client,
    base: &str,
    key: &str,
    id: &str,
    mut progress: impl FnMut(usize, Option<u64>),
) -> Result<(Vec<u8>, String), Failure> {
    // The shared client's 15 s budget includes the entire response body.
    let response = client
        .get(format!("{base}/{id}/file"))
        .header("Authorization", key)
        .timeout(Duration::from_secs(180))
        .read_timeout(Duration::from_secs(60))
        .send()
        .await
        .map_err(network_failure)?;
    match response.status().as_u16() {
        200 => {}
        401 => {
            return Err(Failure::Stop(
                "API key rejected (401). Verify it in Uploader.".into(),
            ));
        }
        403 => {
            return Err(Failure::Stop(
                "Ballchasing denied file access (403). Check account restrictions.".into(),
            ));
        }
        404 => return Err(Failure::File("Replay not found or private (404).".into())),
        429 => {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.trim().parse::<u64>().ok())
                .unwrap_or(60);
            return Err(Failure::Limited(wait.max(1)));
        }
        code => return Err(Failure::Stop(format!("Download failed (HTTP {code})."))),
    }
    let total = response.content_length();
    if total.is_some_and(|n| n > MAX_BYTES as u64) {
        return Err(Failure::File("Replay exceeds the 128 MiB limit.".into()));
    }
    let mut data = Vec::new();
    let mut stream = response.bytes_stream();
    let mut last = Instant::now();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(network_failure)?;
        if chunk.len() > MAX_BYTES - data.len() {
            return Err(Failure::File("Replay exceeds the 128 MiB limit.".into()));
        }
        data.extend_from_slice(&chunk);
        if last.elapsed() >= Duration::from_millis(200) {
            progress(data.len(), total);
            last = Instant::now();
        }
    }
    progress(data.len(), total);
    super::validate_and_hash(data).await.map_err(|_| {
        Failure::File("Received an invalid or incomplete replay. No file replaced.".into())
    })
}

#[derive(Clone, Default)]
pub struct DownloadProgress {
    pub total: usize,
    pub saved: usize,
    pub skipped: usize,
    pub failed: usize,
    pub message: String,
    pub last_error: String,
    pub remaining: Vec<String>,
    pub retry_at: Option<Instant>,
}

impl DownloadProgress {
    pub fn completed(&self) -> usize {
        self.saved + self.skipped + self.failed
    }

    fn publish(&self, state: &AppState) {
        state
            .replays
            .download_progress
            .store(Arc::new(self.clone()));
        state.request_ui_repaint();
    }
}

pub fn format_uuid_with_dashes(value: &str) -> Option<String> {
    let value = value.trim();
    let raw = if value.starts_with("https://") {
        let url = url::Url::parse(value).ok()?;
        if url.host_str() != Some("ballchasing.com") {
            return None;
        }
        url.path()
            .strip_prefix("/replay/")?
            .trim_end_matches('/')
            .to_owned()
    } else {
        value.to_owned()
    };
    let id = crate::replay_metadata::normalized_replay_id(&raw)?;
    Some(format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..]
    ))
}

fn parse_ids(input: &str) -> Result<Vec<String>, String> {
    let mut seen = std::collections::HashSet::new();
    let mut ids = Vec::new();
    for (i, part) in input
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|v| !v.is_empty())
        .enumerate()
    {
        let id = format_uuid_with_dashes(part).ok_or_else(|| {
            format!(
                "Invalid entry {}. Use Ballchasing replay IDs or replay links.",
                i + 1
            )
        })?;
        if seen.insert(id.clone()) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err("Enter a replay ID or link.".into());
    }
    Ok(ids)
}

pub fn start_download_replay_task(state: Arc<AppState>, input: String) {
    let Ok(guard) = state.replays.maintenance_gate.clone().try_read_owned() else {
        set_status(&state, "Wait for replay maintenance to finish.");
        return;
    };
    if state.replays.download_active.swap(true, Ordering::SeqCst) {
        return;
    }
    let config = state.system.config.load_full();
    state.replays.download_stop.store(false, Ordering::SeqCst);
    tokio::spawn(async move {
        let _guard = guard;
        let mut progress = (*state.replays.download_progress.load_full()).clone();
        if progress.retry_at.is_some_and(|t| t > Instant::now()) {
            progress.message = "Ballchasing rate limit. Wait before retrying.".into();
        } else {
            match parse_ids(&input) {
                Ok(ids) => {
                    progress = DownloadProgress {
                        total: ids.len(),
                        ..Default::default()
                    };
                    run_batch(&state, &config, API, &ids, &mut progress).await;
                    if progress.saved + progress.skipped > 0
                        && state.system.config.load().replays_folder == config.replays_folder
                    {
                        crate::replay_metadata::start_metadata_scan(
                            state.clone(),
                            config.replays_folder.clone(),
                        );
                    }
                }
                Err(error) => {
                    progress = DownloadProgress {
                        message: error,
                        ..Default::default()
                    };
                }
            }
        }
        progress.publish(&state);
        state.replays.download_active.store(false, Ordering::SeqCst);
        state.request_ui_repaint();
    });
}

fn stopped(state: &AppState, config: &crate::state::Config) -> Option<String> {
    if state.replays.download_stop.load(Ordering::SeqCst) {
        return Some("Stopped by user.".into());
    }
    settings_changed(state, config)
}

fn settings_changed(state: &AppState, config: &crate::state::Config) -> Option<String> {
    let current = state.system.config.load();
    if current.replays_folder != config.replays_folder
        || current.ballchasing_api_key != config.ballchasing_api_key
    {
        return Some("Replay folder or API key changed. Review settings before retrying.".into());
    }
    None
}

async fn run_batch(
    state: &Arc<AppState>,
    config: &crate::state::Config,
    base: &str,
    ids: &[String],
    progress: &mut DownloadProgress,
) {
    let folder = Path::new(config.replays_folder.trim());
    let key = config.ballchasing_api_key.trim();
    if key.is_empty() || !tokio::fs::metadata(folder).await.is_ok_and(|m| m.is_dir()) {
        progress.message =
            "Choose a valid folder and enter a Ballchasing API key in Uploader.".into();
        progress.remaining = ids.to_vec();
        return;
    }
    let mut files = std::collections::HashMap::new();
    if let Ok(mut entries) = tokio::fs::read_dir(folder).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name();
            if let Some(name) = name.to_str().filter(|name| {
                Path::new(name)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("replay"))
            }) {
                files.insert(name.to_ascii_lowercase(), entry.path());
            }
        }
    }
    for (index, id) in ids.iter().enumerate() {
        let name = format!("{id}.replay");
        let path = files
            .get(&name)
            .cloned()
            .unwrap_or_else(|| folder.join(&name));
        if let Some(reason) = stopped(state, config) {
            progress.message = reason;
            progress.remaining.extend_from_slice(&ids[index..]);
            return;
        }
        let existing = match inspect_local_replay(&path).await {
            Ok(LocalReplay::Valid) => {
                progress.skipped += 1;
                continue;
            }
            Ok(other) => other,
            Err(reason) => {
                progress.message = reason;
                progress.remaining.extend_from_slice(&ids[index..]);
                return;
            }
        };
        let label = format!("Downloading {} of {}", index + 1, ids.len());
        progress.message = label.clone();
        progress.publish(state);
        // A single worker owns the request schedule across consecutive batches.
        loop {
            if let Some(reason) = stopped(state, config) {
                progress.message = reason;
                progress.remaining.extend_from_slice(&ids[index..]);
                return;
            }
            let wait = reserve_request(state);
            if wait.is_zero() {
                break;
            }
            if wait > Duration::from_secs(2) {
                progress.retry_at = Instant::now().checked_add(wait);
                progress.message = "Hourly download budget reached.".into();
                progress.remaining.extend_from_slice(&ids[index..]);
                return;
            }
            tokio::time::sleep(wait.min(Duration::from_millis(150))).await;
        }
        let result = fetch(
            &state.system.ballchasing_client,
            base,
            key,
            id,
            |size, total| {
                progress.message = format!(
                    "{label} - {} KiB{}",
                    size / 1024,
                    total.map_or_else(String::new, |n| format!(" / {} KiB", n.div_ceil(1024)))
                );
                progress.publish(state);
            },
        )
        .await;
        let result = match result {
            Ok((data, hash)) => {
                if let Some(reason) = settings_changed(state, config) {
                    Err(Failure::Stop(reason))
                } else {
                    // Prevent a newly downloaded replay from getting sent back
                    // by the recent-file uploader on the next match or restart.
                    let lock = super::content_lock(state, &hash);
                    let claim = lock.lock_owned().await;
                    if let Some(reason) = settings_changed(state, config) {
                        Err(Failure::Stop(reason))
                    } else if let Err(reason) =
                        save_replay(folder, &name, &path, existing, &data).await
                    {
                        Err(Failure::Stop(reason))
                    } else {
                        let modified = super::replay_file_details(&folder.join(&name))
                            .await
                            .map(|d| d.1);
                        if super::store_verified_replay(
                            state,
                            claim,
                            &name,
                            hash,
                            Some(id),
                            data.len() as u64,
                            modified,
                        )
                        .await
                        .is_err()
                        {
                            progress.last_error="Downloaded file saved, but its upload record could not be updated.".into();
                        }
                        Ok(())
                    }
                }
            }
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                progress.saved += 1;
                if progress.saved.is_multiple_of(10) && settings_changed(state, config).is_none() {
                    crate::replay_metadata::start_metadata_scan(
                        state.clone(),
                        config.replays_folder.clone(),
                    );
                }
            }
            Err(Failure::File(reason)) => {
                progress.failed += 1;
                progress.last_error = format!("{}: {reason}", id);
                progress.remaining.push(id.clone());
            }
            Err(error) => {
                progress.message = match error {
                    Failure::Limited(s) => {
                        progress.retry_at =
                            Instant::now().checked_add(Duration::from_secs(s.min(86400)));
                        format!("Ballchasing rate or daily limit (429). Retry after {s} seconds.")
                    }
                    Failure::Stop(reason) => reason,
                    Failure::File(_) => unreachable!(),
                };
                progress.remaining.extend_from_slice(&ids[index..]);
                return;
            }
        }
        progress.publish(state);
    }
    progress.message = if progress.failed == 0 {
        "Downloads complete.".into()
    } else {
        "Finished with errors.".into()
    };
}

fn reserve_request(state: &AppState) -> Duration {
    let mut requests = state
        .replays
        .download_requests
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let hour = Duration::from_secs(3600);
    while requests
        .front()
        .is_some_and(|t| now.duration_since(*t) >= hour)
    {
        requests.pop_front();
    }
    if requests.len() >= 200 {
        return hour.saturating_sub(now.duration_since(requests[0]));
    }
    if let Some(t) = requests.back() {
        let wait = Duration::from_millis(1100).saturating_sub(now.duration_since(*t));
        if !wait.is_zero() {
            return wait;
        }
    }
    requests.push_back(now);
    Duration::ZERO
}

#[derive(Debug, PartialEq)]
enum LocalReplay {
    Missing,
    Valid,
    Invalid([u8; 32]),
}

// Only a readable, unchanged, malformed recording is eligible for quarantine.
// A read failure or a failed worker must leave the existing file alone.
async fn inspect_local_replay(path: &Path) -> Result<LocalReplay, String> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        match path.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LocalReplay::Missing);
            }
            Ok(metadata) if metadata.is_file() => {}
            _ => return Err("Cannot inspect local replay. Check the destination folder.".into()),
        }
        let data = crate::replay_metadata::read_replay_for_validation(&path)?;
        if crate::replay_metadata::validate_replay_bytes_strict(&data).is_ok() {
            Ok(LocalReplay::Valid)
        } else {
            Ok(LocalReplay::Invalid(Sha256::digest(data).into()))
        }
    })
    .await
    .map_err(|_| "Local replay validation failed.".to_string())?
}

async fn save_replay(
    folder: &Path,
    name: &str,
    path: &Path,
    existing: LocalReplay,
    data: &[u8],
) -> Result<(), String> {
    if matches!(existing, LocalReplay::Invalid(_)) {
        if inspect_local_replay(path).await? != existing {
            return Err("Local replay changed while downloading. Refresh the library.".into());
        }
        quarantine_invalid_replay(path)
            .await
            .map_err(|e| format!("Could not preserve invalid replay: {e}"))?;
    }
    write_downloaded_replay(folder, name, data)
        .await
        .map_err(|e| format!("Cannot save replay: {e}"))?;
    Ok(())
}

async fn quarantine_invalid_replay(path: &Path) -> Result<PathBuf, String> {
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("invalid.replay");
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let timestamp = crate::stats_api::now_ms();
    for attempt in 0..100_u8 {
        let suffix = if attempt == 0 {
            format!("{file_name}.invalid-{timestamp}")
        } else {
            format!("{file_name}.invalid-{timestamp}-{attempt}")
        };
        let quarantine_path = parent.join(suffix);
        if tokio::fs::metadata(&quarantine_path).await.is_ok() {
            continue;
        }
        tokio::fs::rename(path, &quarantine_path)
            .await
            .map_err(|error| error.to_string())?;
        return Ok(quarantine_path);
    }
    Err("Could not allocate a unique quarantine filename.".to_string())
}

async fn write_downloaded_replay(
    replays_dir: &Path,
    target_filename: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    let target = replays_dir.join(target_filename);
    let folder = replays_dir.to_owned();
    let temp = tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(folder))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let (file, path) = temp.into_parts();
    let mut file = tokio::fs::File::from_std(file);
    file.write_all(bytes).await.map_err(|e| e.to_string())?;
    file.flush().await.map_err(|e| e.to_string())?;
    file.sync_all().await.map_err(|e| e.to_string())?;
    drop(file);
    tokio::task::spawn_blocking(move || {
        path.persist_noclobber(&target)
            .map_err(|e| e.error.to_string())?;
        Ok(target)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn download_ids_accept_links_and_deduplicate_in_order() {
        let a = "38d82a9c-4f81-7b27-c174-09ac772861f4";
        let b = "969c37e6-f5c7-41bf-a0c0-21922df74469";
        let input = format!(
            "https://ballchasing.com/replay/{a}?x=1, {b}\n{};",
            a.replace('-', "").to_uppercase()
        );
        assert_eq!(parse_ids(&input).unwrap(), [a, b]);
        assert!(parse_ids(&format!("{a},bad")).is_err());
        assert!(parse_ids(&format!("https://example.org/replay/{b}")).is_err());
        assert!(parse_ids(&format!("{a}ZZ")).is_err());
    }

    async fn server(responses: Vec<(u16, Vec<u8>)>) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/replays", listener.local_addr().unwrap());
        let worker = tokio::spawn(async move {
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut header = Vec::new();
                while !header.ends_with(b"\r\n\r\n") {
                    header.push(stream.read_u8().await.unwrap());
                    assert!(header.len() < 16384);
                }
                let text = String::from_utf8(header).unwrap().to_ascii_lowercase();
                assert!(text.starts_with("get /api/replays/") && text.contains("/file http/1.1"));
                assert!(text.contains("authorization: test-key\r\n"));
                stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nRetry-After: 234\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).await.unwrap();
                stream.write_all(&body).await.unwrap();
            }
        });
        (base, worker)
    }

    fn test_config(state: &AppState, folder: &Path) -> Arc<crate::state::Config> {
        let config = Arc::new(crate::state::Config {
            replays_folder: folder.display().to_string(),
            ballchasing_api_key: "test-key".into(),
            ..Default::default()
        });
        state.system.config.store(config.clone());
        config
    }

    #[tokio::test]
    async fn download_batch_skips_valid_files_and_preserves_remaining_on_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let config = test_config(&state, dir.path());
        let valid = super::super::valid_replay_bytes();
        let ids: Vec<String> = (1..=5)
            .map(|n| format_uuid_with_dashes(&format!("{n:032x}")).unwrap())
            .collect();
        let path = |index: usize| dir.path().join(format!("{}.replay", ids[index]));
        fs::write(path(0), &valid).unwrap();
        let (base, worker) = server(vec![(404, vec![]), (200, valid.clone()), (429, vec![])]).await;
        let mut progress = DownloadProgress {
            total: ids.len(),
            ..Default::default()
        };
        run_batch(&state, &config, &base, &ids, &mut progress).await;
        assert_eq!(
            (progress.saved, progress.skipped, progress.failed),
            (1, 1, 1)
        );
        assert!(progress.last_error.contains("404"));
        assert_eq!(
            progress.remaining,
            [ids[1].clone(), ids[3].clone(), ids[4].clone()]
        );
        assert!(
            progress
                .retry_at
                .unwrap()
                .saturating_duration_since(Instant::now())
                .as_secs()
                >= 230
        );
        assert_eq!(fs::read(path(2)).unwrap(), valid);
        let file = super::super::ReplayFile {
            filename: format!("{}.replay", ids[2]),
            path: path(2),
        };
        assert!(super::super::replay_is_known_unchanged(&state, &file).await);
        assert!(!path(1).exists() && !path(3).exists() && !path(4).exists());
        worker.await.unwrap();
    }

    #[tokio::test]
    async fn download_batch_rejects_bad_body_and_does_not_replace_local_file() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let config = test_config(&state, dir.path());
        let id = "969c37e6-f5c7-41bf-a0c0-21922df74469";
        let path = dir.path().join(format!("{id}.replay"));
        fs::write(&path, b"original").unwrap();
        let (base, worker) = server(vec![(200, b"not a replay".to_vec())]).await;
        let mut progress = DownloadProgress::default();
        run_batch(&state, &config, &base, &[id.into()], &mut progress).await;
        assert_eq!(progress.failed, 1);
        assert_eq!(fs::read(&path).unwrap(), b"original");
        worker.await.unwrap();
        assert!(
            write_downloaded_replay(dir.path(), &format!("{id}.replay"), b"other")
                .await
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), b"original");
    }

    #[tokio::test]
    async fn download_stop_and_account_change_prevent_next_request() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new();
        let config = test_config(&state, dir.path());
        let ids = vec!["969c37e6-f5c7-41bf-a0c0-21922df74469".to_string()];
        for stop in [true, false] {
            if !stop {
                state
                    .system
                    .config
                    .store(Arc::new(crate::state::Config::default()));
            }
            state.replays.download_stop.store(stop, Ordering::SeqCst);
            let mut p = DownloadProgress::default();
            run_batch(&state, &config, "http://127.0.0.1:1", &ids, &mut p).await;
            assert_eq!(p.remaining, ids);
            assert!(state.replays.download_requests.lock().unwrap().is_empty());
        }
        assert!(reserve_request(&state).is_zero());
        assert!(!reserve_request(&state).is_zero());
        *state.replays.download_requests.lock().unwrap() = vec![Instant::now(); 200].into();
        assert!(reserve_request(&state) > Duration::from_secs(3590));
    }
    #[test]
    fn test_format_uuid_with_dashes() {
        assert_eq!(
            format_uuid_with_dashes("38D82A9C4F817B27C17409AC772861F4"),
            Some("38d82a9c-4f81-7b27-c174-09ac772861f4".to_string())
        );
        assert_eq!(
            format_uuid_with_dashes("38d82a9c-4f81-7b27-c174-09ac772861f4"),
            Some("38d82a9c-4f81-7b27-c174-09ac772861f4".to_string())
        );
        assert_eq!(
            format_uuid_with_dashes("38D82A9C-4F81-7B27-C174-09AC772861F4"),
            Some("38d82a9c-4f81-7b27-c174-09ac772861f4".to_string())
        );
        assert_eq!(format_uuid_with_dashes("invalid-uuid"), None);
        assert_eq!(
            format_uuid_with_dashes("38D82A9C4F817B27C17409AC772861F"),
            None
        );
    }

    #[tokio::test]
    async fn changed_or_unreadable_destination_is_never_quarantined() {
        let root = tempfile::tempdir().unwrap();
        let name = "test.replay";
        let path = root.path().join(name);
        assert_eq!(
            inspect_local_replay(&path).await.unwrap(),
            LocalReplay::Missing
        );
        fs::create_dir(&path).unwrap();
        assert!(inspect_local_replay(&path).await.is_err());
        fs::remove_dir(&path).unwrap();
        fs::write(&path, b"incomplete").unwrap();
        let existing = inspect_local_replay(&path).await.unwrap();
        fs::write(&path, b"still recording").unwrap();
        assert!(
            save_replay(root.path(), name, &path, existing, b"remote")
                .await
                .is_err()
        );
        assert_eq!(fs::read(path).unwrap(), b"still recording");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn invalid_existing_download_is_quarantined_before_atomic_replace() {
        let temp_dir = tempfile::tempdir().unwrap();
        let root = temp_dir.path();
        let target_name = "match.replay";
        let target = root.join(target_name);
        fs::write(&target, b"truncated").unwrap();
        assert!(crate::replay_metadata::validate_replay_file_strict(&target).is_err());

        let quarantined = quarantine_invalid_replay(&target).await.unwrap();
        let valid = super::super::valid_replay_bytes();
        assert!(crate::replay_metadata::validate_replay_bytes_strict(&valid).is_ok());
        write_downloaded_replay(root, target_name, &valid)
            .await
            .unwrap();

        assert_eq!(fs::read(&quarantined).unwrap(), b"truncated");
        assert!(crate::replay_metadata::validate_replay_file_strict(&target).is_ok());
        assert!(
            fs::read_dir(root)
                .unwrap()
                .flatten()
                .all(|entry| !entry.file_name().to_string_lossy().contains(".download-"))
        );
    }

    #[tokio::test]
    #[ignore = "requires explicit opt-in and a configured Ballchasing account"]
    async fn download_one_own_replay() {
        let config_file = std::env::var_os("RL_TEST_BALLCHASING_CONFIG")
            .expect("Set the test configuration path");
        let config = std::fs::read_to_string(config_file)
            .ok()
            .and_then(|s| s.parse::<toml::Value>().ok())
            .expect("Cannot read test configuration");
        let key = config
            .get("ballchasing_api_key")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .trim();
        assert!(!key.is_empty(), "No key configured");
        let state = AppState::new();
        let client = &state.system.ballchasing_client;
        let list = client
            .get(format!("{API}?uploader=me&count=1"))
            .header("Authorization", key)
            .send()
            .await
            .map_err(network_failure)
            .unwrap();
        assert!(list.status().is_success(), "List HTTP {}", list.status());
        let json: serde_json::Value =
            serde_json::from_slice(&list.bytes().await.map_err(network_failure).unwrap())
                .expect("No list");
        let id = format_uuid_with_dashes(json["list"][0]["id"].as_str().expect("No replay found"))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let (data, _) = fetch(client, API, key, &id, |_, _| {}).await.unwrap();
        let path = write_downloaded_replay(dir.path(), "test.replay", &data)
            .await
            .unwrap();
        crate::replay_metadata::validate_replay_file_strict(&path).unwrap();
        eprintln!(
            "Validated {} bytes in {:.2}s",
            data.len(),
            start.elapsed().as_secs_f32()
        );
    }
}
