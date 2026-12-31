use crate::state::{AppState, ReplayUploadProgress};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

mod cloud_sync;
mod download;

pub use cloud_sync::{maybe_start_initial_replay_cache_sync, start_sync_replays_task};
pub use download::{DownloadProgress, format_uuid_with_dashes, start_download_replay_task};

const BULK_UPLOAD_DELAY_SECS: u64 = 30;
const AUTO_UPLOAD_MAX_AGE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
struct ReplayFile {
    filename: String,
    path: PathBuf,
}

fn content_lock(state: &AppState, hash: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut coordinator = state
        .replays
        .upload_coordinator
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    coordinator
        .content_locks
        .retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = coordinator
        .content_locks
        .get(hash)
        .and_then(std::sync::Weak::upgrade)
    {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    coordinator
        .content_locks
        .insert(hash.to_owned(), Arc::downgrade(&lock));
    lock
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadStatus {
    Uploaded,
    Duplicate,
    InvalidApiKey,
    RateLimited,
    Failed(u16),
}

enum BulkReplayOutcome {
    Continue,
    Stop(String),
}

impl UploadStatus {
    fn from_status_code(status_code: u16) -> Self {
        match status_code {
            201 => Self::Uploaded,
            409 => Self::Duplicate,
            401 | 403 => Self::InvalidApiKey,
            429 => Self::RateLimited,
            other => Self::Failed(other),
        }
    }

    fn is_cached_success(self) -> bool {
        matches!(self, Self::Uploaded | Self::Duplicate)
    }
}

/// Verifies a Ballchasing.com API token by making a GET request to the validation endpoint.
pub async fn verify_token(client: &wreq::Client, api_key: &str) -> Result<(), String> {
    let response = client
        .get("https://ballchasing.com/api/")
        .header("Authorization", api_key)
        .send()
        .await
        .map_err(|e| format!("Request failed: {e}"))?;

    let status = response.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("Token invalid (HTTP {})", status))
    }
}

/// Helper function to spawn the asynchronous replay uploader trigger.
pub fn trigger_replay_upload(state: Arc<AppState>, startup_scan: bool) {
    let Ok(operation_guard) = state.replays.maintenance_gate.clone().try_read_owned() else {
        return;
    };
    // Kept inline: must clear auto_upload_running and surface status on error.
    tokio::spawn(async move {
        let _operation_guard = operation_guard;
        if state
            .replays
            .auto_upload_running
            .swap(true, Ordering::SeqCst)
        {
            return;
        }
        let state_clone = state.clone();
        let res = run_replay_upload(state, startup_scan).await;
        state_clone
            .replays
            .auto_upload_running
            .store(false, Ordering::SeqCst);
        if let Err(e) = res {
            log::error!("Replay uploader execution error: {}", e);
            set_status(&state_clone, &format!("Error: Upload trigger failed ({e})"));
        }
    });
}

/// Uploads recent uncached replays. Older files require the explicit bulk uploader.
/// Startup scans stay quiet when the configured folder is unavailable.
async fn run_replay_upload(state: Arc<AppState>, startup_scan: bool) -> Result<(), String> {
    let config = state.system.config.load();
    let folder_str = config.replays_folder.trim();
    if folder_str.is_empty() {
        return Ok(());
    }

    let replays_dir = PathBuf::from(folder_str);
    if !tokio::fs::metadata(&replays_dir)
        .await
        .is_ok_and(|m| m.is_dir())
    {
        if !startup_scan && config.ballchasing_enabled {
            set_status(&state, "Error: Replays folder does not exist");
        }
        return Ok(());
    }

    let found_files =
        match automatic_replay_files_in_dir(&replays_dir, std::time::SystemTime::now()).await {
            Ok(files) => files,
            Err(error) => {
                log::error!("Failed to scan replays directory: {error}");
                return Ok(());
            }
        };

    let policy = UploadPolicy {
        config: &config,
        mode: UploadMode::Automatic,
    };
    if startup_scan {
        // Startup mode: only upload files that were modified in the last 15 minutes and are not in cache.
        // We do NOT assume older files are on ballchasing, allowing the user to upload or sync them later.
        let now = std::time::SystemTime::now();
        if config.ballchasing_enabled && !config.ballchasing_api_key.trim().is_empty() {
            for replay in found_files {
                policy.check(&state)?;
                if replay_is_known_unchanged(&state, &replay).await {
                    continue;
                }
                if let Ok(metadata) = tokio::fs::metadata(&replay.path).await
                    && let Ok(modified) = metadata.modified()
                    && let Ok(elapsed) = now.duration_since(modified)
                    && elapsed < AUTO_UPLOAD_MAX_AGE
                {
                    set_status(
                        &state,
                        &format!("Checking recent file: {}", replay.filename),
                    );
                    if !wait_for_file_stability(&replay.path).await {
                        continue;
                    }
                    set_status(&state, &format!("Uploading recent {}...", replay.filename));
                    let Ok(file_bytes) = tokio::fs::read(&replay.path).await else {
                        continue;
                    };
                    match upload_file_to(
                        &state,
                        policy,
                        UPLOAD_ENDPOINT,
                        &replay.filename,
                        file_bytes,
                        replay_file_details(&replay.path)
                            .await
                            .map(|details| details.1),
                    )
                    .await
                    {
                        Ok(status_code) if status_code.is_cached_success() => {
                            set_status(
                                &state,
                                &format!("Success: Uploaded recent {}", replay.filename),
                            );
                        }
                        Ok(status_code) => set_status(
                            &state,
                            &format!("Error: Recent replay upload failed: {status_code:?}"),
                        ),
                        Err(error) => set_status(&state, &format!("Error: {error}")),
                    }
                }
            }
        }
        return Ok(());
    }

    // Post-match mode uses the same recent-file window as startup.
    if !config.ballchasing_enabled {
        return Ok(());
    }

    if config.ballchasing_api_key.trim().is_empty() {
        set_status(&state, "Error: API key is empty");
        return Ok(());
    }

    for replay in found_files {
        policy.check(&state)?;
        if replay_is_known_unchanged(&state, &replay).await {
            continue;
        }

        set_status(
            &state,
            &format!("Checking file stability: {}", replay.filename),
        );

        if !wait_for_file_stability(&replay.path).await {
            set_status(
                &state,
                &format!("Upload skipped (unstable file): {}", replay.filename),
            );
            continue;
        }

        set_status(&state, &format!("Uploading {}...", replay.filename));

        let Ok(file_bytes) = tokio::fs::read(&replay.path).await else {
            set_status(
                &state,
                &format!("Error: Could not read {}", replay.filename),
            );
            continue;
        };

        match upload_file_to(
            &state,
            policy,
            UPLOAD_ENDPOINT,
            &replay.filename,
            file_bytes,
            replay_file_details(&replay.path)
                .await
                .map(|details| details.1),
        )
        .await
        {
            Ok(status_code) => match status_code {
                UploadStatus::Uploaded | UploadStatus::Duplicate => {
                    let success_msg = if status_code == UploadStatus::Uploaded {
                        format!("Success: Uploaded {}", replay.filename)
                    } else {
                        format!(
                            "Success: Replay already on ballchasing ({})",
                            replay.filename
                        )
                    };
                    set_status(&state, &success_msg);
                }
                UploadStatus::InvalidApiKey => {
                    set_status(&state, "Error: Invalid API key (401/403)");
                    break;
                }
                UploadStatus::RateLimited => {
                    set_status(&state, "Error: Rate limit hit (429)");
                    break;
                }
                UploadStatus::Failed(status_code) => {
                    set_status(
                        &state,
                        &format!("Error: Upload failed with status {}", status_code),
                    );
                }
            },
            Err(err) => {
                set_status(&state, &format!("Error: {}", err));
            }
        }
    }

    Ok(())
}

