param(
    [Parameter(Mandatory)][string]$PackageName,
    [Parameter(Mandatory)][string]$Publisher,
    [Parameter(Mandatory)][string]$PublisherDisplayName,
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+\.0$')][string]$PackageVersion,
    [switch]$UseDefaultVirtualization,
    [string]$MakeAppxPath
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'dist'
$exe = Get-Item -LiteralPath (Join-Path $dist 'AgentCleanup.exe')
if ($exe.VersionInfo.ProductName -ne 'AgentCleanup') { throw 'Unexpected executable metadata.' }
$sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$makeappx = $MakeAppxPath
if (!$makeappx) {
    $makeappx = Get-ChildItem -LiteralPath $sdk -Directory | Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64\makeappx.exe' } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
}
if ($makeappx -and !(Test-Path -LiteralPath $makeappx -PathType Leaf)) { throw 'MakeAppx.exe not found.' }
if (!$makeappx) { throw 'Windows SDK MakeAppx.exe is required.' }
$staging = Join-Path $dist ('msix-stage-' + [guid]::NewGuid().ToString('N'))
$assets = Join-Path $staging 'Assets'
New-Item -ItemType Directory -Path $assets | Out-Null
try {
    Copy-Item -LiteralPath $exe.FullName -Destination $staging
    Add-Type -AssemblyName System.Drawing
    $logo = [Drawing.Image]::FromFile((Join-Path $root 'assets\AgentCleanup.png'))
    try {
    foreach ($size in 44,50,150) {
        $bitmap = [Drawing.Bitmap]::new($size,$size)
        $graphics = [Drawing.Graphics]::FromImage($bitmap)
        try {
            $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $graphics.DrawImage($logo,0,0,$size,$size)
            $bitmap.Save((Join-Path $assets "Logo$size.png"),[Drawing.Imaging.ImageFormat]::Png)
        } finally { $graphics.Dispose(); $bitmap.Dispose() }
    }
    } finally { $logo.Dispose() }
    $name = [Security.SecurityElement]::Escape($PackageName)
    $subject = [Security.SecurityElement]::Escape($Publisher)
    $display = [Security.SecurityElement]::Escape($PublisherDisplayName)
    $virtualization = '<desktop6:FileSystemWriteVirtualization>disabled</desktop6:FileSystemWriteVirtualization>'
    $capabilities = '<rescap:Capability Name="runFullTrust" /><rescap:Capability Name="unvirtualizedResources" />'
    $packageName = 'AgentCleanup-x64.msix'
    if ($UseDefaultVirtualization) {
        $virtualization = ''
        $capabilities = '<rescap:Capability Name="runFullTrust" />'
        $packageName = 'AgentCleanup-virtualized-test-x64.msix'
    }
    @"
<?xml version="1.0" encoding="utf-8"?>
<Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
 xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
 xmlns:uap3="http://schemas.microsoft.com/appx/manifest/uap/windows10/3"
 xmlns:desktop="http://schemas.microsoft.com/appx/manifest/desktop/windows10"
 xmlns:desktop6="http://schemas.microsoft.com/appx/manifest/desktop/windows10/6"
 xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
 IgnorableNamespaces="uap uap3 desktop desktop6 rescap">
 <Identity Name="$name" Publisher="$subject" Version="$PackageVersion" ProcessorArchitecture="x64" />
 <Properties><DisplayName>AgentCleanup</DisplayName><PublisherDisplayName>$display</PublisherDisplayName><Logo>Assets\Logo50.png</Logo>
  $virtualization</Properties>
 <Resources><Resource Language="en-us" /></Resources>
 <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.18362.0" MaxVersionTested="10.0.26100.0" /></Dependencies>
 <Applications><Application Id="App" Executable="AgentCleanup.exe" EntryPoint="Windows.FullTrustApplication">
  <uap:VisualElements DisplayName="AgentCleanup" Description="Human-approved cleanup for AI coding agents" BackgroundColor="#161E2C" Square150x150Logo="Assets\Logo150.png" Square44x44Logo="Assets\Logo44.png" />
  <Extensions><uap3:Extension Category="windows.appExecutionAlias" Executable="AgentCleanup.exe" EntryPoint="Windows.FullTrustApplication"><uap3:AppExecutionAlias><desktop:ExecutionAlias Alias="AgentCleanup.exe" /></uap3:AppExecutionAlias></uap3:Extension></Extensions>
 </Application></Applications>
 <Capabilities>$capabilities</Capabilities>
</Package>
"@ | Set-Content -LiteralPath (Join-Path $staging 'AppxManifest.xml') -Encoding utf8
    $package = Join-Path $dist $packageName
    & $makeappx pack /d $staging /p $package /o
    if ($LASTEXITCODE -ne 0) { throw 'MSIX packaging or manifest validation failed.' }
    Get-FileHash -LiteralPath $package -Algorithm SHA256
} finally {
    if ((Get-Item -LiteralPath $staging).Parent.FullName -eq $dist) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
}
