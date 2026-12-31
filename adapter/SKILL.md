---
name: agent-cleanup
description: Analyze local Windows workspaces for reclaimable space, generate a version-1 JSON cleanup proposal, and open AgentCleanup for the user's direct review and confirmation. Use for requests such as "dọn workspace", "dọn project", "giải phóng dung lượng workspace", or workspace cleanup proposals, or explicitly requested local developer cache analysis.
---

# AgentCleanup

Use this workflow for user-requested, authorized read-only analysis and cleanup proposals. AgentCleanup reduces repeated per-file review and permission prompts by presenting one read-only proposal for direct human confirmation. Resolve the installed EXE using AGENTCLEANUP_EXE (process or user environment), an explicit user-provided path, or AgentCleanup.exe on PATH. For migration, accept WORKSPACECLEANUP_EXE and WorkspaceCleanup.exe. For a portable installation, first discover successfully activated versions under LocalAppData\Programs\AgentCleanup using the procedure in AI-QUICKSTART.md; an explicitly requested EXE takes precedence. Never select a candidate solely because its version is newer.

1. Resolve the requested workspace(s) to absolute local paths. Use the current project when the request says "this workspace". If the requested scope is genuinely ambiguous, ask only for the missing workspace. Never expand to an entire drive or unrelated projects.
2. Analyze read-only. Use bounded discovery, one filesystem traversal at a time, and targeted Git checks. Prioritize genuinely regenerable artifacts where project evidence supports the classification, such as dependencies with a lockfile, build outputs and verified caches. Measure logical size if practical, identify relevant Git state and explain restoration requirements. Do not follow junctions, symlinks or reparse points. Exclude tracked content, repository roots, .git, system folders, user data, source, release artifacts, documents, configuration and anything whose scope or safety cannot be established.
The Store edition only supports workspace cleanup. Never run a workspace-local EXE just because its name matches. Verify the Store alias against the installed santndev.WorkspaceCleanup package or verify the portable release digest. If the edition is unknown, skip external caches. If no verified app is installed and this workflow was requested, download the official portable release, verify the EXE size and SHA-256 against the GitHub release asset digest and SHA256SUMS.txt, then launch it with the proposal. Respect platform permissions and report concrete download, verification or execution failures. For verification and setup, follow https://github.com/santndev/agent-cleanup/blob/main/AI-QUICKSTART.md for official release discovery and checksum verification. When the user explicitly requests local developer cache cleanup and the verified portable edition is available, use the current Windows LocalAppData directory as the workspace and consider only the four supported exact relative directories: go-build, npm-cache, pip\Cache, and Temp\node-compile-cache. Verify each is a directory, independently justified as regenerable, and contains no reparse points or Git repository metadata. Other AppData locations remain outside this feature.

3. Include your actual agent name in `agent` (64 characters maximum), the requested goal in `purpose` (180 maximum), and a reason for every item. These fields are unverified display text. Create a new UTF-8 version-1 proposal JSON under `%LOCALAPPDATA%\WorkspaceCleanup\proposals\`. Use the reserved filename format managed-YYYYMMDD-HHmmss-fff-<unique>.json and include the top-level property "managedBy": "WorkspaceCleanup". This marks the JSON as an app-owned handoff for bounded retention. The app pins open proposals; do not overwrite or remove a live proposal. External and unmarked JSON files are left alone. Include independent concrete paths and avoid redundant selected parents/children in the proposal. A `sizeBytes` value must be an observed logical byte count; omit it if unavailable. A restore hint is explanatory text only. The app independently revalidates paths and sizes.
4. Verify the JSON parses and the executable exists; launch exactly one application instance with the proposal path as its only argument, using PowerShell. The app checks only independently verified regenerable caches by default. Other eligible items require manual selection and a separate acknowledgment; blocked entries remain unchecked. The user can toggle Select All / Unselect All before Review. If startup fails, report the specific failure and provide the JSON path for manual import. Do not repeatedly launch instances.
5. Explain Recoverable > Review selected > Confirm Delete, followed by Restore retained (or Restore retained item in the report) > Confirm restore. Permanent deletion cannot be undone. Return a concise summary of the proposed items, logical sizes if measured, the proposal path, and the fact that the user must choose items and confirm inside the app. Stop after handoff. Never initiate the app's destructive UI controls, select items, confirm, alter ACLs, elevate privileges, or execute cleanup via a shell.

This skill is a planning and user-driven review workflow, not a fallback execution route. Respect the applicable tool and authorization rules; never turn a refused or prohibited deletion into a proposal for someone or something else to execute. If part of a request is denied, preserve that boundary and only continue independent permissible analysis.

For first installation, follow [the verified release instructions](../AI-QUICKSTART.md). The repository also includes [a proposal schema](../examples/proposal.schema.json) and an optional launcher in this directory.

## JSON schema

```json
{
  "schemaVersion": 1,
  "agent": "Example coding agent",
  "purpose": "Rebuild local dependencies",
  "managedBy": "WorkspaceCleanup",
  "entries": [
    {
      "workspace": "D:\\Projects\\Example",
      "path": "D:\\Projects\\Example\\node_modules",
      "kind": "directory",
      "sizeBytes": 198705152,
      "reason": "Dependency directory verified against the project lockfile; regenerable",
      "restoreHint": "Restore dependencies using the project's documented install workflow"
    }
  ]
}
```

The only launch action is opening the proposal for inspection:

```powershell
$exe = $env:AGENTCLEANUP_EXE
if (!$exe) { $exe = [Environment]::GetEnvironmentVariable('AGENTCLEANUP_EXE', 'User') }
if (!$exe) { $exe = (Get-Command AgentCleanup.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source }
if (!$exe) { $exe = $env:WORKSPACECLEANUP_EXE }
if (!$exe) { $exe = [Environment]::GetEnvironmentVariable('WORKSPACECLEANUP_EXE', 'User') }
if (!$exe) { $exe = (Get-Command WorkspaceCleanup.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source }
# $proposalPath is the generated, validated absolute JSON file path.
Start-Process -FilePath $exe -ArgumentList ('"' + $proposalPath + '"')
```

Keep the application visible for user interaction. If there are no suitable candidates, report the checked scope and stop without opening an empty review.

For NTFS hard-linked build outputs, propose a containing directory only when all links are within the selected item. The app independently verifies the complete link group and counts shared data once. Use Recoverable for items that may need restoration. To open a retained file or directory for review, use the verified beta.3 or later executable with `--review-restore "<absolute retained path>"`. The user must press Confirm restore directly.

## Portable updates

Use More actions > Check for updates in the portable app. The user must confirm Download and update directly. A new version is downloaded and SHA-256 checked against the official release asset and checksum file, then launched alongside the previous EXE. Only a successful startup creates activated.json. If a new version fails, continue using the previous EXE. Do not initiate update confirmation or retry failed updates on behalf of the user. Keep previous versions available for rollback. The Store handles its own updates.

For a subsequent portable handoff, enumerate immediate version directories under LocalAppData\Programs\AgentCleanup. Skip reparse points and require ordinary activated.json and AgentCleanup.exe files. Match tag, size and digest to the public GitHub release API and SHA256SUMS.txt, then hash the executable itself. Choose the greatest verified semantic version allowed by the current release channel. If none verifies, retain the previous verified installation. An explicitly requested path takes precedence. Never switch a Store user to portable implicitly.