async fn replay_files_in_dir(replays_dir: &Path) -> Result<Vec<ReplayFile>, std::io::Error> {
    let mut files = Vec::new();
    let mut entries = tokio::fs::read_dir(replays_dir).await?;
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if let Ok(file_type) = entry.file_type().await
            && file_type.is_file()
            && path.extension().and_then(|s| s.to_str()) == Some("replay")
            && let Some(filename) = path.file_name().and_then(|s| s.to_str())
        {
            files.push(ReplayFile {
                filename: filename.to_string(),
                path,
            });
        }
    }
    Ok(files)
}

async fn automatic_replay_files_in_dir(
    replays_dir: &Path,
    now: std::time::SystemTime,
) -> Result<Vec<ReplayFile>, std::io::Error> {
    let mut recent = Vec::new();
    for replay in replay_files_in_dir(replays_dir).await? {
        if let Ok(metadata) = tokio::fs::metadata(&replay.path).await
            && let Ok(modified) = metadata.modified()
            && let Ok(age) = now.duration_since(modified)
            && age < AUTO_UPLOAD_MAX_AGE
        {
            recent.push(replay);
        }
    }
    Ok(recent)
}

async fn pending_replay_files(
    state: &Arc<AppState>,
    replays_dir: &Path,
) -> Result<Vec<ReplayFile>, std::io::Error> {
    let mut pending = Vec::new();
    for replay in replay_files_in_dir(replays_dir).await? {
        if !replay_is_known_unchanged(state, &replay).await {
            pending.push(replay);
        }
    }
    Ok(pending)
}

const UPLOAD_ENDPOINT: &str = "https://ballchasing.com/api/v2/upload";
const SETTINGS_CHANGED: &str = "Upload stopped because replay settings changed.";

#[derive(Clone, Copy)]
enum UploadMode {
    Automatic,
    Bulk,
}

#[derive(Clone, Copy)]
struct UploadPolicy<'a> {
    config: &'a crate::state::Config,
    mode: UploadMode,
}

impl UploadPolicy<'_> {
    fn check(&self, state: &AppState) -> Result<(), String> {
        let current = state.system.config.load();
        if (matches!(self.mode, UploadMode::Automatic) && !current.ballchasing_enabled)
            || current.ballchasing_api_key.trim().is_empty()
            || current.ballchasing_api_key.trim() != self.config.ballchasing_api_key.trim()
            || current.ballchasing_visibility != self.config.ballchasing_visibility
            || current.replays_folder.trim() != self.config.replays_folder.trim()
        {
            return Err(SETTINGS_CHANGED.into());
        }
        Ok(())
    }
}

async fn validate_and_hash(data: Vec<u8>) -> Result<(Vec<u8>, String), String> {
    tokio::task::spawn_blocking(move || {
        crate::replay_metadata::validate_replay_bytes_strict(&data)?;
        let hash = format!("{:x}", Sha256::digest(&data));
        Ok((data, hash))
    })
    .await
    .map_err(|e| e.to_string())?
}

async fn upload_file_to(
    state: &Arc<AppState>,
    policy: UploadPolicy<'_>,
    endpoint: &str,
    filename: &str,
    file_bytes: Vec<u8>,
    modified_unix_ms: Option<i64>,
) -> Result<UploadStatus, String> {
    let (file_bytes, content_hash) = validate_and_hash(file_bytes)
        .await
        .map_err(|error| format!("Replay failed validation and was not uploaded: {error}"))?;

    let file_size = file_bytes.len() as u64;
    // Acquire ownership before checking persistence, and hold it until publication.
    // A cancelled owner releases this guard; waiters then recheck the ledger.
    let lock = content_lock(state, &content_hash);
    let claim = lock.lock_owned().await;
    let part = wreq::multipart::Part::bytes(file_bytes)
        .file_name(filename.to_string())
        .mime_str("application/octet-stream")
        .map_err(|e| format!("Failed to create multipart part: {e}"))?;
    let query_state = state.clone();
    let hash = content_hash.clone();
    let content_already_uploaded = tokio::task::spawn_blocking(move || {
        let guard = query_state
            .replays
            .ledger_conn
            .lock()
            .map_err(|error| format!("Replay upload ledger lock failed: {error}"))?;
        let conn = guard
            .as_ref()
            .ok_or_else(|| "Replay upload ledger is unavailable".to_string())?;
        crate::replay_ledger::contains_content_hash(conn, &hash)
            .map_err(|error| format!("Could not query replay upload ledger: {error}"))
    })
    .await
    .map_err(|e| e.to_string())??;
    if content_already_uploaded {
        store_verified_replay(
            state,
            claim,
            filename,
            content_hash,
            None,
            file_size,
            modified_unix_ms,
        )
        .await?;
        return Ok(UploadStatus::Duplicate);
    }

    let form = wreq::multipart::Form::new().part("file", part);
    // Stability checks and the content claim can both wait. Never send a
    // queued file under stale settings or silently switch it to another account.
    policy.check(state)?;
    let client = &state.system.ballchasing_client;
    let api_key = policy.config.ballchasing_api_key.trim();
    let visibility = &policy.config.ballchasing_visibility;
    let url = format!("{endpoint}?visibility={visibility}");

    let response_result = client
        .post(&url)
        .header("Authorization", api_key)
        .multipart(form)
        .send()
        .await;
    let response = response_result.map_err(|e| format!("Network request failed: {e}"))?;
    let status_code = response.status().as_u16();
    if UploadStatus::from_status_code(status_code).is_cached_success() {
        store_verified_replay(
            state,
            claim,
            filename,
            content_hash,
            None,
            file_size,
            modified_unix_ms,
        )
        .await?;
    }
    Ok(UploadStatus::from_status_code(status_code))
}

