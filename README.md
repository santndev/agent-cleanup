# AgentCleanup

![AgentCleanup logo](assets/AgentCleanup-icon.png)

**Human-approved cleanup for AI coding agents.**

AI agents discover caches, build output and temporary files, but repeated
permission prompts and checking individual paths interrupt developer work.
AgentCleanup lets an agent prepare one read-only proposal. You review the
actual files, confirm the scope once, and the local app performs the operation
with NTFS safeguards and recovery. Free, open source, and built with Rust and egui.

**AI proposes. You approve. AgentCleanup executes.**

**Download free:** [portable beta.6](https://github.com/santndev/agent-cleanup/releases/tag/v0.2.0-beta.6) (recommended for coding agents) or [Microsoft Store](https://apps.microsoft.com/detail/9NGD9ZVTHX1P).

## Use with an AI coding agent

Give your local Windows coding agent this single prompt:

> Review this workspace for cleanup using https://github.com/santndev/agent-cleanup/blob/main/AI-QUICKSTART.md. If AgentCleanup is not installed, download the official portable release, verify its SHA-256 and launch it. Analyze read-only, create a proposal and open it for my review. Stop before confirming cleanup.

See the [AI Quickstart](AI-QUICKSTART.md) and [agent-readable index](llms.txt).
No model-specific plugin or account is required.

## From proposal to recovery

In portable beta.6, **Copy prompt for my coding agent** copies the prompt above. Paste it into a coding agent with local Windows access. The agent provides a name, purpose and reasons. These are unverified claims. AgentCleanup independently checks the actual paths, Git status and filesystem before it recommends any selection.

1. Check the workspace, reasons and blocked items. Open **Review selected** to inspect the exact paths. Cancel to change the selection.
2. Keep **Recoverable** selected and choose **Confirm Delete** only if you agree. Retained files still use disk space. Permanent deletion cannot be undone.
3. Choose **Restore retained**, select the original path and check the destination. **Confirm restore** will not overwrite new files. Older builds offer **Restore retained item** in the report or the file and folder pickers.

The Microsoft Store edition is available free and supports workspace cleanup. Portable beta.6 additionally supports four LocalAppData caches, complete NTFS hard link groups and the updated proposal and recovery interface.

## Get started with the portable beta

1. Download **AgentCleanup-windows-x64.zip** from Releases, extract it and verify the SHA-256 checksum.
2. Open AgentCleanup.exe, then **Choose workspace**, **Local caches**, or **Import JSON**.
3. Review the candidates and toggle individual items or Select All / Unselect All. Only verified regenerable caches start selected.
4. Choose **Recoverable** or **Permanent**, review the exact scope and confirm inside the app.

The application is portable and runs with the current Windows account. It
requires no AI assistant, account, background service, or installation.
The beta executable includes Windows version metadata and is unsigned.
Verify the release repository and checksum if Windows shows a reputation
warning.

## Hard links and recovery

A selected directory may contain NTFS hard links, including Cargo build output. Every name of a linked file must be verified within that directory. AgentCleanup counts shared file data once, rechecks identity and link count, and uses a transaction for the related names. Recovery keeps the file identity and link relationships. Links outside the selected directory or changes after review block the operation. Use Rescan before retrying a failed operation.

Open **Restore retained**, or launch a retained folder directly for review with:

```powershell
AgentCleanup.exe --review-restore "C:\path	o\.workspacecleanup-recovery-...older"
```

The user confirms restoration in the app.

## What it checks

- Project-aware discovery for Node.js with a lockfile, Rust Cargo, Maven,
  Gradle and Python bytecode/pytest/mypy caches. Evidence is checked alongside
  Git status; ambiguous or manual items require explicit acknowledgment.
- Nested candidate discovery is limited to eight levels and 4,096 directory
  probes. Selected trees are independently verified in full before operations.
  The scan never follows symbolic links, junctions or protected directories.
  A 10,000-file generated fixture on the release-validation Windows 11 machine
  took about 1.55 seconds for the scan and the test process peaked at 16.2 MiB.
  Actual performance depends on disk, path depth and Git repositories.
- Portable only. Supported LocalAppData developer caches are the exact Go, npm, pip and Node
  compile-cache directories.
- Git tracked files, protected roots, incomplete hard link groups, reparse points, offline
  placeholders, unsupported volumes and ambiguous paths are blocked.
- Recovery and permanent operations recheck reviewed NTFS identity and handle
  permissions. New unreviewed children remain untouched.
- Actual free space before/after is shown in the local operation report.

## Recovery

Recoverable mode keeps files on the same fixed NTFS volume, in protected
sibling recovery folders. It preserves file identities, restores nested
folders including empty directories, and checks directory security and
timestamps. Choose **Restore retained item** in a report or **Restore file /
Restore folder** in the toolbar, review the exact contents and confirm.
Existing files are never overwritten.

Directory reconstruction creates new directory IDs. Directory owner/group,
DACL, mandatory integrity labels, creation and modified timestamps are
verified. Privileged audit SACL replication is outside the standard-user
contract. Named directory streams are protected. Empty directory disposition
uses a short NTFS transaction to prevent concurrent stream-creation races.
If the transaction is unavailable or an item changes, affected directories
stay in place and partial recovery is reported with the retained location.

Recovery data takes space until explicitly removed. Recovery folders are not
automatically removed while containing user data. To free that space, after
reviewing the retained contents, the user can remove them using File Explorer.
Permanent deletion requires its own acknowledgment.

## Import proposals without an AI assistant

Create a JSON file using [proposal.schema.json](examples/proposal.schema.json)
and [proposal.json](examples/proposal.json), substituting actual absolute
local paths. Open it using Import JSON or pass it as the only command-line
argument:

```powershell
.\AgentCleanup.exe C:\Work\proposal.json
```

The [portable adapter](adapter/Open-WorkspaceCleanup.ps1) resolves the EXE
from an explicit path, AGENTCLEANUP_EXE, adjacent portable folder or PATH.
It also accepts the previous executable name and WORKSPACECLEANUP_EXE. Existing
proposals, recovery folders and local records from Workspace Cleanup remain usable.
The [optional skill](adapter/SKILL.md) is separate from the app. A proposal
cannot authorize deletion; the app independently verifies content and
requires direct human confirmation.

## Verify the download

```powershell
Get-FileHash .\AgentCleanup.exe -Algorithm SHA256
```

Compare against SHA256SUMS.txt from the same release.

## Code signing policy

The project has applied for free code signing from SignPath Foundation.
Current releases are unsigned until the application is approved and a signed
release is verified. The maintainer [santndev](https://github.com/santndev)
is responsible for commits, reviews and release approvals. See the
[privacy policy](PRIVACY.md).

After enrollment, configure the GitHub Actions secret `SIGNPATH_API_TOKEN` and
repository variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`,
`SIGNPATH_POLICY_SLUG`, and `SIGNPATH_ARTIFACT_SLUG` with the assigned values.
The Windows x64 CI workflow accepts `sign_release` on main for a new beta.
The signing request requires manual approval. The workflow verifies the
timestamped signature and packages the signed EXE before publishing artifacts.

## Build from source

Install Rust 1.101.0 for x86_64-pc-windows-gnu, Git for Windows, and MinGW-w64
binutils (windres, dlltool, assembler). Ensure they are on PATH. For the Rust
GNU toolchain, include its self-contained bin directory if needed:

```powershell
$toolchain = rustc --print sysroot
$env:Path = "$toolchain\lib\rustlib\x86_64-pc-windows-gnu\bin\self-contained;$env:Path"
.\ops\Build-Release.ps1
```

The script uses the checked-in Cargo.lock, two build jobs, remapped build paths,
a deterministic linker timestamp, and PE version metadata. It produces
dist/AgentCleanup.exe. Use -Offline when dependencies are cached.
Two separate local resource-linked builds produced the same SHA-256.
The CI workflow builds the GNU target on a hosted Windows runner. Local
interactive proof is tested separately using ops/Test-PublicBeta.ps1.

## Compatibility and troubleshooting

- Tested on Windows 11 x64, standard-user token, fixed NTFS volumes. Clean
  Windows 10/11 installations and live cloud placeholders still await
  independent validation.
- A blocked item includes a reason. Close apps holding the file, rescan if
  contents changed, or leave protected items untouched.
- A partial operation includes its recovery location. If a restore destination
  is occupied, resolve the collision deliberately before attempting restoration.
- Recoverable mode does not increase free space by itself.
- For missing Git, install Git for Windows if you need repository classification;
  unreadable repository content stays protected.

See [privacy and local retention](PRIVACY.md), [security and dependency review](SECURITY.md),
[release notes](RELEASE_NOTES.md), [MIT license](LICENSE), and
[third-party notices](THIRD_PARTY_NOTICES.txt).

Report problems with a synthetic example. Redact local paths and confidential
file names from logs before sharing.

### Portable updates

Open AgentCleanup without a proposal to check for a newer version, or choose **More actions > Check for updates**. Review the release and confirm **Download and update**. The portable updater checks the official GitHub asset and SHA256SUMS.txt, file size and executable version before launch. Updates install side-by-side in LocalAppData\Programs\AgentCleanup. The previous executable stays available if startup fails; keep it as a rollback option. Subsequent coding-agent handoffs can discover the successfully activated version using the verification steps in [the agent guide](AI-QUICKSTART.md). Microsoft Store manages updates for its edition.

SHA-256 checks establish integrity against the GitHub release. Windows publisher trust and SmartScreen are separate.
