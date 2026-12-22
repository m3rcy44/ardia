use std::path::Path;

use super::{PROFILES_FOLDER, STORAGE_FILE, TEMP_FILE_PREFIX};
use crate::state_files;

fn dir_files_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|text| text.starts_with(TEMP_FILE_PREFIX))
        {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_file() {
            total = total.saturating_add(meta.len());
        } else if meta.file_type().is_dir() {
            total = total.saturating_add(dir_files_bytes(&path));
        }
    }
    total
}

fn kept_aside_bytes(storage_root: &Path) -> u64 {
    let profiles = std::fs::read_dir(storage_root.join(PROFILES_FOLDER))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path());
    std::iter::once(storage_root.to_path_buf())
        .chain(profiles)
        .flat_map(|scope| state_files::kept_aside(&scope.join(STORAGE_FILE)))
        .filter_map(|copy| std::fs::symlink_metadata(copy).ok())
        .filter(|meta| meta.file_type().is_file())
        .map(|meta| meta.len())
        .sum()
}

pub(super) fn check_files_budget(
    files_root: &Path,
    target: &Path,
    incoming_bytes: u64,
    append: bool,
    limit: u64,
) -> Result<(), String> {
    let current = dir_files_bytes(files_root);
    let existing = if append {
        0
    } else {
        std::fs::symlink_metadata(target)
            .ok()
            .filter(|meta| meta.file_type().is_file())
            .map_or(0, |meta| meta.len())
    };
    let next = current
        .saturating_sub(existing)
        .saturating_add(incoming_bytes);
    if next > limit {
        return Err(format!(
            "plugin file storage is limited to {} MB per scope",
            limit / 1024 / 1024
        ));
    }
    Ok(())
}

pub(super) fn check_plugin_total_budget(
    storage_root: &Path,
    target: &Path,
    incoming_bytes: u64,
    append: bool,
    limit: u64,
) -> Result<(), String> {
    let current = dir_files_bytes(storage_root).saturating_sub(kept_aside_bytes(storage_root));
    let existing = if append {
        0
    } else {
        std::fs::symlink_metadata(target)
            .ok()
            .filter(|meta| meta.file_type().is_file())
            .map_or(0, |meta| meta.len())
    };
    let next = current
        .saturating_sub(existing)
        .saturating_add(incoming_bytes);
    if next > limit {
        return Err(format!(
            "plugin total storage is limited to {} MB",
            limit / 1024 / 1024
        ));
    }
    Ok(())
}
