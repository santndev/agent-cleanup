use crate::{
    core::{self, Result},
    windows_fs,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

pub const PREFIX: &str = ".workspacecleanup-recovery-";
static NEXT: AtomicU64 = AtomicU64::new(0);

pub fn is_recovery_name(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(PREFIX)
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
}

fn packaged_cache(source: &Path) -> Result<Option<&'static str>> {
    let mut length = 0;
    match unsafe { GetCurrentPackageFullName(&mut length, std::ptr::null_mut()) } {
        15700 => return Ok(None), // APPMODEL_ERROR_NO_PACKAGE
        122 => {}
        code => return Err(format!("Could not determine package identity: {code}")),
    }
    let local = core::local_app_data()?;
    Ok(core::LOCAL_CACHE_FOLDERS
        .iter()
        .find_map(|(relative, _, tag)| {
            (core::key(source) == core::key(&local.join(relative))).then_some(*tag)
        }))
}

fn receipt_folder(parent: &Path, name: &std::ffi::OsStr, cache: Option<&str>) -> Result<PathBuf> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let seq = NEXT.fetch_add(1, Ordering::Relaxed);
    let suffix = cache
        .map(|tag| format!("-appdata-{tag}"))
        .unwrap_or_default();
    let folder = parent.join(format!(
        "{PREFIX}{now:x}-{:x}-{seq:x}{suffix}",
        std::process::id()
    ));
    windows_fs::validate_path(&folder.join(name))?;
    fs::create_dir(&folder).map_err(|e| e.to_string())?;
    Ok(folder)
}

/// Each retained file has its original name inside a fresh sibling directory.
/// This is the durable recovery record, even if the app exits immediately after rename.
pub fn recycle(
    source: &Path,
    expected: &[windows_fs::Node],
    precheck: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    let root = expected
        .iter()
        .find(|node| node.path == source)
        .ok_or("Missing reviewed root")?;
    let parent = source.parent().ok_or("Missing original parent")?;
    let name = source.file_name().ok_or("Missing original file name")?;
    let cache = packaged_cache(source)?;
    let recovery_parent = if cache.is_some() {
        core::user_profile()?
    } else {
        parent.to_path_buf()
    };
    let anchors = windows_fs::ancestors(&recovery_parent.join("agentcleanup-recovery-anchor"))?;
    let _recovery_parents = windows_fs::pin_ancestors(&anchors)?;
    if cache.is_some() && !windows_fs::same_volume(parent, &recovery_parent)? {
        return Err(
            "Recoverable cache cleanup requires the profile and cache on the same NTFS volume"
                .into(),
        );
    }
    let folder = receipt_folder(&recovery_parent, name, cache)?;
    let receipt = windows_fs::snapshot(&folder)?;
    let destination = folder.join(name);
    let result = (|| {
        let ancestors = windows_fs::ancestors(&destination)?;
        let _pins = windows_fs::pin_ancestors(&ancestors)?;
        if root.directory {
            windows_fs::move_tree(expected, source, &destination, &[], precheck, None)
        } else {
            windows_fs::move_file(root, &destination, precheck)
        }
    })();
    match result {
        Ok(()) => Ok(destination),
        Err(error) => {
            let _ = windows_fs::remove_empty_recovery(&receipt);
            Err(format!(
                "Recovery incomplete: {error}; recovery location: {}",
                destination.display()
            ))
        }
    }
}

fn receipt_root(source: &Path) -> Result<&Path> {
    source
        .ancestors()
        .skip(1)
        .find(|path| {
            path.file_name()
                .is_some_and(|name| is_recovery_name(&name.to_string_lossy()))
        })
        .ok_or("Choose a file or folder inside an AgentCleanup recovery folder".into())
}

