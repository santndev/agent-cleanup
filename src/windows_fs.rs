use crate::core::Result;
use std::{
    fs::{File, FileTimes, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    time::SystemTime,
};
use windows_sys::Win32::Storage::FileSystem::{
    CommitTransaction, CreateDirectoryExW, CreateFileTransactedW, CreateTransaction,
    FileDispositionInfo, FileIdInfo, FileRenameInfo, FileStreamInfo, GetDriveTypeW,
    GetFileInformationByHandle, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    GetVolumeInformationW, RollbackTransaction, SetFileInformationByHandle,
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
    FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STREAM_INFO,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertSecurityDescriptorToStringSecurityDescriptorW, GetSecurityInfo, SetSecurityInfo,
            SE_FILE_OBJECT,
        },
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, DACL_SECURITY_INFORMATION,
        GROUP_SECURITY_INFORMATION, LABEL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
        SE_DACL_PROTECTED, UNPROTECTED_DACL_SECURITY_INFORMATION,
    },
};

struct DirectorySecurity(PSECURITY_DESCRIPTOR);
impl Drop for DirectorySecurity {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}
const DIRECTORY_SECURITY: u32 = OWNER_SECURITY_INFORMATION
    | GROUP_SECURITY_INFORMATION
    | DACL_SECURITY_INFORMATION
    | LABEL_SECURITY_INFORMATION;
impl DirectorySecurity {
    fn read(file: &File) -> Result<Self> {
        let mut descriptor = std::ptr::null_mut();
        let code = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DIRECTORY_SECURITY,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        if code != 0 {
            return Err(format!(
                "Directory security unavailable: Windows error {code}"
            ));
        }
        Ok(Self(descriptor))
    }

    fn apply_dacl(&self, file: &File) -> Result<()> {
        let mut control = 0;
        let mut revision = 0;
        let mut present = 0;
        let mut defaulted = 0;
        let mut dacl = std::ptr::null_mut();
        if unsafe { GetSecurityDescriptorControl(self.0, &mut control, &mut revision) } == 0
            || unsafe { GetSecurityDescriptorDacl(self.0, &mut present, &mut dacl, &mut defaulted) }
                == 0
            || present == 0
        {
            return Err("Directory DACL cannot be reproduced".into());
        }
        let protection = if control & SE_DACL_PROTECTED != 0 {
            PROTECTED_DACL_SECURITY_INFORMATION
        } else {
            UNPROTECTED_DACL_SECURITY_INFORMATION
        };
        let result = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | protection,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if result != 0 {
            return Err(format!(
                "Directory DACL could not be applied: Windows error {result}"
            ));
        }
        Ok(())
    }

