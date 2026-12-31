use crate::core;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime},
};

const REPORT_COUNT: usize = 20;
const REPORT_BYTES: usize = 8 * 1024 * 1024;
const PROPOSAL_COUNT: usize = 30;
const PROPOSAL_BYTES: u64 = 16 * 1024 * 1024;
const PROPOSAL_LIFETIME: Duration = Duration::from_secs(14 * 86400);
const HANDOFF_GRACE: Duration = Duration::from_secs(3600);
const MANAGED_PREFIX: &str = "managed-";

fn storage_error(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn safe_directory(path: &Path) -> core::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(storage_error(e)),
    }
    let metadata = fs::symlink_metadata(path).map_err(storage_error)?;
    if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
        return Err("Managed storage must be an ordinary directory".into());
    }
    Ok(())
}
fn app_directory() -> core::Result<PathBuf> {
    #[cfg(test)]
    let directory =
        std::env::temp_dir().join(format!("agentcleanup-test-storage-{}", std::process::id()));
    #[cfg(not(test))]
    let directory = core::local_app_data()?.join("WorkspaceCleanup");
    safe_directory(&directory)?;
    Ok(directory)
}
fn proposal_directory() -> core::Result<PathBuf> {
    let directory = app_directory()?.join("proposals");
    safe_directory(&directory)?;
    Ok(directory)
}
fn regular_file(path: &Path) -> core::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => Ok(true),
        Ok(_) => Err("Managed storage path is not an ordinary file".into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(storage_error(e)),
    }
}
fn managed_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(MANAGED_PREFIX) && n.ends_with(".json"))
}
fn ownership_marker(path: &Path) -> bool {
    fs::read_to_string(path)
        .ok()
        .and_then(|data| serde_json::from_str::<serde_json::Value>(&data).ok())
        .is_some_and(|value| {
            value["managedBy"] == "WorkspaceCleanup" && value["schemaVersion"] == 1
        })
}
/// Holding this handle without FILE_SHARE_DELETE keeps a managed proposal usable for Rescan.
pub fn pin_proposal(path: &Path) -> core::Result<Option<File>> {
    if !managed_name(path) {
        return Ok(None);
    }
    let directory = proposal_directory()?;
    let parent = path
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok());
    if parent != fs::canonicalize(directory).ok() {
        return Ok(None);
    }
    if !regular_file(path)? || !ownership_marker(path) {
        return Ok(None);
    }
    let file = OpenOptions::new()
        .read(true)
        .share_mode(0x1 | 0x2)
        .open(path)
        .map_err(storage_error)?;
    Ok(Some(file))
}
pub fn prune_proposals() -> core::Result<()> {
    prune_directory(&proposal_directory()?, SystemTime::now())
}
fn prune_directory(directory: &Path, now: SystemTime) -> core::Result<()> {
    let mut files = Vec::new();
    for item in fs::read_dir(directory).map_err(storage_error)? {
        let item = item.map_err(storage_error)?;
        let path = item.path();
        if !managed_name(&path) || !regular_file(&path).unwrap_or(false) {
            continue;
        }
        if let Ok(metadata) = item.metadata() {
            if let Ok(modified) = metadata.modified() {
                files.push((modified, metadata.len(), path));
            }
        }
    }
    files.sort_by_key(|(modified, _, _)| std::cmp::Reverse(*modified));
    let (mut kept, mut bytes) = (0usize, 0u64);
    for (modified, len, path) in files {
        let age = now.duration_since(modified).unwrap_or_default();
        let expired = age >= PROPOSAL_LIFETIME;
        let over_limit = kept >= PROPOSAL_COUNT || bytes.saturating_add(len) > PROPOSAL_BYTES;
        if age >= HANDOFF_GRACE && (expired || over_limit) && ownership_marker(&path) {
            // An active proposal denies deletion; leave it and retry on a later handoff.
            if fs::remove_file(&path).is_ok() {
                continue;
            }
        }
        kept += 1;
        bytes = bytes.saturating_add(len);
    }
    Ok(())
}
pub fn log_path() -> core::Result<PathBuf> {
    let path = app_directory()?.join("operations.log");
    regular_file(&path)?;
    Ok(path)
}
fn log_lock(directory: &Path) -> core::Result<File> {
    let path = directory.join("operations.lock");
    regular_file(&path)?;
    for attempt in 0..40 {
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(&path)
        {
            Ok(file) => return Ok(file),
            Err(e) if matches!(e.raw_os_error(), Some(32 | 33)) && attempt < 39 => {
                thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(storage_error(e)),
        }
    }
    unreachable!()
}
fn bounded_log(existing: &str, latest: &str, count_limit: usize, byte_limit: usize) -> String {
    let mut records: Vec<_> = existing
        .split("\nOperation at ")
        .skip(1)
        .map(|body| format!("\nOperation at {body}"))
        .collect();
    records.push(latest.to_owned());
    let (mut count, mut bytes) = (0usize, 0usize);
    for record in records.iter().rev() {
        if count > 0 && (count >= count_limit || bytes.saturating_add(record.len()) > byte_limit) {
            break;
        }
        count += 1;
        bytes += record.len();
    }
    records[records.len() - count..].concat()
}
pub fn save_report(lines: &[String]) -> core::Result<()> {
    let path = log_path()?;
    save_report_to(&path, lines)
}
fn save_report_to(path: &Path, lines: &[String]) -> core::Result<()> {
    let directory = path.parent().ok_or("Missing log directory")?;
    let _lock = log_lock(directory)?;
    let previous = if regular_file(path)? {
        fs::read_to_string(path).map_err(storage_error)?
    } else {
        String::new()
    };
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(storage_error)?
        .as_secs();
    let latest = format!("\nOperation at {time} (Unix time)\n{}\n", lines.join("\n"));
    let retained = bounded_log(&previous, &latest, REPORT_COUNT, REPORT_BYTES);
    let pending = directory.join("operations.log.tmp");
    if regular_file(&pending)? {
        fs::remove_file(&pending).map_err(storage_error)?;
    }
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&pending)
        .map_err(storage_error)?;
    let result = output
        .write_all(retained.as_bytes())
        .and_then(|_| output.sync_all());
    drop(output);
    if let Err(e) = result {
        let _ = fs::remove_file(&pending);
        return Err(storage_error(e));
    }
    if let Err(e) = fs::rename(&pending, path) {
        let _ = fs::remove_file(&pending);
        return Err(storage_error(e));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_retention_preserves_last_complete_operations() {
        let existing = "\nOperation at 1\na\n\nOperation at 2\nb\n\nOperation at 3\nc\n";
        let latest = "\nOperation at 4\nd\n";
        assert_eq!(
            bounded_log(existing, latest, 2, usize::MAX),
            "\nOperation at 3\nc\n\nOperation at 4\nd\n"
        );
        assert_eq!(bounded_log(existing, latest, 20, 1), latest);
    }
    #[test]
    fn expire_only_managed_inactive_proposals() {
        let root = std::env::current_dir().unwrap().join(format!(
            "retention-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let now = SystemTime::now();
        let old = now - PROPOSAL_LIFETIME - Duration::from_secs(1);
        let managed = r#"{"schemaVersion":1,"managedBy":"WorkspaceCleanup","entries":[]}"#;
        let expired = root.join("managed-expired.json");
        let pinned = root.join("managed-pinned.json");
        let user = root.join("managed-unmarked.json");
        let arbitrary = root.join("user.json");
        let recent = root.join("managed-recent.json");
        for path in [&expired, &pinned, &arbitrary, &recent] {
            fs::write(path, managed).unwrap();
        }
        fs::write(&user, r#"{"schemaVersion":1,"entries":[]}"#).unwrap();
        for path in [&expired, &pinned, &user, &arbitrary] {
            OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
        let pin = OpenOptions::new()
            .read(true)
            .share_mode(0x1 | 0x2)
            .open(&pinned)
            .unwrap();
        prune_directory(&root, now).unwrap();
        assert!(!expired.exists());
        assert!(pinned.exists() && user.exists() && arbitrary.exists() && recent.exists());
        drop(pin);
        prune_directory(&root, now).unwrap();
        assert!(!pinned.exists());
        for i in 0..32 {
            let path = root.join(format!("managed-count-{i:02}.json"));
            fs::write(&path, managed).unwrap();
            OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(now - HANDOFF_GRACE - Duration::from_secs(i + 1))
                .unwrap();
        }
        prune_directory(&root, now).unwrap();
        assert!(root.join("managed-count-00.json").exists());
        assert!(!root.join("managed-count-31.json").exists());
        assert!(user.exists() && arbitrary.exists());
        assert_eq!(
            fs::read_dir(&root)
                .unwrap()
                .flatten()
                .filter(|item| managed_name(&item.path()) && ownership_marker(&item.path()))
                .count(),
            PROPOSAL_COUNT
        );
        fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn concurrent_report_writers_keep_complete_records() {
        let directory = std::env::current_dir().unwrap().join(format!(
            "retention-log-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&directory).unwrap();
        let log = directory.join("operations.log");
        let threads: Vec<_> = ["first operation", "second operation"]
            .into_iter()
            .map(|line| {
                let log = log.clone();
                thread::spawn(move || save_report_to(&log, &[line.into()]).unwrap())
            })
            .collect();
        for handle in threads {
            handle.join().unwrap();
        }
        let text = fs::read_to_string(&log).unwrap();
        assert_eq!(text.matches("\nOperation at ").count(), 2);
        assert!(text.contains("first operation") && text.contains("second operation"));
        assert!(!directory.join("operations.log.tmp").exists());
        fs::remove_dir_all(directory).unwrap();
    }
}
