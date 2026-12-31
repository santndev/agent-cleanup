param(
    [switch]$Offline,
    [switch]$Store,
    [switch]$SkipTests,
    [switch]$UpdateNetworkTest
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
$oldEncoded = $env:CARGO_ENCODED_RUSTFLAGS
$oldRustflags = $env:RUSTFLAGS
$temporary = Join-Path ([IO.Path]::GetTempPath()) ("WorkspaceCleanup-release-" + [guid]::NewGuid().ToString('N'))
try {
    $cargo = Get-Command cargo.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $windres = Get-Command windres.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $git = Get-Command git.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1
    $gitRoot = Split-Path -Parent (Split-Path -Parent $git.Source)
    $cat = Join-Path $gitRoot 'usr\bin\cat.exe'
    if (!(Test-Path -LiteralPath $cat)) {$cat = (Get-Command cat.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source}
    $version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version\s*=\s*"([^"]+)"').Groups[1].Value
    if ($version -notmatch '^(\d+)\.(\d+)\.(\d+)(?:-beta\.(\d+))?$') {throw 'Unsupported release version format.'}
    $numeric = $Matches[1]+','+$Matches[2]+','+$Matches[3]+','+ $(if ($Matches[4]) {$Matches[4]} else {'0'})
    New-Item -ItemType Directory -Path $temporary | Out-Null
    $rc = Join-Path $temporary 'version.rc'
    $obj = Join-Path $temporary 'version.o'
    $icon = (Join-Path $root 'assets\AgentCleanup.ico').Replace('\','/')
    @"
101 ICON "$icon"
1 VERSIONINFO
FILEVERSION $numeric
PRODUCTVERSION $numeric
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x2L
FILEOS 0x40004L
FILETYPE 0x1L
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "AgentCleanup"
      VALUE "FileVersion", "$version"
      VALUE "ProductName", "AgentCleanup"
      VALUE "ProductVersion", "$version"
      VALUE "OriginalFilename", "AgentCleanup.exe"
      VALUE "LegalCopyright", "Copyright 2026 AgentCleanup contributors"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"@ | Set-Content -LiteralPath $rc -Encoding ascii
    & $windres.Source --preprocessor $cat -O coff -i $rc -o $obj
    if ($LASTEXITCODE -ne 0) {throw 'Version resource compilation failed.'}
    $cargoHome = if ($env:CARGO_HOME) {$env:CARGO_HOME} else {Join-Path $env:USERPROFILE '.cargo'}
    $rustupHome = if ($env:RUSTUP_HOME) {$env:RUSTUP_HOME} else {Join-Path $env:USERPROFILE '.rustup'}
    $target = if ($env:CARGO_TARGET_DIR) {[IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)} else {Join-Path $root 'target'}
    # Cargo's encoded flags preserve paths with spaces. Remapping also prevents
    # build-machine usernames from appearing in shipped panic locations.
    $env:RUSTFLAGS = $null
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$root=/agent-cleanup", "--remap-path-prefix=$cargoHome=/cargo", "--remap-path-prefix=$rustupHome=/rustup", "--remap-path-prefix=$target=/target", '-C','codegen-units=2') -join [char]31
    $common = @('--locked','--release','--jobs','2')
    if ($Store) {$common += @('--features','store')}
    if ($Offline) {$common += '--offline'}
    if (!$SkipTests) {
        & $cargo.Source test @common -- --test-threads=2
        if ($LASTEXITCODE -ne 0) {throw 'Release tests failed.'}
        if ($UpdateNetworkTest -and !$Store) {
            & $cargo.Source test @common update::tests::official_release_checksum_and_tamper -- --ignored --test-threads=1
            if ($LASTEXITCODE -ne 0) {throw 'Portable update network test failed.'}
        }
    }
    & $cargo.Source rustc @common --bin agent-cleanup -- -C "link-arg=$obj" -C 'link-arg=-Wl,--no-insert-timestamp'
    if ($LASTEXITCODE -ne 0) {throw 'Release build failed.'}
    $binary = Join-Path $target 'release\agent-cleanup.exe'
    if (!(Test-Path -LiteralPath $binary)) {throw 'Release EXE missing.'}
    $directory = Join-Path $root 'dist'
    if ($Store) {$directory = Join-Path $directory 'store'}
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
    $out = Join-Path $directory 'AgentCleanup.exe'
    Copy-Item -LiteralPath $binary -Destination $out -Force
    $info = (Get-Item -LiteralPath $out).VersionInfo
    if ($info.ProductVersion -ne $version) {throw 'PE version metadata does not match Cargo.toml.'}
    Write-Output "Release EXE: $out ($version)"
    Get-FileHash -LiteralPath $out -Algorithm SHA256
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $oldEncoded
    $env:RUSTFLAGS = $oldRustflags
    if (Test-Path -LiteralPath $temporary) {
        Remove-Item -LiteralPath (Join-Path $temporary 'version.rc'),(Join-Path $temporary 'version.o') -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $temporary -ErrorAction SilentlyContinue
    }
    Pop-Location
}