pub fn restore_destination(source: &Path) -> Result<PathBuf> {
    let folder = receipt_root(source)?;
    let parent = folder.parent().ok_or("Missing original parent")?;
    let relative = source.strip_prefix(folder).map_err(|e| e.to_string())?;
    let folder_name = folder
        .file_name()
        .ok_or("Missing recovery folder name")?
        .to_string_lossy();
    let target = if let Some((_, tag)) = folder_name.rsplit_once("-appdata-") {
        let (cache, _, _) = core::LOCAL_CACHE_FOLDERS
            .iter()
            .find(|(_, _, known_tag)| *known_tag == tag)
            .ok_or("Invalid cache recovery folder")?;
        if core::key(parent) != core::key(&core::user_profile()?) {
            return Err("Cache recovery folder is outside the user profile".into());
        }
        let destination = core::local_app_data()?.join(cache);
        let name = destination.file_name().ok_or("Missing cache name")?;
        let mut parts = relative.components();
        if !parts.next().is_some_and(|part| {
            part.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&name.to_string_lossy())
        }) {
            return Err("Cache recovery name does not match its destination".into());
        }
        destination.join(parts.as_path())
    } else {
        parent.join(relative)
    };
    windows_fs::validate_path(&target)?;
    Ok(target)
}

pub struct RestoreReview {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub nodes: Vec<windows_fs::Node>,
    pub existing: Vec<windows_fs::Node>,
    source_anchors: Vec<windows_fs::Anchor>,
    destination_anchors: Vec<windows_fs::Anchor>,
}

pub fn review_restore(source: &Path) -> Result<RestoreReview> {
    let destination = restore_destination(source)?;
    let source_anchors = windows_fs::ancestors(source)?;
    let destination_anchors = windows_fs::ancestors(&destination)?;
    let _source = windows_fs::pin_ancestors(&source_anchors)?;
    let _destination = windows_fs::pin_ancestors(&destination_anchors)?;
    let nodes = windows_fs::tree_snapshot(source)?;
    let mut existing = Vec::new();
    let mut order: Vec<_> = nodes.iter().collect();
    order.sort_by_key(|node| node.path.components().count());
    for node in order {
        let target = destination.join(node.path.strip_prefix(source).map_err(|e| e.to_string())?);
        match fs::symlink_metadata(&target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Ok(_) if node.directory => {
                let current = windows_fs::snapshot(&target)?;
                if !current.directory {
                    return Err(format!(
                        "Restore destination occupied: {}",
                        target.display()
                    ));
                }
                existing.push(current);
            }
            _ => {
                return Err(format!(
                    "Restore destination occupied or inaccessible: {}",
                    target.display()
                ))
            }
        }
    }
    Ok(RestoreReview {
        source: source.to_owned(),
        destination,
        nodes,
        existing,
        source_anchors,
        destination_anchors,
    })
}

pub fn restore_reviewed(review: &RestoreReview) -> Result<PathBuf> {
    let _source = windows_fs::pin_ancestors(&review.source_anchors)?;
    let _destination = windows_fs::pin_ancestors(&review.destination_anchors)?;
    let folder = receipt_root(&review.source)?;
    let receipt = windows_fs::snapshot(folder)?;
    let physical_staging = folder
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.contains("-appdata-"))
        .map(|_| folder);
    let validate = || {
        if windows_fs::tree_snapshot(&review.source)? != review.nodes {
            return Err("Recovery contents changed after review".into());
        }
        Ok(())
    };
    if review.nodes.len() == 1 && !review.nodes[0].directory {
        if physical_staging.is_some() {
            windows_fs::move_file_physical(&review.nodes[0], &review.destination, validate)?;
        } else {
            windows_fs::move_file(&review.nodes[0], &review.destination, validate)?;
        }
    } else {
        windows_fs::move_tree(
            &review.nodes,
            &review.source,
            &review.destination,
            &review.existing,
            validate,
            physical_staging,
        )?;
    }
    drop(_source);
    drop(_destination);
    let _ = windows_fs::remove_empty_recovery(&receipt);
    Ok(review.destination.clone())
}