    fn text(&self) -> Result<Vec<u16>> {
        let mut value = std::ptr::null_mut();
        let mut length = 0;
        if unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                self.0,
                1,
                DIRECTORY_SECURITY,
                &mut value,
                &mut length,
            )
        } == 0
        {
            return Err(winerr());
        }
        let result = unsafe { std::slice::from_raw_parts(value, length as usize).to_vec() };
        unsafe {
            LocalFree(value.cast());
        }
        Ok(result)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Identity {
    volume: u64,
    id: [u8; 16],
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor {
    path: PathBuf,
    identity: Identity,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub path: PathBuf,
    pub identity: Identity,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub directory: bool,
    pub attributes: u32,
}
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn winerr() -> String {
    error(io::Error::last_os_error())
}

pub fn validate_path(path: &Path) -> Result<()> {
    if path.as_os_str().encode_wide().count() >= 260 {
        return Err("Long paths are not supported in this beta".into());
    }
    if !path.is_absolute()
        || !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    {
        return Err("Only absolute local drive paths are supported".into());
    }
    if path.components().any(|component| match component {
        Component::ParentDir => true,
        Component::Normal(name) => {
            let name = name.to_string_lossy();
            name.contains(':') || name.ends_with('.') || name.ends_with(' ')
        }
        _ => false,
    }) {
        return Err("Ambiguous path or alternate data stream is not supported".into());
    }
    Ok(())
}
pub fn validate_volume(path: &Path) -> Result<()> {
    validate_path(path)?;
    let root = path.ancestors().last().ok_or("Volume root unavailable")?;
    let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
    let drive_type = unsafe { GetDriveTypeW(wide.as_ptr()) };
    if drive_type != 3 {
        return Err("Only fixed local NTFS volumes are supported in this beta".into());
    }
    let mut filesystem = [0u16; 32];
    let ok = unsafe {
        GetVolumeInformationW(
            wide.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    };
    let end = filesystem
        .iter()
        .position(|&ch| ch == 0)
        .unwrap_or(filesystem.len());
    if ok == 0 || !supported_volume(drive_type, &String::from_utf16_lossy(&filesystem[..end])) {
        return Err("Only fixed local NTFS volumes are supported in this beta".into());
    }
    Ok(())
}
fn supported_volume(drive_type: u32, filesystem: &str) -> bool {
    // GetDriveTypeW returns 3 for a fixed local drive.
    drive_type == 3 && filesystem.eq_ignore_ascii_case("NTFS")
}
pub fn unsupported_attributes(attributes: u32) -> bool {
    attributes
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}
fn open(path: &Path, access: u32, share: u32) -> Result<File> {
    validate_path(path)?;
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(error)
}
fn node_from_handle(path: &Path, file: &File) -> Result<Node> {
    let meta = file.metadata().map_err(error)?;
    if unsupported_attributes(meta.file_attributes()) {
        return Err("Reparse point or offline placeholder".into());
    }
    let handle = file.as_raw_handle();
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle, &mut information) } == 0 {
        return Err(winerr());
    }
    if !meta.is_dir() && information.nNumberOfLinks != 1 {
        return Err("Hard-linked files are protected in this beta".into());
    }
    let mut id: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&mut id as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } == 0
    {
        return Err(winerr());
    }
    Ok(Node {
        path: path.to_owned(),
        identity: Identity {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        },
        bytes: meta.len(),
        modified: meta.modified().ok(),
        created: meta.created().ok(),
        directory: meta.is_dir(),
        attributes: meta.file_attributes(),
    })
}
pub fn snapshot(path: &Path) -> Result<Node> {
    validate_path(path)?;
    if unsupported_attributes(
        std::fs::symlink_metadata(path)
            .map_err(error)?
            .file_attributes(),
    ) {
        return Err("Reparse point or offline placeholder".into());
    }
    let file = open(
        path,
        FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )?;
    node_from_handle(path, &file)
}
pub fn same_volume(first: &Path, second: &Path) -> Result<bool> {
    Ok(snapshot(first)?.identity.volume == snapshot(second)?.identity.volume)
}
pub fn ancestors(path: &Path) -> Result<Vec<Anchor>> {
    let parents: Vec<_> = path.ancestors().skip(1).collect();
    parents
        .into_iter()
        .rev()
        .map(|parent| {
            let node = snapshot(parent)?;
            if !node.directory {
                return Err("Expected a directory ancestor".into());
            }
            Ok(Anchor {
                path: node.path,
                identity: node.identity,
            })
        })
        .collect()
}
pub fn pin_ancestors(expected: &[Anchor]) -> Result<Vec<File>> {
    let mut guards = Vec::with_capacity(expected.len());
    for node in expected {
        let file = open(
            &node.path,
            FILE_READ_ATTRIBUTES | FILE_READ_DATA,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
        )?;
        let current = node_from_handle(&node.path, &file)?;
        if !current.directory || current.identity != node.identity {
            return Err("Parent directory changed after review".into());
        }
        guards.push(file);
    }
    Ok(guards)
}
fn open_confirmed(node: &Node, write_sharing: bool) -> Result<File> {
    open_confirmed_inner(node, write_sharing, false)
}
fn open_confirmed_inner(node: &Node, write_sharing: bool, synchronize: bool) -> Result<File> {
    let share = if write_sharing {
        FILE_SHARE_READ | FILE_SHARE_WRITE
    } else {
        FILE_SHARE_READ
    };
    let access = FILE_READ_ATTRIBUTES
        | DELETE
        | if synchronize {
            windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE
        } else {
            0
        }
        | if node.directory {
            FILE_READ_DATA | READ_CONTROL
        } else {
            0
        };
    let file = open(&node.path, access, share)?;
    let current = node_from_handle(&node.path, &file)?;
    if current != *node {
        return Err(format!(
            "Item identity or properties changed: {}",
            node.path.display()
        ));
    }
    if current.attributes & FILE_ATTRIBUTE_READONLY != 0 {
        return Err("Read-only item is protected".into());
    }
    Ok(file)
}
/// Rename the already verified file, without replacing an existing destination.
/// Both source and destination ancestors are held by the caller.
fn rename_handle(file: &File, destination: &Path) -> Result<()> {
    rename_with_root(file, destination.as_os_str(), std::ptr::null_mut())
}

