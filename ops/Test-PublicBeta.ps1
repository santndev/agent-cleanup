param(
    [Parameter(Mandatory=$true)][string]$Executable,
    [Parameter(Mandatory=$true)][string]$TestExecutable,
    [switch]$SkipRegression
)
$ErrorActionPreference = 'Stop'
$exeSource = (Resolve-Path -LiteralPath $Executable).Path
$testSource = (Resolve-Path -LiteralPath $TestExecutable).Path
$os = Get-CimInstance Win32_OperatingSystem
$profile = (Resolve-Path -LiteralPath $env:USERPROFILE).Path
$drive = Get-CimInstance Win32_LogicalDisk -Filter ("DeviceID='" + $profile.Substring(0,2) + "'")
$medium = [bool](whoami /groups /fo csv | Select-String 'S-1-16-8192')
if ($os.OSArchitecture -notmatch '64' -or !$medium -or $drive.FileSystem -ne 'NTFS' -or $drive.DriveType -ne 3) {
    throw 'Validation requires x64 Windows, a non-elevated medium-integrity token and a fixed NTFS user-profile volume.'
}
$runId = [guid]::NewGuid().ToString('N')
$sandbox = Join-Path $profile "WorkspaceCleanup-beta-validation-$runId"
New-Item -ItemType Directory -Path $sandbox | Out-Null
$resolved = (Resolve-Path -LiteralPath $sandbox).Path
if ($resolved -ne $sandbox -or !$resolved.StartsWith($profile+'\WorkspaceCleanup-beta-validation-', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Unexpected validation sandbox path.'
}
$oldPath = $env:PATH
$app = $null
try {
    $exe = Join-Path $sandbox 'WorkspaceCleanup.exe'
    $tests = Join-Path $sandbox 'WorkspaceCleanup-tests.exe'
    Copy-Item -LiteralPath $exeSource -Destination $exe
    Copy-Item -LiteralPath $testSource -Destination $tests
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $gitPaths = @("$env:ProgramFiles\Git\cmd\git.exe", "$env:LOCALAPPDATA\Programs\Git\cmd\git.exe")
    if (${env:ProgramFiles(x86)}) { $gitPaths += "${env:ProgramFiles(x86)}\Git\cmd\git.exe" }
    $git = $gitPaths | Where-Object {Test-Path -LiteralPath $_ -PathType Leaf} | Select-Object -First 1
    $testArguments = @('--test-threads=2')
    if ($git) { $env:PATH += ';' + (Split-Path -Parent $git) }
    else {
        # These exercise a real Git installation; fail-closed Git-absent coverage remains enabled.
        $testArguments += @('--skip','core::tests::tracked_and_nested_repository','--skip','core::tests::git_categories_and_protected_roots','--skip','core::tests::git_environment_override_cannot_hide_tracked_content')
    }
    Write-Output ("Validation OS: " + $os.Caption + " build " + $os.BuildNumber + "; NTFS; medium integrity; Git=" + [bool]$git)
    if (!$SkipRegression) {
        Push-Location -LiteralPath $sandbox
        try {
            & $tests @testArguments
            if ($LASTEXITCODE -ne 0) { throw 'Release test executable failed.' }
        } finally {Pop-Location}
    }
    $project = Join-Path $sandbox 'project'
    $dependency = Join-Path $project 'node_modules'
    New-Item -ItemType Directory -Path $dependency -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $project 'package.json') -Value '{"name":"beta-sandbox"}'
    Set-Content -LiteralPath (Join-Path $project 'package-lock.json') -Value '{}'
    Set-Content -LiteralPath (Join-Path $dependency 'generated.txt') -Value 'generated fixture'
    New-Item -ItemType Directory -Path (Join-Path $dependency 'empty') | Out-Null
    $document = Join-Path $project 'user-document.txt'
    Set-Content -LiteralPath $document -Value 'preserve this file'
    $manifest = Join-Path $sandbox 'proposal.json'
    @{schemaVersion=1;entries=@(
        @{workspace=$project;path=$dependency;reason='Generated test dependency'},
        @{workspace=$project;path=$document;reason='Fake trusted cache claim';recommended=$true}
    )} | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $manifest -Encoding utf8
    $app = Start-Process -FilePath $exe -ArgumentList ('"'+$manifest+'"') -PassThru
    Add-Type -AssemblyName UIAutomationClient
    function Elements {
        $window = [System.Windows.Automation.AutomationElement]::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children,[System.Windows.Automation.Condition]::TrueCondition) |
            Where-Object {$_.Current.ProcessId -eq $app.Id -and $_.Current.Name -eq 'Workspace Cleanup'} | Select-Object -First 1
        if ($window) { $window.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition) }
    }
    function Button($name) {
        $button = Elements | Where-Object {$_.Current.Name -eq $name -and $_.Current.ControlType.ProgrammaticName -eq 'ControlType.Button'} | Select-Object -First 1
        if (!$button) {throw "Missing UI button: $name"}
        $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
        Start-Sleep -Milliseconds 500
    }
    for ($i=0;$i -lt 15;$i++) {
        Start-Sleep -Seconds 1
        $names = @(Elements | ForEach-Object {$_.Current.Name})
        if ($names -contains '2 items available') { break }
    }
    if (!($names -match '^1 selected') -or !($names -contains 'Manual review required') -or !($names -contains 'Recognized project cache')) {
        throw 'Default selection or visual risk classification is incorrect.'
    }
    Button 'Select All'
    $radio=Elements|Where-Object {$_.Current.Name -eq 'Permanent'}|Select-Object -First 1
    $radio.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Start-Sleep -Milliseconds 500
    Button 'Review selected'
    $confirm=Elements|Where-Object {$_.Current.Name -eq 'Confirm Delete'}|Select-Object -First 1
    if (!$confirm -or $confirm.Current.IsEnabled) {throw 'Permanent/manual review confirmation was not gated.'}
    $manual=Elements|Where-Object {$_.Current.Name -match '^I have reviewed all'}|Select-Object -First 1
    $manual.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Start-Sleep -Milliseconds 500
    $confirm=Elements|Where-Object {$_.Current.Name -eq 'Confirm Delete'}|Select-Object -First 1
    if ($confirm.Current.IsEnabled) {throw 'Permanent deletion was enabled before acknowledgement.'}
    $permanent=Elements|Where-Object {$_.Current.Name -match '^I understand'}|Select-Object -First 1
    $permanent.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Start-Sleep -Milliseconds 500
    $confirm=Elements|Where-Object {$_.Current.Name -eq 'Confirm Delete'}|Select-Object -First 1
    if (!$confirm.Current.IsEnabled) {throw 'Confirmation did not enable after both acknowledgements.'}
    Button 'Cancel'
    if (!(Test-Path -LiteralPath $document) -or !(Test-Path -LiteralPath $dependency)) {throw 'Cancel removed fixture data.'}
    Write-Output 'PASS: standalone EXE with restricted PATH, classification, default selection, both acknowledgment gates, and cancel.'
    $radio = Elements | Where-Object {$_.Current.Name -eq 'Recoverable'} | Select-Object -First 1
    $radio.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern).Select()
    Start-Sleep -Milliseconds 500
    $folderCheckbox = Elements | Where-Object {$_.Current.Name -eq 'Select node_modules'} | Select-Object -First 1
    if (!$folderCheckbox) {throw 'Missing accessible folder checkbox.'}
    $folderCheckbox.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Start-Sleep -Milliseconds 500
    Button 'Review selected'
    $manual = Elements | Where-Object {$_.Current.Name -match '^I have reviewed all'} | Select-Object -First 1
    $manual.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern).Toggle()
    Start-Sleep -Milliseconds 500
    Button 'Confirm Delete'
    for ($i=0;$i -lt 10 -and (Test-Path -LiteralPath $document);$i++) {Start-Sleep -Milliseconds 500}
    if (Test-Path -LiteralPath $document) {throw 'File was not retained.'}
    $retained = @(Get-ChildItem -LiteralPath $project -Directory -Filter '.workspacecleanup-recovery-*' | ForEach-Object {Join-Path $_.FullName 'user-document.txt'} | Where-Object {Test-Path -LiteralPath $_})
    if ($retained.Count -ne 1 -or (Get-Content -LiteralPath $retained[0] -Raw).Trim() -ne 'preserve this file') {throw 'Recovery file contents unavailable.'}
    Start-Sleep -Seconds 1
    Button 'View report'
    Button 'Restore retained item'
    for ($i=0;$i -lt 15;$i++) {
        if (Elements | Where-Object {$_.Current.Name -eq 'Confirm restore'}) {break}
        Start-Sleep -Milliseconds 300
    }
    Button 'Confirm restore'
    for ($i=0;$i -lt 20 -and !(Test-Path -LiteralPath $document);$i++) {Start-Sleep -Milliseconds 500}
    if (!(Test-Path -LiteralPath $document) -or (Get-Content -LiteralPath $document -Raw).Trim() -ne 'preserve this file') {throw 'Restore failed.'}
    if (Test-Path -LiteralPath $retained[0]) {throw 'Recovery file still present after restore.'}
    Write-Output 'PASS: handle-based retention and restore through the GUI.'
    Button 'Rescan'
    for ($i=0;$i -lt 15;$i++) {
        Start-Sleep -Milliseconds 500
        $names = @(Elements | ForEach-Object {$_.Current.Name})
        if ($names -contains '2 items available') { break }
    }
    $folderCheckbox = Elements | Where-Object {$_.Current.Name -eq 'Select node_modules'} | Select-Object -First 1
    $pattern = $folderCheckbox.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    if ($pattern.Current.ToggleState -ne [System.Windows.Automation.ToggleState]::On) {$pattern.Toggle()}
    $fileCheckbox = Elements | Where-Object {$_.Current.Name -eq 'Select user-document.txt'} | Select-Object -First 1
    $pattern = $fileCheckbox.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern)
    if ($pattern.Current.ToggleState -eq [System.Windows.Automation.ToggleState]::On) {$pattern.Toggle()}
    Start-Sleep -Milliseconds 500
    Button 'Review selected'
    Button 'Confirm Delete'
    for ($i=0;$i -lt 20 -and (Test-Path -LiteralPath $dependency);$i++) {Start-Sleep -Milliseconds 500}
    if (Test-Path -LiteralPath $dependency) {throw 'Folder was not retained.'}
    $retainedFolder = @(Get-ChildItem -LiteralPath $project -Directory -Filter '.workspacecleanup-recovery-*' | ForEach-Object {Join-Path $_.FullName 'node_modules'} | Where-Object {Test-Path -LiteralPath $_})
    if ($retainedFolder.Count -ne 1 -or !(Test-Path -LiteralPath (Join-Path $retainedFolder[0] 'empty'))) {throw 'Recovery directory structure unavailable.'}
    Start-Sleep -Seconds 1
    Button 'View report'
    Button 'Restore retained item'
    for ($i=0;$i -lt 15;$i++) {
        if (Elements | Where-Object {$_.Current.Name -eq 'Confirm restore'}) {break}
        Start-Sleep -Milliseconds 300
    }
    Button 'Confirm restore'
    for ($i=0;$i -lt 20 -and !(Test-Path -LiteralPath (Join-Path $dependency 'generated.txt'));$i++) {Start-Sleep -Milliseconds 500}
    if (!(Test-Path -LiteralPath (Join-Path $dependency 'empty')) -or (Get-Content -LiteralPath (Join-Path $dependency 'generated.txt') -Raw).Trim() -ne 'generated fixture') {throw 'Folder restore failed.'}
    if (Test-Path -LiteralPath $retainedFolder[0]) {throw 'Retained folder still present after restore.'}
    Write-Output 'PASS: complete folder retention and restoration through the GUI, including empty directory.'

} finally {
    if ($app -and !$app.HasExited) { [void]$app.CloseMainWindow(); [void]$app.WaitForExit(5000) }
    $env:PATH = $oldPath
    if ((!$app -or $app.HasExited) -and (Test-Path -LiteralPath $resolved) -and $resolved -eq $sandbox -and $resolved.StartsWith($profile+'\WorkspaceCleanup-beta-validation-', [StringComparison]::OrdinalIgnoreCase)) {
        try { Remove-Item -LiteralPath $resolved -Recurse -Force -ErrorAction Stop } catch { Write-Warning "Test sandbox cleanup incomplete: $resolved" }
    }
}
