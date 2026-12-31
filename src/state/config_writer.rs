use super::{Config, ConfigStatus, TestTempDirGuard};
use arc_swap::ArcSwap;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

enum ConfigWriterMessage {
    Persist { revision: u64, config: Box<Config> },
    Flush(std::sync::mpsc::SyncSender<Result<(), String>>),
}

pub(super) struct ConfigWriter {
    sender: Option<std::sync::mpsc::Sender<ConfigWriterMessage>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ConfigWriter {
    pub(super) fn start(
        path: PathBuf,
        status: Arc<ArcSwap<ConfigStatus>>,
        temp_dir_guard: TestTempDirGuard,
    ) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _temp_dir_guard = temp_dir_guard;
            config_writer_loop(receiver, path, status);
        });
        Self {
            sender: Some(sender),
            worker: Some(worker),
        }
    }

    pub(super) fn persist(&self, revision: u64, config: Config) -> Result<(), String> {
        self.sender
            .as_ref()
            .ok_or_else(|| "Config writer is unavailable.".to_string())?
            .send(ConfigWriterMessage::Persist {
                revision,
                config: Box::new(config),
            })
            .map_err(|_| "Config writer is unavailable.".to_string())
    }

    pub(super) fn flush(&self) -> Result<(), String> {
        let (sender, receiver) = std::sync::mpsc::sync_channel(0);
        self.sender
            .as_ref()
            .ok_or_else(|| "Config writer is unavailable.".to_string())?
            .send(ConfigWriterMessage::Flush(sender))
            .map_err(|_| "Config writer is unavailable.".to_string())?;
        receiver
            .recv()
            .map_err(|_| "Config writer stopped before flushing.".to_string())?
    }
}

impl Drop for ConfigWriter {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn config_writer_loop(
    receiver: std::sync::mpsc::Receiver<ConfigWriterMessage>,
    path: PathBuf,
    status: Arc<ArcSwap<ConfigStatus>>,
) {
    let mut last_result = Ok(());
    while let Ok(first) = receiver.recv() {
        let mut batch = vec![first];
        batch.extend(receiver.try_iter());
        let mut pending: Option<(u64, Box<Config>)> = None;

        for message in batch {
            match message {
                ConfigWriterMessage::Persist { revision, config } => {
                    pending = Some((revision, config));
                }
                ConfigWriterMessage::Flush(ack) => {
                    if let Some((revision, config)) = pending.take() {
                        last_result = persist_config_revision(&path, &status, revision, &config);
                    }
                    let _ = ack.send(last_result.clone());
                }
            }
        }

        if let Some((revision, config)) = pending {
            last_result = persist_config_revision(&path, &status, revision, &config);
        }
    }
}

fn persist_config_revision(
    path: &Path,
    status: &ArcSwap<ConfigStatus>,
    revision: u64,
    config: &Config,
) -> Result<(), String> {
    let mut next_status = ConfigStatus::new(path.to_path_buf());
    let result = config
        .save_to_path(path)
        .map_err(|error| format!("Revision {revision}: {error}"));
    next_status.last_error = result.as_ref().err().cloned().unwrap_or_default();
    status.store(Arc::new(next_status));
    result
}