fn rename_to_physical_parent(file: &File, destination: &Path) -> Result<()> {
    let parent = destination.parent().ok_or("Missing destination parent")?;
    let parent_handle = open(
        parent,
        FILE_READ_ATTRIBUTES | FILE_READ_DATA,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )?;
    require_real_path(&parent_handle, parent)?;
    let name = destination.file_name().ok_or("Missing destination name")?;
    rename_with_root(file, name, parent_handle.as_raw_handle())
}

fn rename_with_root(
    file: &File,
    destination: &std::ffi::OsStr,
    root: windows_sys::Win32::Foundation::HANDLE,
) -> Result<()> {
    let name: Vec<u16> = destination.encode_wide().collect();
    let offset = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let length = offset + (name.len() + 1) * std::mem::size_of::<u16>();
    let mut buffer = vec![0usize; length.div_ceil(std::mem::size_of::<usize>())];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*info).RootDirectory = root;
        (*info).FileNameLength = (name.len() * 2) as u32;
        std::ptr::copy_nonoverlapping(name.as_ptr(), (*info).FileName.as_mut_ptr(), name.len());
        if !root.is_null() {
            #[repr(C)]
            struct IoStatus {
                status: isize,
                information: usize,
            }
            #[link(name = "ntdll")]
            extern "system" {
                fn NtSetInformationFile(
                    file: windows_sys::Win32::Foundation::HANDLE,
                    status: *mut IoStatus,
                    information: *mut std::ffi::c_void,
                    length: u32,
                    class: u32,
                ) -> i32;
                fn RtlNtStatusToDosError(status: i32) -> u32;
            }
            #[link(name = "kernel32")]
            extern "system" {
                fn WaitForSingleObject(
                    handle: windows_sys::Win32::Foundation::HANDLE,
                    milliseconds: u32,
                ) -> u32;
            }
            let mut io = IoStatus {
                status: 0,
                information: 0,
            };
            let mut status = NtSetInformationFile(
                file.as_raw_handle(),
                &mut io,
                info.cast(),
                length as u32,
                10,
            );
            if status == 0x103 {
                if WaitForSingleObject(file.as_raw_handle(), u32::MAX) != 0 {
                    return Err("Could not wait for pending directory-relative rename".into());
                }
                status = std::ptr::read_volatile(&io.status) as i32;
            }
            if status != 0 {
                return Err(format!(
                    "Directory-relative rename failed: Windows error {} (NTSTATUS {status:#x})",
                    RtlNtStatusToDosError(status)
                ));
            }
            return Ok(());
        }
        if SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            info.cast(),
            length as u32,
        ) == 0
        {
            return Err(winerr());
        }
    }
    Ok(())
}