/// Helper to set AppState's ballchasing status in a thread-safe manner.
fn set_status(state: &AppState, status: &str) {
    if let Ok(mut status_lock) = state.replays.ballchasing_status.lock() {
        *status_lock = status.to_string();
    }
    state.request_ui_repaint();
}

/// Waits for three consecutive stable size/mtime samples before enqueueing a replay.
async fn wait_for_file_stability(path: &Path) -> bool {
    let Some(mut previous) = replay_file_signature(path).await else {
        return false;
    };
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut stable_samples = 0;
    for _ in 0..8 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let Some(current) = replay_file_signature(path).await else {
            return false;
        };
        if current == previous && current.0 > 0 {
            stable_samples += 1;
            if stable_samples >= 3 {
                return true;
            }
        } else {
            stable_samples = 0;
        }
        previous = current;
    }
    false
}

async fn replay_file_signature(path: &Path) -> Option<(u64, Option<std::time::SystemTime>)> {
    let metadata = tokio::fs::metadata(path).await.ok()?;
    Some((metadata.len(), metadata.modified().ok()))
}

async fn replay_file_details(path: &Path) -> Option<(u64, i64)> {
    let metadata = tokio::fs::metadata(path).await.ok()?;
    let modified = metadata.modified().ok()?;
    let modified_unix_ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))?;
    Some((metadata.len(), modified_unix_ms))
}

async fn replay_is_known_unchanged(state: &Arc<AppState>, replay: &ReplayFile) -> bool {
    let Some((file_size, modified_unix_ms)) = replay_file_details(&replay.path).await else {
        return false;
    };
    let state = state.clone();
    let filename = replay.filename.clone();
    tokio::task::spawn_blocking(move || {
        let guard = state
            .replays
            .ledger_conn
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let Some(conn) = guard.as_ref() else {
            return false;
        };
        crate::replay_ledger::matches_uploaded_file(conn, &filename, file_size, modified_unix_ms)
            .unwrap_or_else(|error| {
                log::error!("Failed to query replay upload ledger: {error}");
                false
            })
    })
    .await
    .unwrap_or(false)
}

pub fn start_bulk_upload_task(state: Arc<AppState>) {
    let Ok(operation_guard) = state.replays.maintenance_gate.clone().try_read_owned() else {
        return;
    };
    if state.replays.upload_running.swap(true, Ordering::SeqCst) {
        set_status(&state, "Bulk upload already running");
        return;
    }

    state.replays.upload_paused.store(false, Ordering::SeqCst);
    state
        .replays
        .upload_stop_requested
        .store(false, Ordering::SeqCst);
    state
        .replays
        .upload_progress
        .store(Arc::new(ReplayUploadProgress {
            running: true,
            ..Default::default()
        }));

    // Bulk upload has its own finish/status calls inside the error path, so we use a
    // slightly customised inline spawn rather than spawn_task.
    tokio::spawn(async move {
        let _operation_guard = operation_guard;
        let state_clone = state.clone();
        if let Err(e) = run_bulk_upload(state).await {
            log::error!("Bulk upload execution error: {}", e);
            set_status(&state_clone, &format!("Error: Bulk upload failed ({e})"));
            finish_bulk_upload(&state_clone, &format!("Execution error: {e}"));
        }
    });
}

