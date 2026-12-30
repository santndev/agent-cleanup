param(
    [Parameter(Mandatory=$true)][string]$Proposal,
    [string]$Executable
)
$ErrorActionPreference = 'Stop'
$proposalPath = (Resolve-Path -LiteralPath $Proposal).Path
$data = Get-Content -LiteralPath $proposalPath -Raw | ConvertFrom-Json
if ($data.schemaVersion -ne 1 -or $null -eq $data.entries) {throw 'Expected a version-1 proposal.'}
if (!$Executable) {
    $command = Get-Command WorkspaceCleanup.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    $candidates = @($env:WORKSPACECLEANUP_EXE, [Environment]::GetEnvironmentVariable('WORKSPACECLEANUP_EXE','User'), (Join-Path $PSScriptRoot '..\WorkspaceCleanup.exe'), (Join-Path (Get-Location).Path 'WorkspaceCleanup.exe'), $command.Source)
    $Executable = $candidates | Where-Object {$_ -and (Test-Path -LiteralPath $_ -PathType Leaf)} | Select-Object -First 1
}
if (!$Executable) {throw 'Set WORKSPACECLEANUP_EXE or pass -Executable with the installed portable EXE.'}
$exePath = (Resolve-Path -LiteralPath $Executable).Path
Start-Process -FilePath $exePath -ArgumentList ('"' + $proposalPath + '"')