fn require_real_path(file: &File, expected: &Path) -> Result<()> {
    let mut name = vec![0u16; 32768];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            name.len() as u32,
            0,
        )
    } as usize;
    if length == 0 || length >= name.len() {
        return Err("Cannot verify the physical destination path".into());
    }
    let path = String::from_utf16_lossy(&name[..length]);
    let actual = path.strip_prefix(r"\\?\").unwrap_or(&path);
    if !actual
        .trim_end_matches('\\')
        .eq_ignore_ascii_case(expected.to_string_lossy().trim_end_matches('\\'))
    {
        return Err(format!("Destination was redirected to {actual}"));
    }
    Ok(())
}

pub fn move_file(
    node: &Node,
    destination: &Path,
    before_move: impl FnOnce() -> Result<()>,
) -> Result<()> {
    move_file_inner(node, destination, before_move, false)
}
pub fn move_file_physical(
    node: &Node,
    destination: &Path,
    before_move: impl FnOnce() -> Result<()>,
) -> Result<()> {
    move_file_inner(node, destination, before_move, true)
}
fn move_file_inner(
    node: &Node,
    destination: &Path,
    before_move: impl FnOnce() -> Result<()>,
    require_physical: bool,
) -> Result<()> {
    if node.directory {
        return Err("Recoverable moves support files only".into());
    }
    validate_path(destination)?;
    validate_volume(destination)?;
    let file = open_confirmed_inner(node, false, require_physical)?;
    before_move()?;
    if require_physical {
        rename_to_physical_parent(&file, destination)?;
    } else {
        rename_handle(&file, destination)?;
    }
    if require_physical {
        if let Err(error) = require_real_path(&file, destination) {
            let rollback = rename_handle(&file, &node.path);
            return Err(format!("{error}; rollback: {rollback:?}"));
        }
    }
    // Verify the destination while the source identity handle still prevents replacement.
    if !snapshot(destination).is_ok_and(|current| current.identity == node.identity) {
        return Err(format!(
            "Rename completed but recovery destination could not be verified: {}",
            destination.display()
        ));
    }
    Ok(())
}
/// Copy directory structure and security before any file moves. Directories are
/// recreated, while the files within them retain their NTFS identities.
fn require_no_directory_streams(file: &File) -> Result<()> {
    let mut storage = [0usize; 64];
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStreamInfo,
            storage.as_mut_ptr().cast(),
            std::mem::size_of_val(&storage) as u32,
        )
    };
    if ok == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_HANDLE_EOF as i32) {
            return Ok(());
        }
        return Err(format!("Directory stream check failed: {error}"));
    }
    let first = unsafe { &*storage.as_ptr().cast::<FILE_STREAM_INFO>() };
    if first.StreamNameLength != 0 {
        return Err("Directory alternate data streams are protected".into());
    }
    Ok(())
}
fn clone_directory(
    node: &Node,
    source: &File,
    destination: &Path,
    allow_rename: bool,
) -> Result<(Node, File)> {
    require_no_directory_streams(source)?;
    let security = DirectorySecurity::read(source)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    let from: Vec<u16> = node.path.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    if unsafe { CreateDirectoryExW(from.as_ptr(), to.as_ptr(), &attributes) } == 0 {
        return Err(winerr());
    }
    let guard = open(
        destination,
        FILE_READ_ATTRIBUTES
            | FILE_READ_DATA
            | FILE_WRITE_ATTRIBUTES
            | READ_CONTROL
            | if allow_rename {
                DELETE | windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE
            } else {
                0
            },
        FILE_SHARE_READ | FILE_SHARE_WRITE,
    )?;
    let copy = node_from_handle(destination, &guard)?;
    require_no_directory_streams(&guard)?;
    if DirectorySecurity::read(&guard)?.text()? != security.text()? {
        let acl_handle = open(
            destination,
            WRITE_DAC | READ_CONTROL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | if allow_rename { FILE_SHARE_DELETE } else { 0 },
        )?;
        security.apply_dacl(&acl_handle)?;
    }
    if !copy.directory
        || copy.attributes != node.attributes
        || DirectorySecurity::read(&guard)?.text()? != security.text()?
    {
        return Err("Directory security could not be preserved".into());
    }
    Ok((copy, guard))
}