async fn run_bulk_upload(state: Arc<AppState>) -> Result<(), String> {
    let config = state.system.config.load();
    let folder_str = config.replays_folder.trim();
    if folder_str.is_empty() {
        set_status(&state, "Error: Replays folder unconfigured");
        finish_bulk_upload(&state, "Replays folder unconfigured");
        return Ok(());
    }

    let replays_dir = PathBuf::from(folder_str);
    if !tokio::fs::metadata(&replays_dir)
        .await
        .is_ok_and(|m| m.is_dir())
    {
        set_status(&state, "Error: Replays folder does not exist");
        finish_bulk_upload(&state, "Replays folder does not exist");
        return Ok(());
    }

    if config.ballchasing_api_key.trim().is_empty() {
        set_status(&state, "Error: API key is empty");
        finish_bulk_upload(&state, "API key is empty");
        return Ok(());
    }

    let policy = UploadPolicy {
        config: &config,
        mode: UploadMode::Bulk,
    };

    let Ok(to_upload) = pending_replay_files(&state, &replays_dir).await else {
        set_status(&state, "Error: Could not read directory");
        finish_bulk_upload(&state, "Could not read directory");
        return Ok(());
    };

    if to_upload.is_empty() {
        set_status(&state, "Success: All local replays already uploaded!");
        state.replays.upload_running.store(false, Ordering::SeqCst);
        state
            .replays
            .upload_progress
            .store(Arc::new(ReplayUploadProgress {
                running: false,
                recent_events: vec!["All local replays already uploaded".to_string()],
                ..Default::default()
            }));
        return Ok(());
    }

    let total = to_upload.len();
    update_upload_progress(&state, |progress| {
        progress.running = true;
        progress.total = total;
        progress.recent_events.clear();
        progress
            .recent_events
            .push(format!("Bulk upload queued {total} files"));
    });
    set_status(
        &state,
        &format!("Bulk upload started: 0/{} uploaded", total),
    );

    let mut aborted_reason: Option<String> = None;
    for (index, replay) in to_upload.into_iter().enumerate() {
        if state.replays.upload_stop_requested.load(Ordering::SeqCst) {
            set_status(&state, "Bulk upload stopped by user");
            push_upload_event(&state, "Stopped by user".to_string());
            break;
        }

        wait_while_paused(&state).await;
        if state.replays.upload_stop_requested.load(Ordering::SeqCst) {
            set_status(&state, "Bulk upload stopped by user");
            push_upload_event(&state, "Stopped by user".to_string());
            break;
        }

        if let Err(reason) = policy.check(&state) {
            aborted_reason = Some(reason);
            break;
        }

        if let BulkReplayOutcome::Stop(reason) =
            upload_bulk_replay(&state, replay, policy, index, total).await
        {
            aborted_reason = Some(reason);
            break;
        }

        // Delay to respect rate limits.
        if index + 1 < total
            && let Some(reason) = wait_between_bulk_uploads(&state, index, total).await
        {
            aborted_reason = Some(reason);
            break;
        }
    }

    let progress = state.replays.upload_progress.load();
    let stopped = state.replays.upload_stop_requested.load(Ordering::SeqCst);
    if stopped {
        set_status(&state, "Bulk upload stopped by user");
    } else if let Some(reason) = &aborted_reason {
        set_status(&state, &format!("Error: Bulk upload stopped ({reason})"));
    } else {
        set_status(
            &state,
            &format!(
                "{}: Bulk upload finished. {} uploaded, {} skipped, {} failed.",
                if progress.failed == 0 {
                    "Success"
                } else {
                    "Partial failure"
                },
                progress.uploaded,
                progress.skipped,
                progress.failed
            ),
        );
    }
    state.replays.upload_running.store(false, Ordering::SeqCst);
    update_upload_progress(&state, |progress| {
        progress.running = false;
        progress.paused = false;
        progress.stop_requested = false;
        progress.current_file.clear();
        push_event(
            progress,
            if stopped {
                format!(
                    "Stopped: {} processed, {} uploaded, {} skipped, {} failed",
                    progress.processed, progress.uploaded, progress.skipped, progress.failed
                )
            } else if let Some(reason) = &aborted_reason {
                format!(
                    "Stopped: {reason}. {} processed, {} uploaded, {} skipped, {} failed",
                    progress.processed, progress.uploaded, progress.skipped, progress.failed
                )
            } else {
                format!(
                    "Finished: {} uploaded, {} skipped, {} failed",
                    progress.uploaded, progress.skipped, progress.failed
                )
            },
        );
    });
    Ok(())
}

async fn upload_bulk_replay(
    state: &Arc<AppState>,
    replay: ReplayFile,
    policy: UploadPolicy<'_>,
    index: usize,
    total: usize,
) -> BulkReplayOutcome {
    update_upload_progress(state, |progress| {
        progress.current_file = replay.filename.clone();
        progress.paused = false;
        progress.stop_requested = false;
    });
    set_status(
        state,
        &format!(
            "Bulk uploading {} ({}/{})",
            replay.filename,
            index + 1,
            total
        ),
    );

    if !wait_for_file_stability(&replay.path).await {
        set_status(
            state,
            &format!("Skipped {} (unstable file)", replay.filename),
        );
        update_upload_progress(state, |progress| {
            progress.processed += 1;
            progress.skipped += 1;
            push_event(
                progress,
                format!("Skipped {}: file was still changing", replay.filename),
            );
        });
        return BulkReplayOutcome::Continue;
    }

    let Ok(file_bytes) = tokio::fs::read(&replay.path).await else {
        set_status(
            state,
            &format!(
                "Error: Could not read {} ({}/{})",
                replay.filename,
                index + 1,
                total
            ),
        );
        update_upload_progress(state, |progress| {
            progress.processed += 1;
            progress.failed += 1;
            progress.last_error = format!("Could not read {}", replay.filename);
            push_event(
                progress,
                format!("Failed {}: could not read file", replay.filename),
            );
        });
        return BulkReplayOutcome::Continue;
    };

    match upload_file_to(
        state,
        policy,
        UPLOAD_ENDPOINT,
        &replay.filename,
        file_bytes,
        replay_file_details(&replay.path)
            .await
            .map(|details| details.1),
    )
    .await
    {
        Ok(status_code) => {
            handle_bulk_upload_status(state, &replay.filename, status_code, index, total)
        }
        Err(error) if policy.check(state).is_err() => BulkReplayOutcome::Stop(error),
        Err(error) => {
            set_status(
                state,
                &format!("Error uploading {}: {}", replay.filename, error),
            );
            update_upload_progress(state, |progress| {
                progress.processed += 1;
                progress.failed += 1;
                progress.last_error = format!("Error uploading {}: {error}", replay.filename);
                push_event(progress, format!("Failed {}: {error}", replay.filename));
            });
            BulkReplayOutcome::Continue
        }
    }
}

