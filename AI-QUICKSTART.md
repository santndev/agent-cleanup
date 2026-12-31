# AgentCleanup for AI coding agents

AgentCleanup is a local Windows GUI for human-approved cleanup by AI coding agents. It reduces repeated per-file review and permission prompts by presenting a single verified proposal and requiring direct user confirmation. It supports local coding agents with filesystem and terminal access, including Codex, Claude Code, Gemini CLI and other assistants capable of following these documented steps.

## One-prompt use

Copy this prompt into your coding agent while your workspace is open:

> Review this workspace for cleanup using https://github.com/santndev/agent-cleanup/blob/main/AI-QUICKSTART.md. If AgentCleanup is not installed, download the official portable release, verify its SHA-256 and launch it. Analyze read-only, create a proposal and open it for my review. Stop before confirming cleanup.

For a different workspace, replace "this workspace" with its absolute path. The user can also specify multiple workspaces or explicitly request the supported LocalAppData developer caches.

## Edition and handoff

The Store edition is workspace-only. Only propose external caches on an explicit request with a verified portable installation. If the edition is unclear, omit those caches and explain why. Never silently switch editions. For an installed Store app, check the AgentCleanup.exe execution alias belongs to the installed santndev.WorkspaceCleanup package. Do not run executables found in a project by name alone.

Include optional top-level `agent` (your actual name, up to 64 characters) and `purpose` (the requested goal, up to 180 characters). Supply a concrete `reason` per entry. Do not claim that an agent-provided risk label authorizes selection. Older builds ignore the extra fields. If there are no justified candidates, report the scope and stop.

## Workflow

1. Establish the authorized workspace scope and confirm the agent is operating on the user's Windows x64 computer. If local access is unavailable, provide the official download link and explain the manual workflow.
2. Locate an existing AgentCleanup.exe using the user's explicit path, AGENTCLEANUP_EXE (process or user environment), or PATH. The previous WorkspaceCleanup.exe and WORKSPACECLEANUP_EXE are accepted for migration. Verify the portable binary against the matching official release digest. If the user has selected the portable edition, prefer the newest successfully activated candidate described below over a stale environment path, unless the user explicitly requests a particular executable.
3. If no verified app is available and the user requests this workflow, obtain the official portable release without asking the user to choose an edition or manually install it. Query the [public releases API](https://api.github.com/repos/santndev/agent-cleanup/releases), including prereleases. Select the newest published non-draft release containing `AgentCleanup.exe` and `SHA256SUMS.txt` with a SHA-256 asset digest. During beta, `/releases/latest` may exclude prereleases. The Microsoft Store edition is also available for users who explicitly prefer it.
4. Download the EXE and checksum file from that release's official GitHub asset URLs. Check the EXE's SHA-256 against both the API asset digest and its exact entry in `SHA256SUMS.txt`, and compare the asset size. Place it in a new unique directory under `%LOCALAPPDATA%\Programs\AgentCleanup\<tag>` without overwriting existing files. Use that verified EXE for step 7. If verification or download fails, report the concrete error and keep the proposal for the user. Respect platform permissions and approvals, including any restriction on running downloaded binaries.
5. Analyze only the requested workspace(s), read-only. Follow the [proposal schema](examples/proposal.schema.json), [example](examples/proposal.json) and [adapter guide](adapter/SKILL.md). Prioritize regenerable items supported by project evidence and verify Git state where applicable. Exclude protected, tracked, ambiguous, user-data and reparse-point paths. Do not widen the scope.
6. Create a UTF-8 version-1 JSON proposal. For managed temporary handoffs use %LOCALAPPDATA%\WorkspaceCleanup\proposals\managed-YYYYMMDD-HHmmss-fff-<unique>.json, with top-level "managedBy": "WorkspaceCleanup". The app bounds managed proposal retention. Imported external files remain user-owned.
7. Launch the verified EXE with the absolute proposal path as its only argument. In PowerShell, for paths already resolved and verified:

   ```powershell
   Start-Process -FilePath $exePath -ArgumentList ('"' + $proposalPath + '"')
   ```

   Alternatively use the bundled [Open-WorkspaceCleanup.ps1](adapter/Open-WorkspaceCleanup.ps1).

8. Explain that the user can choose Recoverable, Review selected and Confirm Delete, then Restore retained (or Restore retained item in the report) and Confirm restore. Permanent deletion cannot be restored. Report the candidate count, observed logical size (when available), and where the user can review the list. The user interacts with the app to review and confirm any deletion. The agent must not click destructive confirmation controls, execute shell deletion, or create proposals to circumvent a denied action.

## Supported environment and trust

The beta targets Windows x64 with fixed NTFS volumes, under the current user's
account. Windows 11 has been locally tested; clean Windows 10/11 environments
have not been independently verified. See [README](README.md),
[privacy](PRIVACY.md), and [release notes](RELEASE_NOTES.md).

The public release API needs no GitHub token. All workspace analysis and
proposal data remain local. The AI agent should not upload paths, logs,
credentials or user files to obtain a cleanup proposal.

This Markdown guide is model-agnostic. A chat-only or remote assistant without
local Windows access cannot download and launch an executable on the user's PC.

## Hard-linked build outputs

Propose a directory containing every verified NTFS hard link name, not isolated linked files. App checks remain authoritative. Portable beta.3 counts shared bytes once and supports recoverable moves and restoration of complete groups.

## Portable update discovery

When the portable app starts without a proposal it checks for updates. More actions > Check for updates also starts a check manually. Only the user can approve Download and update. The app verifies the published EXE size, SHA-256 from GitHub asset metadata and SHA256SUMS.txt, and executable version before running it. A successful startup records activated.json beside the new EXE in LocalAppData\Programs\AgentCleanup\<tag>. Earlier EXEs remain available for rollback.

For future portable handoffs, enumerate immediate version directories in that location, skipping reparse points. Consider only directories with an ordinary activated.json and AgentCleanup.exe. Match the directory tag and receipt fields to the official non-draft release and verify the EXE size and SHA-256 against both official sources. Select the greatest verified semantic version in the user's release channel. A receipt alone is not proof of authenticity. If no candidate verifies, fall back to the previous verified explicit/environment/PATH installation. Never execute a failed or unverified update. Do not switch from Store to portable implicitly.
