param(
    [Parameter(Mandatory=$true)][string]$Proposal,
    [string]$Executable
)
$ErrorActionPreference = 'Stop'
$proposalPath = (Resolve-Path -LiteralPath $Proposal).Path
$data = Get-Content -LiteralPath $proposalPath -Raw | ConvertFrom-Json
if ($data.schemaVersion -ne 1 -or $null -eq $data.entries) {throw 'Expected a version-1 proposal.'}
if (!$Executable) {
    $commands = Get-Command AgentCleanup.exe,WorkspaceCleanup.exe -CommandType Application -ErrorAction SilentlyContinue
    $candidates = @($env:AGENTCLEANUP_EXE, [Environment]::GetEnvironmentVariable('AGENTCLEANUP_EXE','User'), $env:WORKSPACECLEANUP_EXE, [Environment]::GetEnvironmentVariable('WORKSPACECLEANUP_EXE','User'), (Join-Path $PSScriptRoot '..\AgentCleanup.exe'), (Join-Path (Get-Location).Path 'AgentCleanup.exe'), (Join-Path $PSScriptRoot '..\WorkspaceCleanup.exe'), (Join-Path (Get-Location).Path 'WorkspaceCleanup.exe')) + @($commands | ForEach-Object Source)
    $Executable = $candidates | Where-Object {$_ -and (Test-Path -LiteralPath $_ -PathType Leaf)} | Select-Object -First 1
}
if (!$Executable) {throw 'Set AGENTCLEANUP_EXE or pass -Executable with the installed application.'}
$exePath = (Resolve-Path -LiteralPath $Executable).Path
Start-Process -FilePath $exePath -ArgumentList ('"' + $proposalPath + '"')
