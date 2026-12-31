use super::{Manifest, hash_bytes, hash_file, save_manifest};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(super) struct FileChange {
    pub(super) path: PathBuf,
    pub(super) before: Vec<u8>,
    pub(super) after: Vec<u8>,
}

pub(super) fn commit_changes(
    conf: &Path,
    manifest: &Manifest,
    changes: &[FileChange],
) -> Result<(), String> {
    // Preflight the entire set before the first write, including changes made
    // outside this process while the replacements were being generated.
    for change in changes {
        if hash_file(&change.path)? != hash_bytes(&change.before) {
            return Err(format!(
                "{} changed while preparing the swap. Nothing was applied.",
                change.path.display()
            ));
        }
    }
    for (i, change) in changes.iter().enumerate() {
        if change.before == change.after {
            continue;
        }
        if let Err(error) = install_transaction(&change.path, &change.after, &change.before) {
            return Err(rollback_changes(&changes[..=i], error));
        }
    }
    if let Err(error) = save_manifest(conf, manifest) {
        return Err(rollback_changes(
            changes,
            format!("Could not save swap record: {error}"),
        ));
    }
    Ok(())
}

fn rollback_changes(changes: &[FileChange], error: String) -> String {
    let mut failures = Vec::new();
    for change in changes.iter().rev() {
        if change.before == change.after {
            continue;
        }
        if hash_file(&change.path).is_ok_and(|hash| hash == hash_bytes(&change.before)) {
            continue;
        }
        if let Err(e) = replace_checked(&change.path, &change.after, &change.before) {
            failures.push(e);
        }
    }
    if failures.is_empty() {
        format!("{error}. The previous files were restored.")
    } else {
        format!(
            "{error}. Could not fully roll back: {}. Backups were retained.",
            failures.join("; ")
        )
    }
}

fn stage(path: &Path, bytes: &[u8]) -> Result<tempfile::NamedTempFile, String> {
    let parent = path.parent().ok_or("Missing destination folder")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Cannot stage {}: {e}", path.display()))?;
    temp.write_all(bytes)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|e| format!("Cannot write staged file: {e}"))?;
    Ok(temp)
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    stage(path, bytes)?
        .persist(path)
        .map_err(|e| format!("Could not replace {}: {e}", path.display()))?;
    Ok(())
}

pub(super) fn install_transaction(
    target: &Path,
    bytes: &[u8],
    original: &[u8],
) -> Result<(), String> {
    // Earlier versions could leave the only recoverable original here.
    if target
        .with_extension("upk.swap-previous")
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("Previous swap recovery file exists. Check it before retrying.".into());
    }
    replace_checked(target, original, bytes)
}

fn replace_checked(path: &Path, expected: &[u8], bytes: &[u8]) -> Result<(), String> {
    let temp = stage(path, bytes)?;
    if hash_file(path)? != hash_bytes(expected) {
        return Err(format!(
            "{} changed outside the swapper. Kept the changed file.",
            path.display()
        ));
    }
    temp.persist(path)
        .map_err(|e| format!("Cannot replace {}: {e}", path.display()))?;
    if hash_file(path)? != hash_bytes(bytes) {
        return Err("Installed package hash mismatch".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_changes_survive_install_and_rollback() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.upk");
        fs::write(&path, b"external").unwrap();
        assert!(install_transaction(&path, b"new", b"old").is_err());
        let change = FileChange {
            path: path.clone(),
            before: b"old".to_vec(),
            after: b"new".to_vec(),
        };
        assert!(rollback_changes(&[change], "failed".into()).contains("Could not fully roll back"));
        assert_eq!(fs::read(path).unwrap(), b"external");
    }

    #[test]
    fn existing_recovery_files_are_preserved() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("test.upk");
        fs::write(&path, b"old").unwrap();
        let recovery = path.with_extension("upk.swap-previous");
        fs::write(&recovery, b"saved").unwrap();
        assert!(install_transaction(&path, b"new", b"old").is_err());
        assert_eq!(fs::read(recovery).unwrap(), b"saved");
        assert_eq!(fs::read(path).unwrap(), b"old");
    }
}