#[cfg(test)]
pub fn directory_security_for_test(path: &Path) -> Result<Vec<u16>> {
    let file = open(
        path,
        READ_CONTROL | FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    )?;
    DirectorySecurity::read(&file)?.text()
}

pub fn tree_snapshot(root: &Path) -> Result<Vec<Node>> {
    let mut nodes = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(path) = pending.pop() {
        let node = snapshot(&path)?;
        if node.directory {
            for item in std::fs::read_dir(&path).map_err(error)? {
                pending.push(item.map_err(error)?.path());
            }
        }
        nodes.push(node);
    }
    nodes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(nodes)
}

/// Move reviewed files one by one and dispose only empty, reviewed directories.
/// A concurrent new child can never be moved or recursively removed.
pub fn move_tree(
    nodes: &[Node],
    source: &Path,
    destination: &Path,
    existing: &[Node],
    validate: impl FnOnce() -> Result<()>,
    physical_staging: Option<&Path>,
) -> Result<()> {
    let mut order: Vec<_> = nodes.iter().collect();
    order.sort_by_key(|node| node.path.components().count());
    let mut dirs = Vec::new();
    for node in &order {
        let target = destination.join(node.path.strip_prefix(source).map_err(error)?);
        validate_path(&target)?;
        if node.directory {
            let guard = open(
                &node.path,
                FILE_READ_ATTRIBUTES | FILE_READ_DATA | READ_CONTROL,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
            )?;
            if node_from_handle(&node.path, &guard)? != **node
                || node.attributes & FILE_ATTRIBUTE_READONLY != 0
            {
                return Err("Reviewed directory changed".into());
            }
            dirs.push((*node, guard));
        } else {
            drop(open_confirmed(node, false)?);
        }
    }
    validate()?;
    for node in order.iter().filter(|node| !node.directory) {
        let target = destination.join(node.path.strip_prefix(source).map_err(error)?);
        match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => {
                return Err(format!(
                    "Restore destination occupied or inaccessible: {}",
                    target.display()
                ))
            }
        }
    }
    let existing: std::collections::BTreeMap<_, _> =
        existing.iter().map(|node| (&node.path, node)).collect();
    let mut mirrors = Vec::new();
    for (node, guard) in &dirs {
        let target = destination.join(node.path.strip_prefix(source).map_err(error)?);
        if let Some(reviewed) = existing.get(&target) {
            let mirror = open(
                &target,
                FILE_READ_ATTRIBUTES | FILE_READ_DATA | READ_CONTROL,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
            )?;
            let current = node_from_handle(&target, &mirror)?;
            if current.identity != reviewed.identity
                || !current.directory
                || DirectorySecurity::read(&mirror)?.text()?
                    != DirectorySecurity::read(guard)?.text()?
            {
                return Err(format!(
                    "Existing restore directory changed or has different security: {}",
                    target.display()
                ));
            }
            mirrors.push((current, mirror, false));
        } else {
            let staged = physical_staging.map(|parent| {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                parent.join(format!(
                    ".agentcleanup-dir-{}-{sequence}",
                    std::process::id()
                ))
            });
            let (mut copy, mirror) = clone_directory(
                node,
                guard,
                staged.as_deref().unwrap_or(&target),
                staged.is_some(),
            )
            .map_err(|e| format!("Copy directory {}: {e}", node.path.display()))?;
            if let Some(stage) = staged {
                rename_to_physical_parent(&mirror, &target)?;
                if let Err(error) = require_real_path(&mirror, &target) {
                    let rollback = rename_handle(&mirror, &stage);
                    return Err(format!("{error}; rollback: {rollback:?}"));
                }
                copy = node_from_handle(&target, &mirror)?;
            }
            mirrors.push((copy, mirror, true));
        }
    }
    for node in order.iter().filter(|node| !node.directory) {
        let target = destination.join(node.path.strip_prefix(source).map_err(error)?);
        move_file_inner(node, &target, || Ok(()), physical_staging.is_some())
            .map_err(|e| format!("Move file {}: {e}", node.path.display()))?;
    }
    // Copy original directory timestamps after populating the mirrors. Keep all
    // originals if security or metadata could not be preserved.
    for ((node, source_guard), (_, mirror, created)) in dirs.iter().zip(mirrors.iter()) {
        if DirectorySecurity::read(source_guard)?.text()?
            != DirectorySecurity::read(mirror)?.text()?
        {
            return Err("Directory security changed while transferring files".into());
        }
        if !created {
            continue;
        }
        let mut times = FileTimes::new();
        if let Some(created) = node.created {
            times = times.set_created(created);
        }
        if let Some(modified) = node.modified {
            times = times.set_modified(modified);
        }
        mirror.set_times(times).map_err(error)?;
    }
    for ((node, guard), (_, mirror, _)) in dirs.into_iter().zip(mirrors.iter()).rev() {
        let security = DirectorySecurity::read(mirror)?.text()?;
        drop(guard);
        remove_empty_transactional(node, |locked| {
            if DirectorySecurity::read(locked)?.text()? != security {
                return Err("Directory security changed before removal".into());
            }
            Ok(())
        })
        .map_err(|e| format!("Remove empty directory {}: {e}", node.path.display()))?;
    }
    Ok(())
}
/// Named NTFS streams have separate sharing modes. Use a short transaction for
/// directory disposition so stream creation cannot race the empty/stream checks.
/// If the filesystem does not support transaction locking, retain the directory.
pub fn remove_empty_recovery(expected: &Node) -> Result<()> {
    remove_empty_transactional(expected, |_| Ok(()))
}

