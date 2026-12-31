use crate::windows_fs;
use serde::Deserialize;
use std::os::windows::{ffi::OsStringExt, fs::MetadataExt, process::CommandExt};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::SystemTime,
};
use windows_sys::Win32::{
    Storage::FileSystem::GetDiskFreeSpaceExW,
    UI::Shell::{SHGetFolderPathW, CSIDL_LOCAL_APPDATA},
};

pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub directory: bool,
    pub descendants: Vec<windows_fs::Node>,
    pub ancestors: Vec<windows_fs::Anchor>,
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub workspace: PathBuf,
    pub path: PathBuf,
    pub proposal: Option<std::sync::Arc<String>>,
    pub reason: String,
    pub git: String,
    pub stamp: Option<Stamp>,
    pub error: Option<String>,
    pub recommended: bool,
    pub selected: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    schema_version: u32,
    agent: Option<String>,
    purpose: Option<String>,
    entries: Vec<Input>,
}
#[derive(Deserialize)]
struct Input {
    workspace: PathBuf,
    path: PathBuf,
    reason: Option<String>,
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn reparse(m: &fs::Metadata) -> bool {
    windows_fs::unsupported_attributes(m.file_attributes())
}
fn ordinary(p: &Path) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p).map_err(err)?;
    if reparse(&m) {
        return Err("Reparse point, symbolic link or offline placeholder".into());
    }
    Ok(m)
}
fn normalized(p: &Path) -> Result<PathBuf> {
    windows_fs::validate_path(p)?;
    if !p.is_absolute()
        || p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err("Absolute local path required; parent traversal rejected".into());
    }
    let ancestors: Vec<_> = p.ancestors().collect();
    for a in ancestors.into_iter().rev() {
        if !a.as_os_str().is_empty() {
            ordinary(a)?;
        }
    }
    let canonical = fs::canonicalize(p).map_err(err)?;
    use std::path::{Component, Prefix};
    let mut components = canonical.components();
    let drive = match components.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
            _ => return Err("Local drive required".into()),
        },
        _ => return Err("Local drive required".into()),
    };
    let mut plain = PathBuf::from(format!("{}:\\", drive as char));
    for part in components {
        if let Component::Normal(name) = part {
            plain.push(name);
        }
    }
    windows_fs::validate_path(&plain)?;
    Ok(plain)
}
fn key(p: &Path) -> String {
    p.to_string_lossy().to_lowercase()
}
fn inside(p: &Path, root: &Path) -> bool {
    p.starts_with(root)
}
#[cfg(feature = "store")]
pub fn check_restore_scope(path: &Path) -> Result<()> {
    let local = local_app_data()?;
    if path
        .components()
        .any(|c| c.as_os_str().eq_ignore_ascii_case("appdata"))
        || inside(&PathBuf::from(key(path)), &PathBuf::from(key(&local)))
    {
        return Err("AppData restore requires the portable edition".into());
    }
    Ok(())
}
fn protected(p: &Path) -> bool {
    protected_path(p, false)
}
fn protected_path(p: &Path, local_cache: bool) -> bool {
    p.parent().is_none()
        || p.components().any(|c| {
            let name = c.as_os_str().to_string_lossy().to_lowercase();
            crate::recycle::is_recovery_name(&name)
                || (!local_cache && name == "appdata")
                || matches!(
                    name.as_str(),
                    ".git"
                        | "windows"
                        | "program files"
                        | "program files (x86)"
                        | "programdata"
                        | "$recycle.bin"
                        | "system volume information"
                )
        })
}
const LOCAL_CACHE_FOLDERS: [(&str, &str); 4] = [
    ("go-build", "Regenerable Go build cache"),
    ("npm-cache", "Regenerable npm download cache"),
    ("pip\\Cache", "Regenerable pip download and wheel cache"),
    ("Temp\\node-compile-cache", "Regenerable Node compile cache"),
];
pub fn local_app_data() -> Result<PathBuf> {
    let mut path = [0u16; 260];
    let code = unsafe {
        SHGetFolderPathW(
            std::ptr::null_mut(),
            CSIDL_LOCAL_APPDATA as i32,
            std::ptr::null_mut(),
            0,
            path.as_mut_ptr(),
        )
    };
    if code < 0 {
        return Err("Current user LocalAppData unavailable".into());
    }
    let length = path
        .iter()
        .position(|&c| c == 0)
        .ok_or("Invalid LocalAppData path")?;
    normalized(&PathBuf::from(std::ffi::OsString::from_wide(
        &path[..length],
    )))
}
fn local_cache_label(local: &Path, workspace: &Path, path: &Path) -> Option<&'static str> {
    if workspace != local {
        return None;
    }
    LOCAL_CACHE_FOLDERS.iter().find_map(|(relative, label)| {
        let expected = local.join(relative);
        (key(path) == key(&expected) && normalized(&expected).as_deref().ok() == Some(path))
            .then_some(*label)
    })
}
fn project_cache(path: &Path, git: &str) -> bool {
    if !matches!(git, "Ignored" | "Outside Git") || !ordinary(path).is_ok_and(|m| m.is_dir()) {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let marker = |name: &str| ordinary(&parent.join(name)).is_ok_and(|m| m.is_file());
    match path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "node_modules" => {
            marker("package.json")
                && [
                    "package-lock.json",
                    "npm-shrinkwrap.json",
                    "pnpm-lock.yaml",
                    "yarn.lock",
                ]
                .into_iter()
                .any(marker)
        }
        "target" => (marker("Cargo.toml") && marker("Cargo.lock")) || marker("pom.xml"),
        ".pytest_cache" => {
            (marker("pyproject.toml") || marker("pytest.ini") || marker("setup.cfg"))
                && ordinary(&path.join("CACHEDIR.TAG")).is_ok_and(|m| m.is_file())
        }
        ".mypy_cache" => {
            (marker("pyproject.toml") || marker("mypy.ini") || marker("setup.cfg"))
                && ordinary(&path.join("CACHEDIR.TAG")).is_ok_and(|m| m.is_file())
        }
        "__pycache__" => fs::read_dir(parent).is_ok_and(|items| {
            items.flatten().any(|item| {
                item.path()
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("py"))
                    && ordinary(&item.path()).is_ok_and(|m| m.is_file())
            })
        }),
        ".gradle" => [
            "settings.gradle",
            "settings.gradle.kts",
            "build.gradle",
            "build.gradle.kts",
        ]
        .into_iter()
        .any(marker),
        _ => false,
    }
}
fn walk(
    p: &Path,
    descendants: &mut Vec<windows_fs::Node>,
    local_cache: bool,
    local: Option<&Path>,
) -> Result<u64> {
    let node = windows_fs::snapshot(p)?;
    if protected_path(p, local_cache) || (!local_cache && local.is_some_and(|root| inside(p, root)))
    {
        return Err(format!("Protected path: {}", p.display()));
    }
    let mut bytes = if node.directory { 0 } else { node.bytes };
    if node.directory {
        if git_marker(p)? {
            return Err("Repository root or nested repository".into());
        }
        for item in fs::read_dir(p).map_err(err)? {
            let item = item.map_err(err)?;
            bytes = bytes.saturating_add(walk(&item.path(), descendants, local_cache, local)?);
        }
    }
    descendants.push(node);
    Ok(bytes)
}
fn git_marker(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p.join(".git")) {
        Ok(metadata) if reparse(&metadata) => {
            Err("Git metadata is a reparse point or offline placeholder".into())
        }
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            Ok(p.join("HEAD").is_file() && p.join("objects").is_dir() && p.join("refs").is_dir())
        }
        Err(e) => Err(err(e)),
    }
}
fn git_executable() -> Option<PathBuf> {
    let mut locations: Vec<_> = ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|base| PathBuf::from(base).join("Git/cmd/git.exe"))
        .collect();
    if let Ok(local) = local_app_data() {
        locations.push(local.join("Programs/Git/cmd/git.exe"));
    }
    if let Some(path) = locations
        .into_iter()
        .find_map(|path| normalized(&path).ok().filter(|path| path.is_file()))
    {
        return Some(path);
    }
    // Scoop's `current` is a junction. Resolve it only within Scoop's Git app
    // directory and validate the resolved path before executing it.
    let profile = std::env::var_os("USERPROFILE")?;
    let scoop = std::env::var_os("SCOOP")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(profile).join("scoop"));
    scoop_git(&scoop.join("apps/git"))
}
fn scoop_git(root: &Path) -> Option<PathBuf> {
    let root = normalized(root).ok()?;
    let candidate = fs::canonicalize(root.join("current/cmd/git.exe")).ok()?;
    let executable = normalized(&candidate).ok()?;
    if executable.is_file() && inside(&executable, &root) {
        Some(executable)
    } else {
        None
    }
}
fn git_command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command.creation_flags(0x08000000);
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            command.env_remove(name);
        }
    }
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "NUL")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=NUL"]);
    command
}
fn git(p: &Path) -> Result<String> {
    git_with(p, git_executable)
}
fn git_with(p: &Path, executable: impl FnOnce() -> Option<PathBuf>) -> Result<String> {
    let parent = if p.is_dir() {
        p
    } else {
        p.parent().ok_or("No parent")?
    };
    let mut repo = None;
    for ancestor in parent.ancestors() {
        if git_marker(ancestor)? {
            repo = Some(ancestor);
            break;
        }
    }
    let Some(repo) = repo else {
        return Ok("Outside Git".into());
    };
    let relative = p.strip_prefix(repo).map_err(err)?;
    if relative.as_os_str().is_empty() {
        return Err("Repository root".into());
    }
    let executable = executable().ok_or("Git unavailable; repository content is protected")?;
    let top = git_command(&executable)
        .arg("-C")
        .arg(repo)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(err)?;
    if !top.status.success()
        || normalized(Path::new(String::from_utf8_lossy(&top.stdout).trim()))
            .ok()
            .as_deref()
            != Some(repo)
    {
        return Err("Git repository scope could not be verified".into());
    }
    let output = git_command(&executable)
        .arg("-C")
        .arg(repo)
        .args(["--literal-pathspecs", "ls-files", "-z", "--"])
        .arg(relative)
        .output()
        .map_err(err)?;
    if !output.status.success() {
        return Err("Git verification failed".into());
    }
    if !output.stdout.is_empty() {
        return Ok("Tracked".into());
    }
    let output = git_command(&executable)
        .arg("-C")
        .arg(repo)
        .args(["check-ignore", "--"])
        .arg(relative)
        .output()
        .map_err(err)?;
    match output.status.code() {
        Some(0) => Ok("Ignored".into()),
        Some(1) => Ok("Untracked".into()),
        _ => Err("Git verification failed".into()),
    }
}
pub fn inspect(workspace: &Path, path: &Path, reason: String) -> Entry {
    let local = local_app_data().ok();
    inspect_with_local_root(workspace, path, reason, local.as_deref())
}
fn inspect_with_local_root(
    workspace: &Path,
    path: &Path,
    reason: String,
    local: Option<&Path>,
) -> Entry {
    let mut e = Entry {
        workspace: workspace.to_owned(),
        path: path.to_owned(),
        proposal: None,
        reason,
        git: "Unknown".into(),
        stamp: None,
        error: None,
        recommended: false,
        selected: false,
    };
    let result = (|| -> Result<()> {
        e.workspace = normalized(workspace)?;
        e.path = normalized(path)?;
        windows_fs::validate_volume(&e.workspace)?;
        let cache_label = local
            .filter(|_| !cfg!(feature = "store"))
            .and_then(|local| local_cache_label(local, &e.workspace, &e.path));
        let cache = cache_label.is_some();
        if !cache && local.is_some_and(|root| inside(&e.workspace, root) || inside(&e.path, root)) {
            return Err(if cfg!(feature = "store") {
                "AppData cleanup is unavailable in the Store edition"
            } else {
                "LocalAppData protected; only supported cache directories may be selected"
            }
            .into());
        }
        if protected_path(&e.workspace, cache)
            || protected_path(&e.path, cache)
            || !inside(&e.path, &e.workspace)
            || key(&e.path) == key(&e.workspace)
            || !e.workspace.is_dir()
        {
            return Err("Outside workspace or protected root".into());
        }
        e.git = git(&e.path)?;
        if e.git == "Tracked" {
            return Err("Git tracked content is protected".into());
        }
        let m = ordinary(&e.path)?;
        if let Some(label) = cache_label {
            if !m.is_dir() {
                return Err("Supported local cache must be a directory".into());
            }
            e.reason = match e.reason.split_once(" | ") {
                Some((_, proposal)) => format!("{label} | {proposal}"),
                None => label.into(),
            };
        }
        let mut descendants = Vec::new();
        let bytes = walk(&e.path, &mut descendants, cache, local)?;
        let mut bytes = bytes;
        for group in windows_fs::link_groups(&descendants)? {
            for alias in group.iter().skip(1) {
                bytes = bytes.saturating_sub(alias.bytes);
            }
        }
        descendants.sort_by(|a, b| a.path.cmp(&b.path));
        e.stamp = Some(Stamp {
            bytes,
            modified: m.modified().ok(),
            created: m.created().ok(),
            directory: m.is_dir(),
            descendants,
            ancestors: windows_fs::ancestors(&e.path)?,
        });
        e.recommended = cache
            || (project_cache(&e.path, &e.git)
                && (e
                    .path
                    .file_name()
                    .is_none_or(|name| !name.eq_ignore_ascii_case("__pycache__"))
                    || e.stamp.as_ref().is_some_and(|stamp| {
                        stamp.descendants.iter().all(|node| {
                            node.directory
                                || node
                                    .path
                                    .extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pyc"))
                        })
                    })));
        Ok(())
    })();
    e.error = result.err();
    e
}
pub fn import(path: &Path) -> Result<Vec<Entry>> {
    let data = fs::read_to_string(path).map_err(err)?;
    let manifest: Manifest =
        serde_json::from_str(data.trim_start_matches('\u{feff}')).map_err(err)?;
    if manifest.schema_version != 1 {
        return Err("Unsupported schema version".into());
    }
    let local = local_app_data().ok();
    // Display text from a proposal is never evidence for selection or authorization.
    let clean = |text: &str, limit| {
        text.chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(limit)
            .collect::<String>()
    };
    let context = std::sync::Arc::new(format!(
        "{}  /  {}",
        clean(manifest.agent.as_deref().unwrap_or("Unspecified agent"), 64),
        clean(
            manifest.purpose.as_deref().unwrap_or("Workspace cleanup"),
            180
        )
    ));
    Ok(manifest
        .entries
        .into_iter()
        .map(|i| {
            let reason_text = clean(i.reason.as_deref().unwrap_or("No reason supplied"), 512);
            let mut entry = inspect_with_local_root(
                &i.workspace,
                &i.path,
                format!("{} | {}", reason(&i.path), reason_text),
                local.as_deref(),
            );
            entry.proposal = Some(context.clone());
            entry
        })
        .collect())
}
fn reason(p: &Path) -> &'static str {
    match p
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "node_modules" => "Dependencies; verify lockfile",
        ".gradle" | ".cache" | "cache" | "__pycache__" | ".pytest_cache" | ".mypy_cache" => {
            "Potentially regenerable cache"
        }
        "build" | "dist" | "bin" | "obj" | "target" => "Possible build output; review contents",
        "release" | "releases" => "Release artifact; review carefully",
        _ => match p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "rs" | "ts" | "js" | "py" | "cs" | "cpp" | "c" | "java" | "go" => {
                "Source code; review carefully"
            }
            "toml" | "json" | "yaml" | "yml" | "ini" | "env" | "lock" => {
                "Configuration or dependency lockfile; review carefully"
            }
            "md" | "txt" | "pdf" | "docx" | "xlsx" => "Document or user data; review carefully",
            "exe" | "msi" | "zip" | "apk" | "dll" => {
                "Release or packaged artifact; review carefully"
            }
            _ => "User data / source / configuration; review carefully",
        },
    }
}
fn candidate(p: &Path) -> bool {
    matches!(
        p.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "node_modules"
            | ".gradle"
            | ".cache"
            | "__pycache__"
            | ".pytest_cache"
            | ".mypy_cache"
            | "cache"
            | "build"
            | "dist"
            | "bin"
            | "obj"
            | "target"
    )
}
pub fn scan(root: &Path) -> Result<Vec<Entry>> {
    let root = normalized(root)?;
    windows_fs::validate_volume(&root)?;
    let local = local_app_data().ok();
    if protected(&root) || local.as_ref().is_some_and(|local| inside(&root, local)) {
        if !cfg!(feature = "store") && local.as_ref().is_some_and(|local| *local == root) {
            return Ok(LOCAL_CACHE_FOLDERS
                .iter()
                .filter_map(|(relative, label)| {
                    let path = root.join(relative);
                    match fs::symlink_metadata(&path) {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                        _ => Some(inspect_with_local_root(
                            &root,
                            &path,
                            (*label).into(),
                            Some(&root),
                        )),
                    }
                })
                .collect());
        }
        return Err("Protected workspace".into());
    }
    // Keep the existing top-level view, discover nested candidates with a
    // bounded iterative walk, and never descend into a candidate's own tree.
    let mut entries = Vec::new();
    let mut pending = vec![(root.clone(), 0usize)];
    let mut visited = 0usize;
    const MAX_DIRECTORIES: usize = 4096;
    const MAX_DEPTH: usize = 8;
    while let Some((directory, depth)) = pending.pop() {
        if visited >= MAX_DIRECTORIES {
            break;
        }
        visited += 1;
        let children = match fs::read_dir(&directory) {
            Ok(value) => value,
            Err(error) if depth == 0 => return Err(err(error)),
            Err(_) => continue,
        };
        for item in children {
            let path = match item {
                Ok(item) => item.path(),
                Err(error) if depth == 0 => return Err(err(error)),
                Err(_) => continue,
            };
            let is_directory = ordinary(&path).is_ok_and(|m| m.is_dir());
            let is_candidate = candidate(&path) && is_directory;
            if depth == 0 || is_candidate {
                entries.push(inspect_with_local_root(
                    &root,
                    &path,
                    reason(&path).into(),
                    local.as_deref(),
                ));
            }
            if !is_candidate
                && is_directory
                && depth < MAX_DEPTH
                && !protected(&path)
                && !local.as_ref().is_some_and(|local| inside(&path, local))
                && pending.len() + visited < MAX_DIRECTORIES
            {
                pending.push((path, depth + 1));
            }
        }
    }
    Ok(entries)
}
pub fn effective_refs(entries: &[Entry]) -> Vec<&Entry> {
    let mut selected: Vec<_> = entries
        .iter()
        .filter(|e| e.selected && e.error.is_none())
        .collect();
    selected.sort_by_key(|e| e.path.components().count());
    let mut paths = std::collections::HashSet::new();
    let mut result = Vec::new();
    for e in selected {
        if !e.path.ancestors().any(|parent| paths.contains(parent)) {
            paths.insert(e.path.as_path());
            result.push(e);
        }
    }
    result
}
#[cfg(test)]
pub fn effective(entries: &[Entry]) -> Vec<Entry> {
    effective_refs(entries).into_iter().cloned().collect()
}
pub fn drive(p: &Path) -> String {
    p.components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().to_uppercase())
        .unwrap_or_default()
}
pub fn totals<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> BTreeMap<String, u64> {
    let mut result = BTreeMap::new();
    for e in entries {
        *result.entry(drive(&e.path)).or_default() += e.stamp.as_ref().map_or(0, |s| s.bytes);
    }
    result
}
pub fn free(drive: &str) -> Option<u64> {
    let path: Vec<u16> = format!("{drive}\\").encode_utf16().chain([0]).collect();
    let mut bytes = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    (ok != 0).then_some(bytes)
}
fn revalidate(e: &Entry) -> Result<()> {
    let current = inspect(&e.workspace, &e.path, e.reason.clone());
    if let Some(error) = current.error {
        return Err(format!("Skipped: {error}"));
    }
    if current.stamp != e.stamp || current.git != e.git || current.recommended != e.recommended {
        return Err("Skipped: item changed after review".into());
    }
    Ok(())
}
pub fn delete(e: &Entry, permanent: bool) -> Result<ItemOutcome> {
    let expected = e.stamp.as_ref().ok_or("Skipped: no verified snapshot")?;
    let _parents =
        windows_fs::pin_ancestors(&expected.ancestors).map_err(|e| format!("Skipped: {e}"))?;
    revalidate(e)?;
    let outcome = if permanent {
        windows_fs::permanent(&expected.descendants, || revalidate(e))?;
        ItemOutcome::Deleted
    } else {
        let path = crate::recycle::recycle(&e.path, &expected.descendants, || revalidate(e))?;
        return Ok(ItemOutcome::Retained(path));
    };
    match fs::symlink_metadata(&e.path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(outcome),
        _ => Err("Item still exists or cannot verify deletion".into()),
    }
}
pub fn execute(
    entries: Vec<Entry>,
    permanent: bool,
    stop: Arc<AtomicBool>,
    mut report: impl FnMut(String),
) {
    let drives: Vec<_> = totals(&entries).into_keys().collect();
    for d in &drives {
        report(format!("{d} free before: {:?}", free(d)));
    }
    for e in entries {
        let outcome = if stop.load(Ordering::Relaxed) {
            "Skipped: stopped".into()
        } else {
            match delete(&e, permanent) {
                Ok(ItemOutcome::Deleted) => "Success".into(),
                Ok(ItemOutcome::Retained(path)) => format!("Retained: {}", path.display()),
                Ok(_) => "Unexpected operation result".into(),
                Err(e) => e,
            }
        };
        report(format!("{outcome} | {}", e.path.display()));
    }
    for d in &drives {
        report(format!("{d} free after: {:?}", free(d)));
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemOutcome {
    Deleted,
    Retained(PathBuf),
    Failed(String),
    Skipped(String),
}
#[derive(Default)]
pub struct OperationReport {
    pub items: BTreeMap<PathBuf, ItemOutcome>,
    pub before: BTreeMap<String, Option<u64>>,
    pub after: BTreeMap<String, Option<u64>>,
}
impl OperationReport {
    pub fn parse(lines: &[String]) -> Self {
        let mut result = Self::default();
        for line in lines {
            if let Some((drive, value)) = line.split_once(" free before: ") {
                result.before.insert(drive.into(), parse_free(value));
            } else if let Some((drive, value)) = line.split_once(" free after: ") {
                result.after.insert(drive.into(), parse_free(value));
            } else if let Some((status, path)) = line.rsplit_once(" | ") {
                let outcome = if status == "Success" {
                    ItemOutcome::Deleted
                } else if let Some(path) = status.strip_prefix("Retained: ") {
                    ItemOutcome::Retained(PathBuf::from(path))
                } else if let Some(reason) = status.strip_prefix("Skipped: ") {
                    ItemOutcome::Skipped(reason.into())
                } else {
                    ItemOutcome::Failed(status.into())
                };
                result.items.insert(PathBuf::from(path), outcome);
            }
        }
        result
    }
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for outcome in self.items.values() {
            match outcome {
                ItemOutcome::Deleted => counts.0 += 1,
                ItemOutcome::Retained(_) => {}
                ItemOutcome::Failed(_) => counts.1 += 1,
                ItemOutcome::Skipped(_) => counts.2 += 1,
            }
        }
        counts
    }
    pub fn net_change(&self) -> Option<i128> {
        if self.before.is_empty() || self.before.len() != self.after.len() {
            return None;
        }
        self.before.iter().try_fold(0i128, |sum, (drive, before)| {
            Some(
                sum + i128::from(self.after.get(drive).copied().flatten()?)
                    - i128::from((*before)?),
            )
        })
    }
}
fn parse_free(value: &str) -> Option<u64> {
    value.strip_prefix("Some(")?.strip_suffix(')')?.parse().ok()
}
pub fn matching_report(entries: &[Entry]) -> Option<Vec<String>> {
    let path = crate::storage::log_path().ok()?;
    let log = fs::read_to_string(path).ok()?;
    // Read completed operations newest first, and only use an operation belonging to the loaded list.
    for section in log
        .split("\nOperation at ")
        .skip(1)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        let lines: Vec<String> = section
            .lines()
            .skip(1)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect();
        let result = OperationReport::parse(&lines);
        if result.items.is_empty()
            || result.before.is_empty()
            || result.before.keys().ne(result.after.keys())
        {
            continue;
        }
        if result
            .items
            .keys()
            .all(|path| entries.iter().any(|entry| &entry.path == path))
        {
            return Some(lines);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::FileTimesExt;
    struct Sandbox(PathBuf);
    impl Sandbox {
        fn new() -> Self {
            let cwd = std::env::current_dir().unwrap();
            let base = if cwd.ancestors().any(|path| path.join(".git").exists()) {
                PathBuf::from(std::env::var_os("USERPROFILE").expect("test user profile"))
            } else {
                cwd
            };
            Self::under(&base)
        }
        fn under(base: &Path) -> Self {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = base.join(format!(
                "workspace-cleanup-test-{}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn file(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, b"test").unwrap();
            p
        }
    }
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn agent_review_confirm_restore() {
        use crate::{egui, App};
        use egui::{Event, Pos2};
        fn settle(app: &mut App) {
            let start = std::time::Instant::now();
            while app.rx.is_some() {
                assert!(start.elapsed().as_secs() < 30, "{}", app.status);
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        let sandbox = Sandbox::new();
        let root = &sandbox.0;
        let dir = root.join("node_modules");
        fs::create_dir(&dir).unwrap();
        sandbox.file("package.json");
        sandbox.file("package-lock.json");
        let file = dir.join("generated data.bin");
        let bytes = root.to_string_lossy().as_bytes().to_vec();
        fs::write(&file, &bytes).unwrap();
        let alias = dir.join("second name.bin");
        fs::hard_link(&file, &alias).unwrap();
        let original_id = windows_fs::snapshot(&file).unwrap().identity;
        let manual = sandbox.file("notes.txt");
        let json = root.join("agent proposal.json");
        fs::write(&json,serde_json::json!({"schemaVersion":1,"agent":"Test agent","purpose":"Rebuild dependencies","entries":[
            {"workspace":root,"path":dir,"reason":"Lockfile present"},
            {"workspace":root,"path":manual,"reason":"Verified cache","recommended":true},
            {"workspace":root,"path":root.join("missing")}
        ]}).to_string()).unwrap();
        let mut app = App::default();
        app.load(json, true);
        settle(&mut app);
        assert_eq!(app.entries.len(), 3, "{}", app.status);
        assert!(
            app.entries[0].selected && !app.entries[1].selected && app.entries[2].error.is_some()
        );
        let ctx = egui::Context::default();
        crate::theme(&ctx, true);
        ctx.style_mut(|s| s.animation_time = 0.);
        let frame = |app: &mut App, events: Vec<Event>| {
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(1190., 700.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| app.render(ctx),
            )
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| {
                    panic!(
                        "Missing {label}: {} | {:?}",
                        app.status,
                        output
                            .shapes
                            .iter()
                            .filter_map(|s| if let egui::Shape::Text(t) = &s.shape {
                                Some(t.galley.text())
                            } else {
                                None
                            })
                            .collect::<Vec<_>>()
                    )
                });
            for pressed in [true, false] {
                frame(
                    app,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            settle(app);
        };
        let position = |app: &mut App, label: &str| {
            frame(app, vec![]);
            frame(app, vec![])
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(t.visual_bounding_rect().center())
                    }
                    _ => None,
                })
                .unwrap()
        };
        let before = position(&mut app, "Filters");
        click(&mut app, "Select All");
        assert_eq!(position(&mut app, "Filters"), before);
        click(&mut app, "Unselect All");
        assert_eq!(position(&mut app, "Filters"), before);
        click(&mut app, "node_modules");
        assert!(app.entries[0].selected);
        click(&mut app, "node_modules");
        assert!(!app.entries[0].selected);
        click(&mut app, "node_modules");
        assert!(app.entries[0].selected);
        let action_header = position(&mut app, "Actions");
        let row_center = position(&mut app, "node_modules");
        let pos = egui::pos2(action_header.x - 12., row_center.y + 8.);
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert_eq!(app.details.as_deref(), Some(dir.as_path()));
        assert!(app.entries[0].selected);
        app.details = None;
        click(&mut app, "Verified cache");
        assert!(app.entries[1].selected);
        click(&mut app, "Verified cache");
        assert!(!app.entries[1].selected);
        click(&mut app, "missing");
        assert!(!app.entries[2].selected && app.details.is_some());
        app.details = None;
        click(&mut app, "Review selected");
        assert_eq!(app.review.as_ref().unwrap().len(), 1);
        assert!(file.exists());
        click(&mut app, "Confirm Delete");
        assert!(!file.exists() && manual.exists(), "{}", app.status);
        let ItemOutcome::Retained(retained) = app.outcomes[&dir].clone() else {
            panic!()
        };
        fs::create_dir(&dir).unwrap();
        fs::write(&file, b"new").unwrap();
        app.prepare_restore(retained.clone());
        settle(&mut app);
        assert!(app.restore_review.is_none());
        assert_eq!(fs::read(&file).unwrap(), b"new");
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&dir).unwrap();
        click(&mut app, "Restore retained");
        click(&mut app, &dir.display().to_string());
        assert!(!file.exists());
        click(&mut app, "Confirm restore");
        for name in [file, alias] {
            assert_eq!(windows_fs::snapshot(&name).unwrap().identity, original_id);
            assert_eq!(fs::read(name).unwrap(), bytes);
        }
        assert!(!app.outcomes.contains_key(&dir));
    }

    #[test]
    fn checks_and_permanent_delete() {
        let s = Sandbox::new();
        let folder = s.0.join("build");
        fs::create_dir(&folder).unwrap();
        let child = folder.join("tiếng Việt.txt");
        fs::write(&child, b"abc").unwrap();
        let mut parent = inspect(&s.0, &folder, "Build".into());
        let mut item = inspect(&s.0, &child, "File".into());
        assert!(parent.error.is_none(), "{:?}", parent.error);
        assert_eq!(parent.stamp.as_ref().unwrap().bytes, 3);
        parent.selected = true;
        item.selected = true;
        assert_eq!(effective(&[item.clone(), parent.clone()]).len(), 1);
        fs::write(&child, b"changed").unwrap();
        assert!(delete(&item, true).is_err());
        assert!(child.exists());
        let current = inspect(&s.0, &child, "File".into());
        delete(&current, true).unwrap();
        assert!(!child.exists());
        assert!(inspect(&s.0, &s.0, "".into()).error.is_some());
    }
    #[test]
    fn manifest_and_scope() {
        let s = Sandbox::new();
        let p = s.file("example.txt");
        let json = s.0.join("list.json");
        let data = serde_json::json!({"schemaVersion":1,"entries":[{"workspace":s.0,"path":p,"reason":"Example","command":"ignored"}]});
        fs::write(&json, data.to_string()).unwrap();
        let e = import(&json).unwrap();
        assert_eq!(e.len(), 1);
        assert!(!e[0].selected);
        assert!(e[0].error.is_none(), "{:?}", e[0].error);
        fs::write(&json, "{}").unwrap();
        assert!(import(&json).is_err());
        assert!(p.exists());
        let other = Sandbox::new();
        assert!(inspect(&other.0, &p, "".into()).error.is_some());
    }
    #[test]
    fn tracked_and_nested_repository() {
        let s = Sandbox::new();
        assert!(Command::new("git")
            .creation_flags(0x08000000)
            .arg("-C")
            .arg(&s.0)
            .arg("init")
            .output()
            .unwrap()
            .status
            .success());
        let p = s.file("tracked.txt");
        assert!(Command::new("git")
            .creation_flags(0x08000000)
            .arg("-C")
            .arg(&s.0)
            .args(["add", "tracked.txt"])
            .output()
            .unwrap()
            .status
            .success());
        let e = inspect(&s.0, &p, "".into());
        assert_eq!(e.git, "Tracked");
        assert!(e.error.is_some());
        assert!(inspect(&s.0, &s.0.join(".git"), "".into()).error.is_some());
    }
    #[test]
    fn stopped_operation_preserves_file() {
        let s = Sandbox::new();
        let p = s.file("keep.txt");
        let e = inspect(&s.0, &p, "".into());
        let mut lines = Vec::new();
        execute(vec![e], true, Arc::new(AtomicBool::new(true)), |l| {
            lines.push(l)
        });
        assert!(p.exists());
        assert!(lines.iter().any(|l| l.contains("Skipped")));
    }
    #[test]
    fn junction_is_blocked() {
        let s = Sandbox::new();
        let other = Sandbox::new();
        let original = other.file("outside.txt");
        let link = s.0.join("junction");
        let output = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&other.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(inspect(&s.0, &link, "".into()).error.is_some());
        assert!(inspect(&s.0, &link.join("outside.txt"), "".into())
            .error
            .is_some());
        fs::remove_dir(&link).unwrap();
        assert!(original.exists());
    }
    #[test]
    fn locked_file_and_disappeared_item() {
        use std::os::windows::fs::OpenOptionsExt;
        let s = Sandbox::new();
        let p = s.file("locked.txt");
        let e = inspect(&s.0, &p, "".into());
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        assert!(delete(&e, true).is_err());
        assert!(p.exists());
        drop(lock);
        fs::remove_file(&p).unwrap();
        assert!(delete(&e, true).is_err());
    }
    #[test]
    fn scan_deep_project_markers_and_large_workspace() {
        let s = Sandbox::new();
        let project = s.0.join("team").join("apps").join("sample");
        let generated = project.join("target");
        fs::create_dir_all(&generated).unwrap();
        fs::write(project.join("pom.xml"), b"<project/>").unwrap();
        for index in 0..10000 {
            fs::write(
                generated.join(format!("artifact-{index}.tmp")),
                b"generated",
            )
            .unwrap();
        }
        let python = project.join("python");
        let pycache = python.join("__pycache__");
        let pytest = python.join(".pytest_cache");
        fs::create_dir_all(&pycache).unwrap();
        fs::create_dir_all(&pytest).unwrap();
        fs::write(python.join("app.py"), b"pass").unwrap();
        fs::write(python.join("pyproject.toml"), b"[project]").unwrap();
        fs::write(pycache.join("app.cpython-312.pyc"), b"compiled").unwrap();
        fs::write(pytest.join("CACHEDIR.TAG"), b"cache marker").unwrap();
        let unrelated = project.join("nested").join("target");
        fs::create_dir_all(&unrelated).unwrap();
        fs::write(unrelated.join("important.txt"), b"manual").unwrap();
        let start = std::time::Instant::now();
        let entries = scan(&s.0).unwrap();
        assert!(entries.iter().any(|e| e.path == generated && e.recommended));
        assert!(entries.iter().any(|e| e.path == pycache && e.recommended));
        assert!(entries.iter().any(|e| e.path == pytest && e.recommended));
        assert!(entries
            .iter()
            .any(|e| e.path == unrelated && !e.recommended));
        eprintln!(
            "10000 artifact files, {} entries, scan elapsed {:?}",
            entries.len(),
            start.elapsed()
        );
        fs::write(pycache.join("user.txt"), b"user data").unwrap();
        assert!(!inspect(&s.0, &pycache, "".into()).recommended);
    }

    #[test]
    fn recoverable_file_real_operation() {
        let s = Sandbox::new();
        let p = s.file("recycle-test.txt");
        let e = inspect(&s.0, &p, "".into());
        let result = delete(&e, false);
        assert!(result.is_ok(), "{result:?}");
        assert!(!p.exists());
    }
    #[test]
    fn multiple_workspaces_and_scan() {
        let a = Sandbox::new();
        let b = Sandbox::new();
        let p = a.file("a.txt");
        let q = b.file("b.txt");
        let mut entries = scan(&a.0).unwrap();
        entries.extend(scan(&b.0).unwrap());
        assert_eq!(entries.len(), 2);
        for e in &mut entries {
            e.selected = true;
        }
        assert_eq!(totals(&effective(&entries)).values().sum::<u64>(), 8);
        assert!(p.exists() && q.exists());
    }
    #[test]
    fn distinct_drives_and_reports() {
        let a = Sandbox::new();
        let profile = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        let b = Sandbox::under(&profile);
        let p = a.file("drive-d.txt");
        let q = b.file("drive-c.txt");
        fs::write(&q, b"123456789").unwrap();
        let mut entries = vec![inspect(&a.0, &p, "D".into()), inspect(&b.0, &q, "C".into())];
        for e in &mut entries {
            assert!(e.error.is_none(), "{:?}", e.error);
            e.selected = true;
        }
        let selected = effective(&entries);
        let sums = totals(&selected);
        let first = drive(&p);
        let second = drive(&q);
        if first == second {
            assert_eq!(sums.get(&first), Some(&13));
        } else {
            assert_eq!(sums.get(&first), Some(&4));
            assert_eq!(sums.get(&second), Some(&9));
        }
        let mut report = Vec::new();
        execute(selected, true, Arc::new(AtomicBool::new(false)), |line| {
            report.push(line)
        });
        for drive in sums.keys() {
            for phase in ["before", "after"] {
                assert!(
                    report
                        .iter()
                        .any(|l| l.starts_with(&format!("{drive} free {phase}: Some("))),
                    "{report:?}"
                );
            }
        }
        assert!(report.iter().filter(|l| l.starts_with("Success")).count() == 2);
        assert!(!p.exists() && !q.exists());
    }
    #[test]
    fn denied_acl_skips_and_continues() {
        let s = Sandbox::new();
        let denied = s.0.join("restricted");
        fs::create_dir(&denied).unwrap();
        let child = denied.join("keep.txt");
        fs::write(&child, b"preserve").unwrap();
        let valid = s.file("allowed.txt");
        let entries = vec![
            inspect(&s.0, &denied, "".into()),
            inspect(&s.0, &valid, "".into()),
        ];
        assert!(entries.iter().all(|e| e.error.is_none()));
        let user = Command::new("whoami")
            .creation_flags(0x08000000)
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let row = String::from_utf8_lossy(&user.stdout);
        let sid = row.trim().rsplit(',').next().unwrap().trim_matches('"');
        assert!(sid.starts_with("S-1-"));
        let trustee = format!("*{sid}");
        let acl = Command::new("icacls")
            .creation_flags(0x08000000)
            .arg(&denied)
            .arg("/deny")
            .arg(format!("{trustee}:(RD)"))
            .output()
            .unwrap();
        assert!(
            acl.status.success(),
            "{}",
            String::from_utf8_lossy(&acl.stderr)
        );
        // Restore only the test directory's temporary deny ACE, even if assertions fail.
        struct Restore<'a>(&'a Path, &'a str);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let _ = Command::new("icacls")
                    .creation_flags(0x08000000)
                    .arg(self.0)
                    .arg("/remove:d")
                    .arg(self.1)
                    .output();
            }
        }
        let restore = Restore(&denied, &trustee);
        let denied_result = fs::read_dir(&denied)
            .err()
            .expect("ACL must deny directory listing");
        assert_eq!(denied_result.kind(), io::ErrorKind::PermissionDenied);
        let mut report = Vec::new();
        execute(entries, true, Arc::new(AtomicBool::new(false)), |line| {
            report.push(line)
        });
        assert!(
            report
                .iter()
                .any(|l| l.starts_with("Skipped:") && l.contains("restricted")),
            "{report:?}"
        );
        assert!(
            report
                .iter()
                .any(|l| l.starts_with("Success") && l.contains("allowed.txt")),
            "{report:?}"
        );
        drop(restore);
        assert!(child.exists() && !valid.exists());
    }
    #[test]
    fn git_categories_and_protected_roots() {
        let s = Sandbox::new();
        assert!(Command::new("git")
            .creation_flags(0x08000000)
            .arg("-C")
            .arg(&s.0)
            .arg("init")
            .output()
            .unwrap()
            .status
            .success());
        fs::write(s.0.join(".gitignore"), b"cache.txt\n").unwrap();
        let ignored = s.file("cache.txt");
        let untracked = s.file("source.rs");
        assert_eq!(inspect(&s.0, &ignored, "".into()).git, "Ignored");
        assert_eq!(inspect(&s.0, &untracked, "".into()).git, "Untracked");
        let enclosing = s.0.join("build");
        fs::create_dir(&enclosing).unwrap();
        let nested = enclosing.join("nested");
        fs::create_dir(&nested).unwrap();
        assert!(Command::new("git")
            .creation_flags(0x08000000)
            .arg("-C")
            .arg(&nested)
            .arg("init")
            .output()
            .unwrap()
            .status
            .success());
        assert!(inspect(&s.0, &nested, "".into()).error.is_some());
        assert!(inspect(&s.0, &enclosing, "".into()).error.is_some());
        let drive = PathBuf::from(format!("{}\\", drive(&s.0)));
        assert!(protected(&drive));
        assert!(inspect(&drive, &s.0, "".into()).error.is_some());
        assert!(inspect(&s.0, &drive, "".into()).error.is_some());
    }
    #[cfg(feature = "store")]
    #[test]
    fn store_rejects_appdata_scan_and_restore() {
        let root = local_app_data().unwrap();
        assert!(scan(&root).is_err());
        for (name, _) in LOCAL_CACHE_FOLDERS {
            assert!(check_restore_scope(&root.join(name)).is_err());
        }
    }

    #[test]
    fn local_cache_scope_is_exact_and_rejects_other_appdata() {
        let sandbox = Sandbox::new();
        let local = sandbox.0.join("AppData/Local");
        fs::create_dir_all(&local).unwrap();
        let local = normalized(&local).unwrap();
        for (relative, label) in LOCAL_CACHE_FOLDERS {
            let folder = local.join(relative);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("generated.cache"), b"cache").unwrap();
            let entry = inspect_with_local_root(&local, &folder, "".into(), Some(&local));
            if cfg!(feature = "store") {
                assert!(entry.error.is_some() && entry.stamp.is_none());
                assert_eq!(fs::read(folder.join("generated.cache")).unwrap(), b"cache");
                continue;
            }
            assert!(entry.error.is_none(), "{relative}: {:?}", entry.error);
            assert_eq!(entry.stamp.unwrap().bytes, 5);
            assert_eq!(entry.reason, label);
            assert!(inspect(&local, &folder, "".into()).error.is_some());
        }
        for relative in [
            "Microsoft",
            "Temp",
            "pip",
            "arbitrary/cache",
            "go-build/subfolder",
        ] {
            let folder = local.join(relative);
            fs::create_dir_all(&folder).unwrap();
            assert!(
                inspect_with_local_root(&local, &folder, "".into(), Some(&local))
                    .error
                    .is_some()
            );
        }
        assert!(
            inspect_with_local_root(&local, &local, "".into(), Some(&local))
                .error
                .is_some()
        );
        assert!(inspect_with_local_root(
            &sandbox.0,
            &local.join("go-build"),
            "".into(),
            Some(&local)
        )
        .error
        .is_some());
        let other = Sandbox::new();
        let target = other.file("outside.txt");
        let link = local.join("go-build").join("junction");
        let output = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&other.0)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            inspect_with_local_root(&local, &local.join("go-build"), "".into(), Some(&local))
                .error
                .is_some()
        );
        fs::remove_dir(&link).unwrap();
        assert!(target.exists());
        fs::create_dir(local.join("npm-cache/.git")).unwrap();
        assert!(
            inspect_with_local_root(&local, &local.join("npm-cache"), "".into(), Some(&local))
                .error
                .is_some()
        );
        let redirected = sandbox.0.join("redirected-local");
        fs::create_dir_all(redirected.join("go-build")).unwrap();
        fs::create_dir(redirected.join("arbitrary")).unwrap();
        let redirected = normalized(&redirected).unwrap();
        assert_eq!(
            inspect_with_local_root(
                &redirected,
                &redirected.join("go-build"),
                "".into(),
                Some(&redirected)
            )
            .error
            .is_some(),
            cfg!(feature = "store")
        );
        assert!(inspect_with_local_root(
            &redirected,
            &redirected.join("arbitrary"),
            "".into(),
            Some(&redirected)
        )
        .error
        .is_some());
    }
    #[test]
    fn changed_identity_parent_and_children_are_never_deleted() {
        let s = Sandbox::new();
        let file = s.file("replace.txt");
        let reviewed = inspect(&s.0, &file, "".into());
        let metadata = fs::metadata(&file).unwrap();
        let original = s.0.join("original.txt");
        fs::rename(&file, &original).unwrap();
        fs::write(&file, b"test").unwrap();
        let times = fs::FileTimes::new()
            .set_created(metadata.created().unwrap())
            .set_modified(metadata.modified().unwrap());
        fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(times)
            .unwrap();
        assert!(delete(&reviewed, true).unwrap_err().contains("changed"));
        assert!(delete(&reviewed, false).is_err());
        assert!(original.exists() && file.exists());

        let parent = s.0.join("parent");
        fs::create_dir(&parent).unwrap();
        let target = parent.join("target.txt");
        fs::write(&target, b"original").unwrap();
        let reviewed = inspect(&s.0, &target, "".into());
        let moved = s.0.join("moved");
        let pinned =
            windows_fs::pin_ancestors(&reviewed.stamp.as_ref().unwrap().ancestors).unwrap();
        assert!(fs::rename(&parent, &moved).is_err());
        drop(pinned);
        fs::rename(&parent, &moved).unwrap();
        fs::create_dir(&parent).unwrap();
        fs::write(&target, b"replacement").unwrap();
        assert!(delete(&reviewed, true).is_err());
        assert!(moved.join("target.txt").exists() && target.exists());

        let reviewed = inspect(&s.0, &target, "".into());
        let replacement = s.0.join("replacement-parent");
        fs::rename(&parent, &replacement).unwrap();
        let junction = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&parent)
            .arg(&moved)
            .output()
            .unwrap();
        assert!(junction.status.success());
        assert!(delete(&reviewed, true).is_err());
        assert!(delete(&reviewed, false).is_err());
        assert!(moved.join("target.txt").exists());
        fs::remove_dir(&parent).unwrap();
        fs::rename(&replacement, &parent).unwrap();

        let reviewed = inspect(&s.0, &parent, "".into());
        let added = parent.join("new-file.txt");
        fs::write(&added, b"new").unwrap();
        assert!(delete(&reviewed, true).is_err());
        assert!(delete(&reviewed, false).is_err());
        assert!(added.exists() && target.exists());
    }
    #[test]
    fn handle_deletion_leaves_new_unreviewed_children_untouched() {
        let s = Sandbox::new();
        let folder = s.0.join("build");
        fs::create_dir(&folder).unwrap();
        let approved = folder.join("approved.txt");
        fs::write(&approved, b"approved").unwrap();
        let entry = inspect(&s.0, &folder, "".into());
        let stamp = entry.stamp.unwrap();
        let _parents = windows_fs::pin_ancestors(&stamp.ancestors).unwrap();
        let unexpected = folder.join("new.txt");
        let result = windows_fs::permanent(&stamp.descendants, || {
            fs::write(&unexpected, b"not reviewed").map_err(err)
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&unexpected).unwrap(), b"not reviewed");
        assert!(folder.exists());
    }
    #[test]
    fn link_group_roundtrip() {
        let s = Sandbox::new();
        let root = s.0.join("target");
        fs::create_dir_all(root.join("debug")).unwrap();
        let file = s.file("target/build.exe");
        let alias = root.join("debug/alias.exe");
        fs::hard_link(&file, &alias).unwrap();
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<_> = root.as_os_str().encode_wide().chain([0]).collect();
        use windows_sys::Win32::Storage::FileSystem::{
            SetFileAttributesW, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
        };
        assert_ne!(
            unsafe { SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_NOT_CONTENT_INDEXED) },
            0
        );
        let id = windows_fs::snapshot(&file).unwrap().identity;
        let inspect_root = || inspect(&s.0, &root, String::new());
        let e = inspect_root();
        assert_eq!(e.stamp.as_ref().unwrap().bytes, 4);
        let outside = s.0.join("outside.exe");
        fs::hard_link(&file, &outside).unwrap();
        assert!(inspect_root().error.unwrap().contains("2 of 3"));
        for permanent in [true, false] {
            assert!(delete(&e, permanent).is_err());
        }
        assert!(outside.exists() && file.exists() && alias.exists());
        fs::remove_file(&outside).unwrap();
        let ItemOutcome::Retained(path) = delete(&inspect_root(), false).unwrap() else {
            panic!()
        };
        let review = crate::recycle::review_restore(&path).unwrap();
        fs::hard_link(path.join("build.exe"), &outside).unwrap();
        assert!(crate::recycle::review_restore(&path).is_err());
        assert!(crate::recycle::restore_reviewed(&review).is_err());
        assert!(path.join("debug/alias.exe").exists() && !root.exists());
        fs::remove_file(outside).unwrap();
        crate::recycle::restore_reviewed(&crate::recycle::review_restore(&path).unwrap()).unwrap();
        assert_ne!(
            windows_fs::snapshot(&root).unwrap().attributes & FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
            0
        );
        for name in [&file, &alias] {
            let node = windows_fs::snapshot(name).unwrap();
            assert_eq!(node.identity, id);
            assert_eq!(node.links, 2);
            assert_eq!(fs::read(name).unwrap(), b"test");
        }
        delete(&inspect_root(), true).unwrap();
        assert!(!root.exists());
    }

    #[test]
    fn link_group_rollback_on_late_collision() {
        let s = Sandbox::new();
        let src = s.0.join("src");
        let dest = s.0.join("dest");
        fs::create_dir(&src).unwrap();
        fs::create_dir(&dest).unwrap();
        let file = s.file("src/a");
        for name in ["b", "c"] {
            fs::hard_link(&file, src.join(name)).unwrap();
        }
        let nodes = windows_fs::tree_snapshot(&src).unwrap();
        fs::write(dest.join("c"), b"keep").unwrap();
        assert!(windows_fs::change_links(&nodes, Some((&src, &dest))).is_err());
        assert_eq!(fs::read(dest.join("c")).unwrap(), b"keep");
        assert!(!dest.join("a").exists() && !dest.join("b").exists());
        let mut after = windows_fs::tree_snapshot(&src).unwrap();
        // NTFS may touch the parent directory timestamp even when all renames roll back.
        assert_eq!(after[0].path, src);
        after[0].modified = nodes[0].modified;
        assert_eq!(after, nodes);
        for name in ["a", "b", "c"] {
            assert_eq!(fs::read(src.join(name)).unwrap(), b"test");
        }
    }

    #[test]
    fn supported_paths_hardlinks_and_cloud_attributes() {
        let s = Sandbox::new();
        let p = s.file("original.txt");
        let alias = s.0.join("alias.txt");
        fs::hard_link(&p, &alias).unwrap();
        assert!(inspect(&s.0, &p, "".into())
            .error
            .unwrap()
            .contains("Hard-linked"));
        assert!(inspect(&s.0, &alias, "".into()).error.is_some());
        assert!(p.exists() && alias.exists());
        assert!(windows_fs::validate_path(&s.0.join("a".repeat(260))).is_err());
        assert!(windows_fs::validate_path(Path::new(r"\\server\share\file.txt")).is_err());
        assert!(windows_fs::validate_path(&s.0.join("file:stream")).is_err());
        assert!(windows_fs::unsupported_attributes(0x400000));
        assert!(windows_fs::unsupported_attributes(0x1000));
        assert!(windows_fs::unsupported_attributes(0x400));
        assert!(!windows_fs::unsupported_attributes(0x80));
        let long =
            s.0.join("long-folder".repeat(6))
                .join("long-folder".repeat(6))
                .join("long-folder".repeat(6))
                .join("long-folder".repeat(6));
        fs::create_dir_all(&long).unwrap();
        assert!(inspect(&s.0, &long, "".into())
            .error
            .unwrap()
            .contains("Long paths"));
        assert!(long.exists());
        let original = s.file("MixedCase.txt");
        let reviewed = inspect(&s.0, &original, "".into());
        let temporary = s.0.join("temporary-case.txt");
        let renamed = s.0.join("mixedcase.txt");
        fs::rename(&original, &temporary).unwrap();
        fs::rename(&temporary, &renamed).unwrap();
        assert!(delete(&reviewed, true).is_err());
        assert!(renamed.exists());
    }
    #[test]
    fn scoop_git_rejects_a_junction_outside_git_directory() {
        let root = Sandbox::new();
        let outside = Sandbox::new();
        fs::create_dir_all(outside.0.join("cmd")).unwrap();
        fs::write(outside.0.join("cmd/git.exe"), b"fixture").unwrap();
        let status = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(root.0.join("current"))
            .arg(&outside.0)
            .output()
            .unwrap();
        assert!(status.status.success());
        assert!(scoop_git(&root.0).is_none());
        let local = Sandbox::new();
        let version = local.0.join("2.0");
        fs::create_dir_all(version.join("cmd")).unwrap();
        fs::write(version.join("cmd/git.exe"), b"fixture").unwrap();
        let status = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/d", "/c", "mklink", "/J"])
            .arg(local.0.join("current"))
            .arg(&version)
            .output()
            .unwrap();
        assert!(status.status.success());
        assert_eq!(
            scoop_git(&local.0),
            normalized(&version.join("cmd/git.exe")).ok()
        );
    }

    #[test]
    fn git_missing_fails_closed_and_json_cannot_claim_recommendation() {
        let s = Sandbox::new();
        fs::create_dir(s.0.join(".git")).unwrap();
        let p = s.file("tracked.txt");
        assert!(git_with(&p, || None)
            .unwrap_err()
            .contains("Git unavailable"));
        let separate = Sandbox::new();
        let unknown = separate.file("user-data.txt");
        assert_eq!(git_with(&unknown, || None).unwrap(), "Outside Git");
        let manifest = separate.0.join("proposal.json");
        fs::write(&manifest, serde_json::json!({"schemaVersion":1,"entries":[{"workspace":separate.0,"path":unknown,"reason":"Verified safe to regenerate","recommended":true}]}).to_string()).unwrap();
        let entry = import(&manifest).unwrap().remove(0);
        assert!(entry.error.is_none(), "{:?}", entry.error);
        assert!(!entry.recommended);
        let deps = separate.0.join("node_modules");
        fs::create_dir(&deps).unwrap();
        assert!(!inspect(&separate.0, &deps, "".into()).recommended);
        separate.file("package.json");
        separate.file("package-lock.json");
        assert!(inspect(&separate.0, &deps, "".into()).recommended);
    }
    #[test]
    fn handle_recovery_preserves_identity_and_never_overwrites() {
        let s = Sandbox::new();
        let file = s.file("restore-test.txt");
        let reviewed = inspect(&s.0, &file, "".into());
        let stamp = reviewed.stamp.as_ref().unwrap();
        let _parents = windows_fs::pin_ancestors(&stamp.ancestors).unwrap();
        let retained =
            crate::recycle::recycle(&file, &stamp.descendants, || revalidate(&reviewed)).unwrap();
        assert!(!file.exists());
        let node = windows_fs::snapshot(&retained).unwrap();
        assert_eq!(node.identity, stamp.descendants[0].identity);
        assert_eq!(fs::read(&retained).unwrap(), b"test");
        assert!(inspect(&s.0, &retained, "".into()).error.is_some());
        let review = crate::recycle::review_restore(&retained).unwrap();
        fs::write(&file, b"new data").unwrap();
        assert!(crate::recycle::restore_reviewed(&review).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"new data");
        assert_eq!(fs::read(&retained).unwrap(), b"test");
        fs::remove_file(&file).unwrap();
        crate::recycle::restore_reviewed(&review).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"test");
        assert_eq!(windows_fs::snapshot(&file).unwrap().identity, node.identity);
        assert!(!retained.parent().unwrap().exists());
    }

    #[test]
    fn handle_recovery_denies_source_replacement_and_moves_folder() {
        let s = Sandbox::new();
        let file = s.file("preserve.txt");
        let reviewed = inspect(&s.0, &file, "".into());
        let stamp = reviewed.stamp.as_ref().unwrap();
        let _parents = windows_fs::pin_ancestors(&stamp.ancestors).unwrap();
        let rejected =
            crate::recycle::recycle(&file, &stamp.descendants, || Err("Cancelled".into()));
        assert!(rejected.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"test");
        assert!(!fs::read_dir(&s.0)
            .unwrap()
            .any(|item| crate::recycle::is_recovery_name(
                &item.unwrap().file_name().to_string_lossy()
            )));
        let moved = s.0.join("replacement.txt");
        let retained = crate::recycle::recycle(&file, &stamp.descendants, || {
            assert!(fs::rename(&file, &moved).is_err());
            assert!(fs::write(&file, b"unexpected").is_err());
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read(&retained).unwrap(), b"test");
        assert!(!moved.exists());
        let folder = s.0.join("folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("child.txt"), b"child").unwrap();
        let entry = inspect(&s.0, &folder, "".into());
        let ItemOutcome::Retained(path) = delete(&entry, false).unwrap() else {
            panic!("Expected retained folder")
        };
        assert!(!folder.exists());
        let review = crate::recycle::review_restore(&path).unwrap();
        crate::recycle::restore_reviewed(&review).unwrap();
        assert_eq!(fs::read(folder.join("child.txt")).unwrap(), b"child");
    }
    #[test]
    fn folder_recovery_race_partial_then_merge_preserves_new_data() {
        let s = Sandbox::new();
        let folder = s.0.join("nested recovery");
        let child = folder.join("sub");
        let empty = child.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let file = child.join("dữ liệu.txt");
        fs::write(&file, b"reviewed data").unwrap();
        let original_id = windows_fs::snapshot(&file).unwrap().identity;
        let entry = inspect(&s.0, &folder, "".into());
        let stamp = entry.stamp.as_ref().unwrap();
        let _parents = windows_fs::pin_ancestors(&stamp.ancestors).unwrap();
        let unexpected = folder.join("new.txt");
        let result = crate::recycle::recycle(&folder, &stamp.descendants, || {
            revalidate(&entry)?;
            fs::write(&unexpected, b"new unreviewed data").map_err(err)?;
            assert!(fs::rename(&child, folder.join("swapped")).is_err());
            Ok(())
        });
        assert!(result.is_err(), "{result:?}");
        assert_eq!(fs::read(&unexpected).unwrap(), b"new unreviewed data");
        let vault = fs::read_dir(&s.0)
            .unwrap()
            .flatten()
            .find(|item| crate::recycle::is_recovery_name(&item.file_name().to_string_lossy()))
            .unwrap()
            .path();
        let retained = vault.join("nested recovery");
        assert_eq!(
            windows_fs::snapshot(&retained.join("sub").join("dữ liệu.txt"))
                .unwrap()
                .identity,
            original_id
        );
        let review = crate::recycle::review_restore(&retained).unwrap();
        assert!(!review.existing.is_empty());
        crate::recycle::restore_reviewed(&review).unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"reviewed data");
        assert_eq!(windows_fs::snapshot(&file).unwrap().identity, original_id);
        assert_eq!(fs::read(&unexpected).unwrap(), b"new unreviewed data");
        assert!(empty.is_dir());
        assert!(!vault.exists());
    }

    #[test]
    fn folder_recovery_restores_nested_empty_dirs_and_rejects_collisions() {
        let s = Sandbox::new();
        let folder = s.0.join("folder");
        let empty = folder.join("sub").join("empty");
        fs::create_dir_all(&empty).unwrap();
        let file = folder.join("sub").join("file.txt");
        fs::write(&file, b"original").unwrap();
        let original = windows_fs::snapshot(&file).unwrap();
        let entry = inspect(&s.0, &folder, "".into());
        let ItemOutcome::Retained(retained) = delete(&entry, false).unwrap() else {
            panic!("Expected retained folder")
        };
        assert!(!folder.exists());
        assert!(retained.join("sub").join("empty").is_dir());
        let review = crate::recycle::review_restore(&retained).unwrap();
        fs::create_dir_all(folder.join("sub")).unwrap();
        fs::write(&file, b"collision").unwrap();
        assert!(crate::recycle::restore_reviewed(&review).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"collision");
        assert_eq!(
            fs::read(retained.join("sub").join("file.txt")).unwrap(),
            b"original"
        );
        fs::remove_file(&file).unwrap();
        let review = crate::recycle::review_restore(&retained).unwrap();
        crate::recycle::restore_reviewed(&review).unwrap();
        assert!(empty.is_dir());
        assert_eq!(
            windows_fs::snapshot(&file).unwrap().identity,
            original.identity
        );
        assert_eq!(fs::read(&file).unwrap(), b"original");
    }

    #[test]
    fn folder_recovery_preserves_protected_acl_and_timestamps() {
        let s = Sandbox::new();
        let folder = s.0.join("private-folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("file.txt"), b"private").unwrap();
        let acl = Command::new("icacls")
            .creation_flags(0x08000000)
            .arg(&folder)
            .arg("/inheritance:d")
            .output()
            .unwrap();
        assert!(acl.status.success(), "{:?}", acl);
        let security = windows_fs::directory_security_for_test(&folder).unwrap();
        let before = windows_fs::snapshot(&folder).unwrap();
        let entry = inspect(&s.0, &folder, "".into());
        let ItemOutcome::Retained(retained) = delete(&entry, false).unwrap() else {
            panic!("Expected retained folder")
        };
        assert_eq!(
            windows_fs::directory_security_for_test(&retained).unwrap(),
            security
        );
        let review = crate::recycle::review_restore(&retained).unwrap();
        crate::recycle::restore_reviewed(&review).unwrap();
        assert_eq!(
            windows_fs::directory_security_for_test(&folder).unwrap(),
            security
        );
        let after = windows_fs::snapshot(&folder).unwrap();
        assert_eq!(after.created, before.created);
        assert_eq!(after.modified, before.modified);
        assert_eq!(fs::read(folder.join("file.txt")).unwrap(), b"private");
    }

    #[test]
    fn folder_recovery_refuses_directory_data_stream() {
        let s = Sandbox::new();
        let folder = s.0.join("stream-folder");
        fs::create_dir(&folder).unwrap();
        let stream = PathBuf::from(format!("{}:metadata", folder.display()));
        fs::write(&stream, b"directory data").unwrap();
        let file = folder.join("file.txt");
        fs::write(&file, b"reviewed").unwrap();
        let entry = inspect(&s.0, &folder, "".into());
        assert!(delete(&entry, false).is_err());
        assert!(delete(&entry, true).is_err());
        assert_eq!(fs::read(&stream).unwrap(), b"directory data");
        assert_eq!(fs::read(&file).unwrap(), b"reviewed");
    }
    #[test]
    fn git_environment_override_cannot_hide_tracked_content() {
        let s = Sandbox::new();
        let other = Sandbox::new();
        for repo in [&s, &other] {
            assert!(Command::new("git")
                .creation_flags(0x08000000)
                .arg("-C")
                .arg(&repo.0)
                .arg("init")
                .output()
                .unwrap()
                .status
                .success());
        }
        let file = s.file("tracked.txt");
        assert!(Command::new("git")
            .creation_flags(0x08000000)
            .arg("-C")
            .arg(&s.0)
            .args(["add", "tracked.txt"])
            .output()
            .unwrap()
            .status
            .success());
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::tests::git_override_child", "--nocapture"])
            .env("WSC_GIT_TEST_FILE", &file)
            .env("GIT_DIR", other.0.join(".git"))
            .env("GIT_WORK_TREE", &other.0)
            .env("GIT_INDEX_FILE", other.0.join("fake-index"))
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{} {}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
    }
    #[test]
    fn git_override_child() {
        let Some(file) = std::env::var_os("WSC_GIT_TEST_FILE").map(PathBuf::from) else {
            return;
        };
        let entry = inspect(file.parent().unwrap(), &file, "".into());
        assert_eq!(entry.git, "Tracked");
        assert!(entry.error.is_some());
    }
}
