use eframe::egui;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Check {
    path: PathBuf,
    result: Arc<OnceLock<(bool, Instant)>>,
    previous: Option<bool>,
}

// One outstanding probe per settings field. A slow drive cannot build up a
// queue while the user types, and a previous path never enables an action.
pub(super) fn directory(ctx: &egui::Context, field: &'static str, path: PathBuf) -> Option<bool> {
    let id = egui::Id::new(("directory-check", field));
    let mut previous = None;
    if let Some(check) = ctx.data(|data| data.get_temp::<Check>(id)) {
        let Some(&(valid, checked)) = check.result.get() else {
            return if check.path == path {
                check.previous
            } else {
                None
            };
        };
        if check.path == path {
            if checked.elapsed() < Duration::from_secs(10) {
                return Some(valid);
            }
            previous = Some(valid);
        }
    }
    let check = Check {
        path,
        previous,
        result: Arc::default(),
    };
    ctx.data_mut(|data| data.insert_temp(id, check.clone()));
    let ctx = ctx.clone();
    let run = move || {
        let valid = check.path.is_dir();
        let _ = check.result.set((valid, Instant::now()));
        ctx.request_repaint();
    };
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn_blocking(run);
    } else {
        std::thread::spawn(run);
    }
    previous
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_or_mismatched_results_never_enable_a_new_path() {
        let ctx = egui::Context::default();
        let id = egui::Id::new(("directory-check", "test"));
        let check = Check {
            path: "old".into(),
            previous: None,
            result: Arc::default(),
        };
        ctx.data_mut(|data| data.insert_temp(id, check.clone()));
        assert_eq!(directory(&ctx, "test", "old".into()), None);
        check.result.set((true, Instant::now())).unwrap();
        assert_eq!(directory(&ctx, "test", "old".into()), Some(true));
        assert_eq!(directory(&ctx, "test", "new".into()), None);
    }
}