fn remove_empty_transactional(
    expected: &Node,
    after_lock: impl FnOnce(&File) -> Result<()>,
) -> Result<()> {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    let transaction = unsafe {
        CreateTransaction(
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            std::ptr::null(),
        )
    };
    if transaction == INVALID_HANDLE_VALUE {
        return Err(winerr());
    }
    let transaction = unsafe { OwnedHandle::from_raw_handle(transaction) };
    let result = (|| {
        let wide: Vec<u16> = expected.path.as_os_str().encode_wide().chain([0]).collect();
        let raw = unsafe {
            CreateFileTransactedW(
                wide.as_ptr(),
                FILE_READ_ATTRIBUTES | FILE_READ_DATA | FILE_WRITE_DATA | READ_CONTROL | DELETE,
                FILE_SHARE_READ,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
                transaction.as_raw_handle(),
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(format!("Transactional directory lock failed: {}", winerr()));
        }
        let file = unsafe { File::from_raw_handle(raw) };
        let current = node_from_handle(&expected.path, &file)?;
        if !current.directory || current.identity != expected.identity {
            return Err("Recovery directory identity changed".into());
        }
        require_no_directory_streams(&file)?;
        after_lock(&file)?;
        mark_disposition(&file)?;
        drop(file);
        if unsafe { CommitTransaction(transaction.as_raw_handle()) } == 0 {
            return Err(winerr());
        }
        match std::fs::symlink_metadata(&expected.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Ok(_)
                if snapshot(&expected.path)
                    .is_ok_and(|current| current.identity != expected.identity) =>
            {
                Ok(())
            }
            _ => Err("Could not confirm removal of reviewed directory".into()),
        }
    })();
    if result.is_err() {
        unsafe {
            RollbackTransaction(transaction.as_raw_handle());
        }
    }
    result
}
fn mark_disposition(file: &File) -> Result<()> {
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let ok = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(winerr());
    }
    Ok(())
}
fn dispose(path: &Path, file: File) -> Result<()> {
    mark_disposition(&file)?;
    drop(file);
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err("Could not confirm removal of the exact item".into()),
    }
}
/// Pin directories first, then remove only individually verified objects.
/// A new child cannot be removed by the non-recursive directory disposition call.
pub fn permanent(nodes: &[Node], validate: impl FnOnce() -> Result<()>) -> Result<()> {
    let mut order: Vec<_> = nodes.iter().collect();
    order.sort_by_key(|node| node.path.components().count());
    let mut directories = Vec::new();
    for node in order.iter().filter(|node| node.directory) {
        directories.push((
            *node,
            open_confirmed(node, true).map_err(|e| format!("Skipped: {e}"))?,
        ));
    }
    validate()?;
    for (_, guard) in &directories {
        require_no_directory_streams(guard).map_err(|e| format!("Skipped: {e}"))?;
    }
    for node in order.iter().filter(|node| !node.directory) {
        drop(open_confirmed(node, false).map_err(|e| format!("Skipped: {e}"))?);
    }
    let mut removed = 0;
    for node in order.iter().filter(|node| !node.directory) {
        let result = open_confirmed(node, false).and_then(|file| dispose(&node.path, file));
        if let Err(e) = result {
            return Err(format!(
                "Partial operation ({removed} of {} objects removed): {e}",
                nodes.len()
            ));
        }
        removed += 1;
    }
    for (node, file) in directories.into_iter().rev() {
        drop(file);
        if let Err(e) = remove_empty_recovery(node) {
            return Err(format!(
                "Partial operation ({removed} of {} objects removed): {e}",
                nodes.len()
            ));
        }
        removed += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_disposition_transaction_blocks_new_stream() {
        let path = std::env::temp_dir().join(format!(
            "workspace-cleanup-stream-test-{}",
            std::process::id()
        ));
        std::fs::create_dir(&path).unwrap();
        let stream = PathBuf::from(format!("{}:new-data", path.display()));
        let node = snapshot(&path).unwrap();
        let result = remove_empty_transactional(&node, |_| {
            assert!(
                std::fs::write(&stream, b"new stream").is_err(),
                "Transaction did not lock streams"
            );
            Ok(())
        });
        let removed = !path.exists();
        if !removed {
            let _ = std::fs::remove_file(&stream);
            std::fs::remove_dir(&path).unwrap();
        }
        result.unwrap();
        assert!(removed, "Transaction did not remove the directory");
    }
    #[test]
    fn mounted_non_ntfs_volume_is_rejected() {
        for letter in b'A'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", char::from(letter)));
            let wide: Vec<u16> = root.as_os_str().encode_wide().chain([0]).collect();
            if unsafe { GetDriveTypeW(wide.as_ptr()) } != 3 {
                continue;
            }
            let mut filesystem = [0u16; 32];
            let ok = unsafe {
                GetVolumeInformationW(
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    filesystem.as_mut_ptr(),
                    filesystem.len() as u32,
                )
            };
            let end = filesystem
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(filesystem.len());
            if ok != 0 && !supported_volume(3, &String::from_utf16_lossy(&filesystem[..end])) {
                assert!(validate_volume(&root).is_err(), "{}", root.display());
                println!("Rejected mounted filesystem: {}", root.display());
            }
        }
    }
    #[test]
    fn only_fixed_ntfs_volumes_are_supported() {
        assert!(supported_volume(3, "NTFS"));
        for filesystem in ["FAT32", "exFAT", "ReFS", ""] {
            assert!(!supported_volume(3, filesystem));
        }
        for drive_type in [0, 1, 2, 4, 5, 6] {
            assert!(!supported_volume(drive_type, "NTFS"));
        }
    }
}
