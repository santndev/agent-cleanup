//! Side-by-side updates preserve the running portable version until the new UI starts.
use base64::{engine::general_purpose::STANDARD, Engine as _};
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Offer {
    pub tag: String,
    pub digest: String,
    pub size: u64,
    pub prerelease: bool,
}
fn release_version(tag: &str) -> Option<Version> {
    let v = Version::parse(tag.strip_prefix('v')?).ok()?;
    let pre = v.pre.as_str();
    if !v.build.is_empty()
        || (!pre.is_empty()
            && !(pre.starts_with("beta.") && pre[5..].chars().all(|c| c.is_ascii_digit())))
    {
        return None;
    }
    Some(v)
}
fn valid(offer: &Offer) -> bool {
    release_version(&offer.tag).is_some_and(|v| v.pre.is_empty() != offer.prerelease)
        && offer.size > 0
        && offer.size <= 64 * 1024 * 1024
        && offer
            .digest
            .strip_prefix("sha256:")
            .is_some_and(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn newest(offers: Vec<Offer>, current: &Version) -> Option<Offer> {
    offers
        .into_iter()
        .filter(|o| valid(o) && (!o.prerelease || !current.pre.is_empty()))
        .filter(|o| release_version(&o.tag).is_some_and(|v| v > *current))
        .max_by_key(|o| release_version(&o.tag))
}

fn powershell(script: &str, vars: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let windows = std::env::var_os("WINDIR").ok_or("Windows directory unavailable")?;
    let wrapped = format!("$ErrorActionPreference='Stop'; try {{\n{script}\n}} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}");
    let encoded = STANDARD.encode(
        wrapped
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let output =
        Command::new(PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded,
            ])
            .envs(vars.iter().copied())
            .creation_flags(0x08000000)
            .stdin(Stdio::null())
            .output()
            .map_err(err)?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Update request failed: {}",
            error.chars().take(500).collect::<String>()
        ));
    }
    String::from_utf8(output.stdout).map_err(err)
}

const CHECK: &str = r#"
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
$r=Invoke-RestMethod -Uri 'https://api.github.com/repos/santndev/agent-cleanup/releases?per_page=30' -Headers @{'User-Agent'='AgentCleanup-update'; 'Accept'='application/vnd.github+json'} -TimeoutSec 25
$offers=@($r | ForEach-Object {
    $a=@($_.assets | Where-Object name -eq 'AgentCleanup.exe')
    $s=@($_.assets | Where-Object name -eq 'SHA256SUMS.txt')
    if (!$_.draft -and $a.Count -eq 1 -and $s.Count -eq 1 -and $a[0].digest -match '^sha256:[a-fA-F0-9]{64}$') {
        @{tag=$_.tag_name; digest=$a[0].digest; size=$a[0].size; prerelease=$_.prerelease}
    }
})
ConvertTo-Json -InputObject $offers -Depth 3 -Compress
"#;

pub fn check() -> Result<Option<Offer>> {
    let offers = serde_json::from_str::<Vec<Offer>>(&powershell(CHECK, &[])?).map_err(err)?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).map_err(err)?;
    Ok(newest(offers, &current))
}

fn regular(path: &Path, directory: bool) -> Result<()> {
    let m = fs::symlink_metadata(path).map_err(err)?;
    if m.is_dir() != directory || m.file_attributes() & 0x400 != 0 {
        return Err("Update path is a reparse point or unexpected type".into());
    }
    Ok(())
}
fn ordinary_directory(path: &Path) -> Result<()> {
    for ancestor in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        regular(ancestor, true)?;
    }
    Ok(())
}
fn install_root() -> Result<PathBuf> {
    let local = crate::core::local_app_data()?;
    let root = local.join("Programs").join("AgentCleanup");
    crate::windows_fs::validate_path(&root)?;
    ordinary_directory(&local)?;
    for path in [local.join("Programs"), root.clone()] {
        match fs::create_dir(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(err(e)),
        }
        ordinary_directory(&path)?;
    }
    Ok(root)
}