fn handle_bulk_upload_status(
    state: &Arc<AppState>,
    filename: &str,
    status_code: UploadStatus,
    index: usize,
    total: usize,
) -> BulkReplayOutcome {
    match status_code {
        UploadStatus::Uploaded | UploadStatus::Duplicate => {
            let upload_status = status_code;
            let status_message = if upload_status == UploadStatus::Uploaded {
                format!("Uploaded {} ({}/{})", filename, index + 1, total)
            } else {
                format!(
                    "Already on ballchasing {} ({}/{})",
                    filename,
                    index + 1,
                    total
                )
            };
            set_status(state, &status_message);
            update_upload_progress(state, |progress| {
                progress.processed += 1;
                if upload_status == UploadStatus::Uploaded {
                    progress.uploaded += 1;
                    push_event(progress, format!("Uploaded {filename}"));
                } else {
                    progress.skipped += 1;
                    push_event(
                        progress,
                        format!("Skipped {filename}: already on ballchasing"),
                    );
                }
            });
            BulkReplayOutcome::Continue
        }
        UploadStatus::InvalidApiKey => {
            set_status(state, "Error: Invalid API key during bulk upload");
            update_upload_progress(state, |progress| {
                progress.processed += 1;
                progress.failed += 1;
                progress.last_error = "Invalid API key during bulk upload".to_string();
                push_event(progress, "Stopped: invalid API key".to_string());
            });
            BulkReplayOutcome::Stop("Invalid API key".to_string())
        }
        UploadStatus::RateLimited => {
            set_status(state, "Error: Rate limit hit during bulk upload");
            update_upload_progress(state, |progress| {
                progress.processed += 1;
                progress.failed += 1;
                progress.last_error = "Rate limit hit during bulk upload".to_string();
                push_event(progress, "Stopped: Ballchasing rate limit hit".to_string());
            });
            BulkReplayOutcome::Stop("Rate limit hit".to_string())
        }
        UploadStatus::Failed(status_code) => {
            set_status(
                state,
                &format!("Error: Failed status {} on {}", status_code, filename),
            );
            update_upload_progress(state, |progress| {
                progress.processed += 1;
                progress.failed += 1;
                progress.last_error =
                    format!("Ballchasing returned HTTP {status_code} for {filename}");
                push_event(progress, format!("Failed {filename}: HTTP {status_code}"));
            });
            BulkReplayOutcome::Continue
        }
    }
}