const DOWNLOAD: &str = r#"
$ErrorActionPreference='Stop'
$ProgressPreference='SilentlyContinue'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
$tag=$env:AC_UP_TAG
$expected=$env:AC_UP_HASH
$dest=$env:AC_UP_DEST
$url="https://github.com/santndev/agent-cleanup/releases/download/$tag"
$headers=@{'User-Agent'='AgentCleanup-update'}
$sums=(Invoke-WebRequest -UseBasicParsing -Uri "$url/SHA256SUMS.txt" -Headers $headers -TimeoutSec 25).Content
if ($sums -is [byte[]]) {$sums=[Text.Encoding]::UTF8.GetString($sums)}
if ($sums.Length -gt 65536) {throw 'Checksum file too large'}
$rows=@($sums -split '\r?\n' | Where-Object {$_ -match '^[a-fA-F0-9]{64}\s+\*?AgentCleanup\.exe$'})
if ($rows.Count -ne 1 -or $rows[0].Substring(0,64).ToLowerInvariant() -ne $expected) {throw 'Release checksum does not match GitHub asset digest'}
Invoke-WebRequest -UseBasicParsing -Uri "$url/AgentCleanup.exe" -Headers $headers -TimeoutSec 90 -OutFile $dest
"#;
const VERIFY: &str = r#"
$ErrorActionPreference='Stop'
[Console]::OutputEncoding=[Text.Encoding]::UTF8
$f=Get-Item -LiteralPath $env:AC_UP_DEST -Force
if ($f.PSIsContainer -or ($f.Attributes -band [IO.FileAttributes]::ReparsePoint)) {throw 'Invalid update file'}
$stream=[IO.File]::Open($f.FullName,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::Read)
try {
    $sha=[Security.Cryptography.SHA256]::Create()
    try {$actual=[BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-','').ToLowerInvariant()}
    finally {$sha.Dispose()}
} finally {$stream.Dispose()}
if ($f.Length -ne [long]$env:AC_UP_SIZE -or $actual -ne $env:AC_UP_HASH) {throw 'Update SHA-256 or size mismatch'}
$identity=[Diagnostics.FileVersionInfo]::GetVersionInfo($f.FullName)
if ($identity.ProductName -ne 'AgentCleanup' -or $identity.ProductVersion -ne $env:AC_UP_TAG.Substring(1)) {throw 'Unexpected executable identity or version'}
"#;

fn vars<'a>(
    offer: &'a Offer,
    path: &'a Path,
    size: &'a str,
    hash: &'a str,
) -> [(&'static str, &'a std::ffi::OsStr); 4] {
    [
        ("AC_UP_TAG", offer.tag.as_ref()),
        ("AC_UP_HASH", hash.as_ref()),
        ("AC_UP_SIZE", size.as_ref()),
        ("AC_UP_DEST", path.as_os_str()),
    ]
}
fn nonce() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    )
}
fn verify(offer: &Offer, path: &Path) -> Result<()> {
    if !valid(offer) {
        return Err("Invalid release metadata".into());
    }
    regular(path, false)?;
    let size = offer.size.to_string();
    let hash = offer.digest[7..].to_ascii_lowercase();
    powershell(VERIFY, &vars(offer, path, &size, &hash)).map(|_| ())
}
pub fn download_and_launch(offer: Offer) -> Result<PathBuf> {
    if !valid(&offer)
        || !release_version(&offer.tag)
            .is_some_and(|v| v > Version::parse(env!("CARGO_PKG_VERSION")).unwrap())
    {
        return Err("Invalid or older update".into());
    }
    let root = install_root()?;
    let version = root.join(&offer.tag);
    match fs::create_dir(&version) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(err(e)),
    }
    ordinary_directory(&version)?;
    let exe = version.join("AgentCleanup.exe");
    let size = offer.size.to_string();
    let hash = offer.digest[7..].to_ascii_lowercase();
    if !exe.exists() {
        let partial = version.join(format!("download-{}.partial", nonce()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&partial)
            .map_err(err)?;
        let result = (|| {
            powershell(DOWNLOAD, &vars(&offer, &partial, &size, &hash))?;
            verify(&offer, &partial)?;
            // On Windows, hard_link fails if the final name already exists.
            fs::hard_link(&partial, &exe).map_err(err)
        })();
        let _ = fs::remove_file(&partial);
        result?;
    }
    let _child = activate_candidate(&exe, &offer)?;
    Ok(exe)
}
fn activate_candidate(exe: &Path, offer: &Offer) -> Result<std::process::Child> {
    let parent = exe.parent().ok_or("Missing install directory")?;
    ordinary_directory(parent)?;
    // Deny writes and deletes while the verified executable is being launched.
    let _pin = OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(exe)
        .map_err(err)?;
    verify(offer, exe)?;
    let receipt = parent.join("activated.json");
    if receipt.exists() {
        regular(&receipt, false)?;
        let stored: Offer =
            serde_json::from_slice(&fs::read(&receipt).map_err(err)?).map_err(err)?;
        if stored != *offer {
            return Err("Existing activation receipt does not match release".into());
        }
    }
    let marker = parent.join(format!("startup-{}.ready", nonce()));
    let mut child = Command::new(exe)
        .arg("--update-health")
        .arg(&marker)
        .spawn()
        .map_err(err)?;
    let result = wait_for_start(&mut child, &marker, &offer.tag);
    let _ = fs::remove_file(&marker);
    result?;
    // Only a successful startup is eligible for discovery by the agent skill.
    if !receipt.exists() {
        let result = (|| {
            let data = serde_json::to_vec(offer).map_err(err)?;
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&receipt)
                .map_err(err)?;
            let result = file.write_all(&data).and_then(|_| file.sync_all());
            drop(file);
            if result.is_err() {
                let _ = fs::remove_file(&receipt);
            }
            result.map_err(err)
        })();
        if let Err(error) = result {
            let _ = child.kill();
            let _ = child.wait();
            return Err(error);
        }
    }
    Ok(child)
}
fn wait_for_start(child: &mut std::process::Child, marker: &Path, tag: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(25);
    while Instant::now() < deadline {
        if child.try_wait().map_err(err)?.is_some() {
            return Err("New version exited; previous version remains running".into());
        }
        if fs::read_to_string(&marker).is_ok_and(|s| s == tag[1..]) {
            std::thread::sleep(Duration::from_millis(700));
            if child.try_wait().map_err(err)?.is_none() {
                return Ok(());
            }
            return Err(
                "New version exited after startup; previous version remains running".into(),
            );
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    let _ = child.kill();
    let _ = child.wait();
    Err("Startup timed out; previous version remains running".into())
}
pub fn acknowledge_start(marker: &Path) -> Result<()> {
    let exe = std::env::current_exe().map_err(err)?;
    if marker.parent() != exe.parent()
        || !marker.file_name().is_some_and(|n| {
            let n = n.to_string_lossy();
            n.strip_prefix("startup-")
                .and_then(|x| x.strip_suffix(".ready"))
                .is_some_and(|x| x.chars().all(|c| c.is_ascii_digit() || c == '-'))
        })
    {
        return Err("Invalid startup marker".into());
    }
    ordinary_directory(marker.parent().ok_or("Missing marker directory")?)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker)
        .map_err(err)?
        .write_all(env!("CARGO_PKG_VERSION").as_bytes())
        .map_err(err)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn offer(tag: &str) -> Offer {
        Offer {
            tag: tag.into(),
            digest: format!("sha256:{}", "a".repeat(64)),
            size: 4,
            prerelease: tag.contains("-beta"),
        }
    }
    #[test]
    fn failed_child_rolls_back() {
        let mut child = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/C", "exit", "17"])
            .spawn()
            .unwrap();
        let marker = std::env::temp_dir().join(format!("startup-{}.ready", nonce()));
        assert!(wait_for_start(&mut child, &marker, "v1.0.0")
            .unwrap_err()
            .contains("previous version remains running"));
        assert!(!marker.exists());
    }
    #[test]
    #[ignore = "requires a built portable EXE and a Windows interactive desktop"]
    fn real_exe_health_and_rollback() {
        let exe = PathBuf::from(std::env::var_os("AC_TEST_EXE").unwrap());
        let hash = std::env::var("AC_TEST_SHA256")
            .unwrap()
            .to_ascii_lowercase();
        let tag = format!("v{}", env!("CARGO_PKG_VERSION"));
        let offer = Offer {
            tag: tag.clone(),
            digest: format!("sha256:{hash}"),
            size: fs::metadata(&exe).unwrap().len(),
            prerelease: true,
        };
        let marker = exe
            .parent()
            .unwrap()
            .join(format!("startup-{}.ready", nonce()));
        let mut previous = Command::new(&exe)
            .arg("--update-health")
            .arg(&marker)
            .spawn()
            .unwrap();
        let startup = wait_for_start(&mut previous, &marker, &tag);
        let _ = fs::remove_file(&marker);
        assert!(startup.is_ok(), "{startup:?}");
        let mut failing = Command::new("cmd.exe")
            .creation_flags(0x08000000)
            .args(["/C", "exit", "17"])
            .spawn()
            .unwrap();
        let failed = wait_for_start(&mut failing, &marker, &tag);
        let old_alive = previous.try_wait().unwrap().is_none();
        let _ = previous.kill();
        let _ = previous.wait();
        assert!(failed.is_err());
        assert!(old_alive, "previous GUI must survive update failure");
        verify(&offer, &exe).unwrap();
        let fixture = std::env::temp_dir().join(format!("agent-update-install-{}", nonce()));
        fs::create_dir(&fixture).unwrap();
        let candidate = fixture.join("AgentCleanup.exe");
        fs::copy(&exe, &candidate).unwrap();
        let result = activate_candidate(&candidate, &offer);
        let activated = result
            .as_ref()
            .is_ok_and(|_| fixture.join("activated.json").exists());
        if let Ok(mut child) = result {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_file(fixture.join("activated.json"));
        let _ = fs::remove_file(&candidate);
        let _ = fs::remove_dir(&fixture);
        assert!(activated, "verified real GUI must activate successfully");
        verify(&offer, &exe).unwrap();
    }

    #[test]
    #[ignore = "requires public GitHub network access"]
    fn official_release_checksum_and_tamper() {
        let offers: Vec<Offer> = serde_json::from_str(&powershell(CHECK, &[]).unwrap()).unwrap();
        let offer = offers
            .into_iter()
            .find(|o| o.tag == "v0.2.0-beta.4")
            .unwrap();
        let path = std::env::temp_dir().join(format!("agent-update-{}.partial", nonce()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        let hash = offer.digest[7..].to_ascii_lowercase();
        let size = offer.size.to_string();
        let result = powershell(DOWNLOAD, &vars(&offer, &path, &size, &hash))
            .and_then(|_| verify(&offer, &path));
        let mut tampered = offer.clone();
        tampered.digest = format!("sha256:{}", "0".repeat(64));
        let rejected = verify(&tampered, &path).is_err();
        let _ = fs::remove_file(&path);
        assert!(result.is_ok(), "{result:?}");
        assert!(rejected);
    }

    #[test]
    fn chooses_newer_valid_release_only() {
        let current = Version::parse("0.2.0-beta.4").unwrap();
        let mut bad = offer("v9.0.0");
        bad.digest = "bad".into();
        assert_eq!(
            newest(
                vec![offer("v0.2.0-beta.3"), offer("v0.2.0-beta.10"), bad],
                &current
            )
            .unwrap()
            .tag,
            "v0.2.0-beta.10"
        );
        assert!(newest(
            vec![offer("v0.2.0-beta.5")],
            &Version::parse("0.2.0").unwrap()
        )
        .is_none());
    }
}