async fn wait_between_bulk_uploads(state: &AppState, index: usize, total: usize) -> Option<String> {
    for seconds in (1..=BULK_UPLOAD_DELAY_SECS).rev() {
        wait_while_paused(state).await;
        if state.replays.upload_stop_requested.load(Ordering::SeqCst) {
            set_status(state, "Bulk upload stopped by user");
            push_upload_event(state, "Stopped by user".to_string());
            return None;
        }
        if state
            .system
            .config
            .load()
            .ballchasing_api_key
            .trim()
            .is_empty()
        {
            return Some("API key cleared".to_string());
        }
        set_status(
            state,
            &format!(
                "Waiting {}s before next upload... ({}/{})",
                seconds,
                index + 1,
                total
            ),
        );
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    None
}

pub fn set_bulk_upload_paused(state: &AppState, paused: bool) {
    state.replays.upload_paused.store(paused, Ordering::SeqCst);
    update_upload_progress(state, |progress| {
        progress.paused = paused;
        push_event(
            progress,
            if paused {
                "Paused by user".to_string()
            } else {
                "Resumed by user".to_string()
            },
        );
    });
    set_status(
        state,
        if paused {
            "Bulk upload paused"
        } else {
            "Bulk upload resumed"
        },
    );
}

pub fn stop_bulk_upload(state: &AppState) {
    state
        .replays
        .upload_stop_requested
        .store(true, Ordering::SeqCst);
    state.replays.upload_paused.store(false, Ordering::SeqCst);
    update_upload_progress(state, |progress| {
        progress.stop_requested = true;
        progress.paused = false;
        push_event(progress, "Stop requested".to_string());
    });
    set_status(state, "Stopping bulk upload...");
}

async fn wait_while_paused(state: &AppState) {
    while state.replays.upload_paused.load(Ordering::SeqCst)
        && !state.replays.upload_stop_requested.load(Ordering::SeqCst)
    {
        update_upload_progress(state, |progress| {
            progress.paused = true;
        });
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    update_upload_progress(state, |progress| {
        progress.paused = false;
    });
}

fn finish_bulk_upload(state: &AppState, reason: &str) {
    state.replays.upload_running.store(false, Ordering::SeqCst);
    update_upload_progress(state, |progress| {
        progress.running = false;
        progress.paused = false;
        progress.current_file.clear();
        progress.last_error = reason.to_string();
        push_event(progress, format!("Stopped: {reason}"));
    });
}

fn push_upload_event(state: &AppState, event: String) {
    update_upload_progress(state, |progress| push_event(progress, event));
}

fn update_upload_progress(state: &AppState, update: impl FnOnce(&mut ReplayUploadProgress)) {
    let mut progress = (**state.replays.upload_progress.load()).clone();
    progress.paused = state.replays.upload_paused.load(Ordering::SeqCst);
    progress.stop_requested = state.replays.upload_stop_requested.load(Ordering::SeqCst);
    update(&mut progress);
    state.replays.upload_progress.store(Arc::new(progress));
    state.request_ui_repaint();
}

fn push_event(progress: &mut ReplayUploadProgress, event: String) {
    progress.recent_events.push(event);
    while progress.recent_events.len() > 12 {
        progress.recent_events.remove(0);
    }
}

// Move the content claim into the worker so cancellation during a write
// cannot release a waiting upload before SQLite commits.
async fn store_verified_replay(
    state: &Arc<AppState>,
    claim: tokio::sync::OwnedMutexGuard<()>,
    filename: &str,
    content_hash: String,
    remote_id: Option<&str>,
    file_size: u64,
    modified_unix_ms: Option<i64>,
) -> Result<(), String> {
    let filename = filename.to_owned();
    let remote_id = remote_id.map(str::to_owned);
    let state = state.clone();
    tokio::task::spawn_blocking(move || {
        let _claim = claim;
        record_verified_replay(
            &state,
            crate::replay_ledger::UploadedReplay {
                filename: &filename,
                content_hash: Some(&content_hash),
                remote_replay_id: remote_id.as_deref(),
                file_size: Some(file_size),
                modified_unix_ms,
                status: if remote_id.is_some() {
                    "remote"
                } else {
                    "uploaded"
                },
            },
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
fn record_verified_upload(
    state: &Arc<AppState>,
    filename: &str,
    content_hash: &str,
    file_size: u64,
    modified_unix_ms: Option<i64>,
) -> Result<(), String> {
    record_verified_replay(
        state,
        crate::replay_ledger::UploadedReplay {
            filename,
            content_hash: Some(content_hash),
            remote_replay_id: None,
            file_size: Some(file_size),
            modified_unix_ms,
            status: "uploaded",
        },
    )
}

fn record_verified_replay(
    state: &AppState,
    replay: crate::replay_ledger::UploadedReplay<'_>,
) -> Result<(), String> {
    let mut guard = state
        .replays
        .ledger_conn
        .lock()
        .map_err(|error| format!("Replay upload ledger lock failed: {error}"))?;
    let conn = guard
        .as_mut()
        .ok_or_else(|| "Replay upload ledger is unavailable".to_string())?;
    crate::replay_ledger::record_uploaded(conn, replay)
        .map_err(|error| format!("Could not update replay upload ledger: {error}"))?;
    refresh_upload_ledger_snapshot(state, conn);
    Ok(())
}

fn refresh_upload_ledger_snapshot(state: &AppState, conn: &rusqlite::Connection) {
    match crate::replay_ledger::filenames(conn) {
        Ok(filenames) => {
            state.replays.uploaded_replays.store(Arc::new(filenames));
        }
        Err(error) => log::error!("Failed to refresh replay upload ledger: {error}"),
    }
}

pub fn mark_replays_uploaded(
    state: &Arc<AppState>,
    filenames: &[String],
) -> Result<usize, crate::replay_ledger::ReplayLedgerError> {
    mark_replays_uploaded_if(state, filenames, || true)
}

fn mark_replays_uploaded_if(
    state: &Arc<AppState>,
    filenames: &[String],
    current: impl Fn() -> bool,
) -> Result<usize, crate::replay_ledger::ReplayLedgerError> {
    if filenames.is_empty() {
        return Ok(0);
    }
    let mut guard = state
        .replays
        .ledger_conn
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let Some(conn) = guard.as_mut() else {
        return Err(crate::replay_ledger::ReplayLedgerError::Io(
            std::io::Error::other("Replay upload ledger is unavailable"),
        ));
    };
    let added = crate::replay_ledger::record_remote_batch_if(conn, filenames, current)?;
    refresh_upload_ledger_snapshot(state, conn);
    Ok(added)
}

pub fn can_clear_upload_ledger(state: &AppState) -> bool {
    state.replays.maintenance_gate.try_write().is_ok()
}

pub fn start_clear_upload_ledger(state: Arc<AppState>) {
    let Ok(guard) = state.replays.maintenance_gate.clone().try_write_owned() else {
        state
            .replays
            .clear_status
            .store(Arc::new(crate::state::MaintenanceStatus::Failed(
                "Wait for uploads, downloads and sync to finish before clearing.".into(),
            )));
        return;
    };
    state
        .replays
        .clear_status
        .store(Arc::new(crate::state::MaintenanceStatus::Running));
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let result = match clear_upload_ledger(&state) {
            Ok(()) => crate::state::MaintenanceStatus::Success("Upload cache cleared.".into()),
            Err(error) => crate::state::MaintenanceStatus::Failed(error),
        };
        state.replays.clear_status.store(Arc::new(result));
    });
}

pub fn clear_upload_ledger(state: &AppState) -> Result<(), String> {
    let mut guard = state
        .replays
        .ledger_conn
        .lock()
        .map_err(|error| error.to_string())?;
    let conn = guard
        .as_mut()
        .ok_or_else(|| "Replay upload ledger is unavailable".to_string())?;
    crate::replay_ledger::clear(conn).map_err(|error| error.to_string())?;
    state.replays.uploaded_replays.store(Arc::new(Vec::new()));
    Ok(())
}

fn usize_to_u32_saturating(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
fn valid_replay_bytes() -> Vec<u8> {
    fn push_i32(bytes: &mut Vec<u8>, value: i32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    fn push_str(bytes: &mut Vec<u8>, value: &str) {
        push_i32(bytes, value.len() as i32 + 1);
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
    }

    let mut header = Vec::new();
    push_i32(&mut header, 868);
    push_i32(&mut header, 22);
    push_i32(&mut header, 10);
    push_str(&mut header, "TAGame.Replay");
    push_str(&mut header, "None");

    let mut replay = Vec::new();
    push_i32(&mut replay, header.len() as i32);
    replay.extend_from_slice(&boxcars::crc::calc_crc(&header).to_le_bytes());
    replay.extend_from_slice(&header);

    // Empty but structurally complete body: levels, keyframes, network
    // data, debug info, tick marks, packages, objects, names, class index,
    // and net cache.
    let body = vec![0_u8; 40];
    push_i32(&mut replay, body.len() as i32);
    replay.extend_from_slice(&boxcars::crc::calc_crc(&body).to_le_bytes());
    replay.extend_from_slice(&body);
    replay
}

#[cfg(test)]
mod tests {
    use super::*;

    fn configure_uploads(state: &AppState) {
        state.update_config(|config| {
            config.ballchasing_enabled = true;
            config.ballchasing_api_key = "test".into();
            config.ballchasing_visibility = "private".into();
        });
    }

    #[tokio::test]
    async fn queued_upload_rechecks_settings_after_content_wait() {
        let state = AppState::new();
        configure_uploads(&state);
        let original = state.system.config.load_full();
        let policy = UploadPolicy {
            config: &original,
            mode: UploadMode::Automatic,
        };
        let bytes = valid_replay_bytes();
        let lock = content_lock(&state, &format!("{:x}", Sha256::digest(&bytes)));
        let owner = lock.lock().await;
        let pending = upload_file_to(
            &state,
            policy,
            "invalid-endpoint",
            "queued.replay",
            bytes,
            None,
        );
        tokio::pin!(pending);
        assert!(futures_util::poll!(&mut pending).is_pending());
        state.update_config(|c| c.ballchasing_enabled = false);
        drop(owner);
        assert_eq!(pending.await.unwrap_err(), SETTINGS_CHANGED);
        let bulk = UploadPolicy {
            mode: UploadMode::Bulk,
            ..policy
        };
        assert!(bulk.check(&state).is_ok());
        for edit in [
            (|c: &mut crate::state::Config| c.ballchasing_api_key.clear())
                as fn(&mut crate::state::Config),
            |c| c.ballchasing_api_key = "other".into(),
            |c| c.ballchasing_visibility = "public".into(),
            |c| c.replays_folder = "another-folder".into(),
        ] {
            state.replace_config((*original).clone());
            state.update_config(edit);
            assert!(policy.check(&state).is_err());
            assert!(bulk.check(&state).is_err());
        }
    }

    #[tokio::test]
    async fn automatic_upload_skips_backlog_without_hiding_it_from_bulk_upload() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        for (filename, modified) in [
            ("recent.replay", now - Duration::from_secs(60)),
            ("old.replay", now - Duration::from_secs(24 * 60 * 60)),
            ("boundary.replay", now - AUTO_UPLOAD_MAX_AGE),
        ] {
            let path = root.path().join(filename);
            std::fs::write(&path, valid_replay_bytes()).unwrap();
            std::fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(modified))
                .unwrap();
        }
        let automatic = automatic_replay_files_in_dir(root.path(), now)
            .await
            .unwrap();
        assert_eq!(automatic.len(), 1);
        assert_eq!(automatic[0].filename, "recent.replay");
        let state = AppState::new();
        let pending = pending_replay_files(&state, root.path()).await.unwrap();
        assert_eq!(pending.len(), 3);
        assert!(state.replays.uploaded_replays.load().is_empty());
    }

    #[tokio::test]
    async fn content_claim_waits_for_ledger_publication_and_releases_on_cancel() {
        let state = AppState::new();
        let bytes = valid_replay_bytes();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let lock = content_lock(&state, &hash);
        let owner = lock.lock().await;
        let waiting_state = state.clone();
        let waiting_bytes = bytes.clone();
        let mut waiter = tokio::spawn(async move {
            upload_file_to(
                &waiting_state,
                UploadPolicy {
                    config: &waiting_state.system.config.load(),
                    mode: UploadMode::Bulk,
                },
                UPLOAD_ENDPOINT,
                "copy.replay",
                waiting_bytes,
                Some(2),
            )
            .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut waiter)
                .await
                .is_err(),
            "an in-flight request must not report success"
        );
        record_verified_upload(
            &state,
            "original.replay",
            &hash,
            bytes.len() as u64,
            Some(1),
        )
        .unwrap();
        drop(owner);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), waiter)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            UploadStatus::Duplicate
        );

        let held = content_lock(&state, "cancelled").lock_owned().await;
        let task = tokio::spawn(async move {
            let _held = held;
            std::future::pending::<()>().await;
        });
        let next = content_lock(&state, "cancelled");
        assert!(next.try_lock().is_err());
        task.abort();
        let _ = task.await;
        assert!(next.try_lock().is_ok());
    }

    #[tokio::test]
    async fn failed_upload_is_not_a_duplicate_for_the_waiting_caller() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/upload", listener.local_addr().unwrap());
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let mut started_tx = Some(started_tx);
            let mut release_rx = Some(release_rx);
            for code in [500, 201] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                        let length: usize = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .unwrap()
                            .trim()
                            .parse()
                            .unwrap();
                        if request.len() >= end + 4 + length {
                            assert!(headers.starts_with("post /upload?visibility=private "));
                            assert!(headers.contains("authorization: test\r\n"));
                            assert!(
                                headers.contains("content-type: multipart/form-data; boundary=")
                            );
                            let body = &request[end + 4..end + 4 + length];
                            let text = String::from_utf8_lossy(body);
                            assert!(text.contains("name=\"file\""));
                            assert!(text.contains(if code == 500 {
                                "filename=\"one.replay\""
                            } else {
                                "filename=\"two.replay\""
                            }));
                            assert!(text.contains("application/octet-stream"));
                            let replay = valid_replay_bytes();
                            assert!(body.windows(replay.len()).any(|part| part == replay));
                            break;
                        }
                    }
                }
                if let Some(tx) = started_tx.take() {
                    tx.send(()).unwrap();
                }
                if let Some(rx) = release_rx.take() {
                    rx.await.unwrap();
                }
                socket
                    .write_all(
                        format!(
                            "HTTP/1.1 {code} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        )
                        .as_bytes(),
                    )
                    .await
                    .unwrap();
            }
        });
        let state = AppState::new();
        configure_uploads(&state);
        let first_state = state.clone();
        let first_endpoint = endpoint.clone();
        let first = tokio::spawn(async move {
            upload_file_to(
                &first_state,
                UploadPolicy {
                    config: &first_state.system.config.load(),
                    mode: UploadMode::Bulk,
                },
                &first_endpoint,
                "one.replay",
                valid_replay_bytes(),
                Some(1),
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(3), started_rx)
            .await
            .unwrap()
            .unwrap();
        let second_state = state.clone();
        let mut second = tokio::spawn(async move {
            upload_file_to(
                &second_state,
                UploadPolicy {
                    config: &second_state.system.config.load(),
                    mode: UploadMode::Bulk,
                },
                &endpoint,
                "two.replay",
                valid_replay_bytes(),
                Some(1),
            )
            .await
        });
        assert!(
            tokio::time::timeout(Duration::from_millis(30), &mut second)
                .await
                .is_err()
        );
        release_tx.send(()).unwrap();
        assert_eq!(first.await.unwrap().unwrap(), UploadStatus::Failed(500));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), second)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            UploadStatus::Uploaded
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn clearing_is_exclusive_and_database_errors_do_not_take_status_lock() {
        let state = AppState::new();
        let active = state.replays.maintenance_gate.clone().read_owned().await;
        assert!(!can_clear_upload_ledger(&state));
        start_clear_upload_ledger(state.clone());
        assert!(matches!(
            &**state.replays.clear_status.load(),
            crate::state::MaintenanceStatus::Failed(_)
        ));
        drop(active);
        assert!(can_clear_upload_ledger(&state));
        state
            .replays
            .ledger_conn
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .execute_batch("PRAGMA query_only = ON")
            .unwrap();
        let status_guard = state.replays.ballchasing_status.lock().unwrap();
        let worker_state = state.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(mark_replays_uploaded(&worker_state, &["test.replay".into()]).is_err())
                .unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap());
        drop(status_guard);
        worker.join().unwrap();
        *state.replays.ledger_conn.lock().unwrap() = None;
        assert!(mark_replays_uploaded(&state, &["test.replay".into()]).is_err());
    }
    use crate::state::AppState;
    use std::fs;

    fn temp_dir(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "rl_overlay_replays_test_{name}_{}",
            crate::stats_api::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn test_mark_replays_uploaded() {
        let state = AppState::new();
        assert!(state.replays.uploaded_replays.load().is_empty());

        // Add two replays
        let added =
            mark_replays_uploaded(&state, &["a.replay".to_string(), "b.replay".to_string()])
                .unwrap();
        assert_eq!(added, 2);

        let uploaded = state.replays.uploaded_replays.load();
        assert_eq!(uploaded.len(), 2);
        assert!(uploaded.contains(&"a.replay".to_string()));
        assert!(uploaded.contains(&"b.replay".to_string()));

        // Adding duplicate replays
        let added_dup = mark_replays_uploaded(&state, &["a.replay".to_string()]).unwrap();
        assert_eq!(added_dup, 0);

        assert_eq!(state.replays.uploaded_replays.load().len(), 2);
        assert!(
            state
                .system
                .config
                .load()
                .legacy_uploaded_replays
                .is_empty()
        );
    }

    #[test]
    fn usize_to_u32_saturating_caps_large_values() {
        assert_eq!(usize_to_u32_saturating(42), 42);
        assert_eq!(usize_to_u32_saturating(u32::MAX as usize), u32::MAX);
        assert_eq!(usize_to_u32_saturating(u32::MAX as usize + 1), u32::MAX);
    }

    #[test]
    fn strict_replay_validation_rejects_crc_and_container_corruption() {
        let valid = valid_replay_bytes();
        crate::replay_metadata::validate_replay_bytes_strict(&valid).unwrap();

        let mut bad_header_crc = valid.clone();
        bad_header_crc[4] ^= 1;
        assert!(crate::replay_metadata::validate_replay_bytes_strict(&bad_header_crc).is_err());

        let header_size = u32::from_le_bytes(valid[..4].try_into().unwrap()) as usize;
        let mut bad_body_crc = valid.clone();
        bad_body_crc[8 + header_size + 4] ^= 1;
        assert!(crate::replay_metadata::validate_replay_bytes_strict(&bad_body_crc).is_err());

        let mut trailing_bytes = valid;
        trailing_bytes.push(0);
        assert!(crate::replay_metadata::validate_replay_bytes_strict(&trailing_bytes).is_err());
    }

    #[tokio::test]
    async fn upload_rejects_invalid_replay_before_network_request() {
        let state = AppState::new();
        let error = upload_file_to(
            &state,
            UploadPolicy {
                config: &state.system.config.load(),
                mode: UploadMode::Bulk,
            },
            UPLOAD_ENDPOINT,
            "invalid.replay",
            b"not a replay".to_vec(),
            None,
        )
        .await
        .unwrap_err();

        assert!(error.contains("failed validation"));
    }

    #[tokio::test]
    async fn upload_coordinator_deduplicates_known_content_before_network_request() {
        let state = AppState::new();
        let bytes = valid_replay_bytes();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        record_verified_upload(
            &state,
            "original.replay",
            &hash,
            bytes.len() as u64,
            Some(1),
        )
        .unwrap();

        let status = upload_file_to(
            &state,
            UploadPolicy {
                config: &state.system.config.load(),
                mode: UploadMode::Bulk,
            },
            UPLOAD_ENDPOINT,
            "renamed.replay",
            bytes,
            Some(2),
        )
        .await
        .unwrap();

        assert_eq!(status, UploadStatus::Duplicate);
        assert!(
            state
                .replays
                .uploaded_replays
                .load()
                .contains(&"renamed.replay".to_string())
        );
        assert!(
            state
                .replays
                .upload_coordinator
                .lock()
                .unwrap()
                .content_locks
                .values()
                .all(|lock| lock.strong_count() == 0)
        );
    }

    #[tokio::test]
    async fn test_pending_replay_files() {
        let root = temp_dir("pending");

        // Create a fake replay file and a regular file
        let replay_path = root.join("match1.replay");
        fs::write(&replay_path, b"fake-replay-data").unwrap();
        fs::write(root.join("not_a_replay.txt"), b"some-text").unwrap();

        // Verify replay_files_in_dir finds it
        let files = replay_files_in_dir(&root).await.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, replay_path);

        let state = AppState::new();
        {
            let mut guard = state.replays.ledger_conn.lock().unwrap();
            let conn = guard.as_mut().unwrap();
            crate::replay_ledger::import_legacy_filenames(conn, &["match1.replay".to_string()])
                .unwrap();
        }
        assert_eq!(pending_replay_files(&state, &root).await.unwrap().len(), 1);

        let (size, modified_unix_ms) = replay_file_details(&replay_path).await.unwrap();
        {
            let mut guard = state.replays.ledger_conn.lock().unwrap();
            let conn = guard.as_mut().unwrap();
            crate::replay_ledger::record_uploaded(
                conn,
                crate::replay_ledger::UploadedReplay {
                    filename: "match1.replay",
                    content_hash: Some("verified-hash"),
                    remote_replay_id: None,
                    file_size: Some(size),
                    modified_unix_ms: Some(modified_unix_ms),
                    status: "uploaded",
                },
            )
            .unwrap();
        }
        assert!(
            pending_replay_files(&state, &root)
                .await
                .unwrap()
                .is_empty()
        );

        mark_replays_uploaded(&state, &["match1.replay".to_string()]).unwrap();
        assert!(
            pending_replay_files(&state, &root)
                .await
                .unwrap()
                .is_empty()
        );
        fs::write(&replay_path, b"changed-replay-data").unwrap();
        assert_eq!(pending_replay_files(&state, &root).await.unwrap().len(), 1);

        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn bulk_upload_empty_queue_clears_running_guard() {
        let root = temp_dir("bulk-empty");
        fs::write(root.join("already_uploaded.replay"), b"fake-replay").unwrap();

        let state = AppState::new();
        let current = state.system.config.load();
        let mut config = (**current).clone();
        config.replays_folder = root.to_string_lossy().to_string();
        config.ballchasing_api_key = "test-key".to_string();
        state.system.config.store(Arc::new(config));
        mark_replays_uploaded(&state, &["already_uploaded.replay".to_string()]).unwrap();
        state.replays.upload_running.store(true, Ordering::SeqCst);

        run_bulk_upload(state.clone()).await.unwrap();

        assert!(!state.replays.upload_running.load(Ordering::SeqCst));

        let _ = fs::remove_dir_all(root);
    }
}
