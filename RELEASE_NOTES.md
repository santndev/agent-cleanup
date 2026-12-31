# AgentCleanup 0.2.0-beta.7

- Recognizes Git for Windows installed through Scoop, including custom SCOOP directories. The resolved executable must remain inside Scoop's Git app directory.
- Preserves Git tracked-file checks and blocks repository cleanup when Git cannot be verified.
- Includes the DirectX 12 portable interface and one-prompt setup from beta.6.

Windows x64 portable prerelease, unsigned. Verify SHA256SUMS.txt before running. Scoop support has local regression coverage and awaits validation on the reported Windows Server environment.

# AgentCleanup 0.2.0-beta.6

- Portable Windows GUI uses DirectX 12, including systems whose OpenGL implementation is older than 2.0. Support on Windows Server 2022 and WARP remains to be verified on the target system.
- The copied agent prompt now explicitly requests an official portable download and SHA-256 verification when AgentCleanup is absent.
- Test subprocesses run without opening console windows.

Windows x64 portable prerelease. Verify SHA256SUMS.txt before running. The executable is unsigned. Previous beta.5 portable builds can offer this update for user confirmation.

# AgentCleanup 0.2.0-beta.5

- Portable-first distribution, with automatic release checks at standalone startup and manual checks under More actions.
- User confirmation before download. Verification of the official GitHub EXE digest, SHA256SUMS.txt, size and executable version before launch.
- Side-by-side version installation. A successful startup activates the new version; startup failures leave the previous version available.
- Updated one-prompt agent instructions and portable version discovery for subsequent handoffs.
- Existing review, recoverable cleanup and NTFS hard-link protection remain supported.

Windows x64 portable beta. The initial beta.5 download is required to enable future in-app updates. Download the ZIP or standalone executable and check SHA256SUMS.txt. The portable executable is unsigned. The separate Microsoft Store edition uses Store-managed updates.

# AgentCleanup 0.2.0-beta.4

- New AI-native brand and Windows icon.
- One-prompt entry point, adaptive right-aligned toolbar, secondary import menu, and consistent dark/light themes.
- Click data cells to select; explicit Details and Open containing folder actions in each row.
- Redesigned review, recovery and operation report dialogs, with clear permanent deletion warnings and required acknowledgements.
- Improved layout at the minimum window size and stable selection controls.
- Complete NTFS hard link groups and recoverable cleanup remain supported.

Download the free Windows x64 portable ZIP or standalone EXE. Verify SHA256SUMS.txt. The portable beta is unsigned. A separate Microsoft Store update is subject to certification.

# AgentCleanup 0.2.0-beta.3

- AI proposal context, copyable one-prompt workflow, clear blocked reasons and direct recovery menu.
- Stable selection layout and explicit cleanup error feedback.
- Full NTFS hard link groups within a selected directory are supported, with transactional operations and one count of shared data.
- Preserve directory indexing attributes during recovery. Retain NTFS file identities and prevent restore collisions.
- Open restore review via `--review-restore` and confirm in the app.
- Verified on an actual Rust project: all 27 files recovered, both hard link names preserved, matching File ID and SHA-256, recovery receipt removed.

Download the Windows x64 portable ZIP or standalone EXE and verify SHA256SUMS.txt. This beta is unsigned. The workspace-only Store edition is available free at https://apps.microsoft.com/detail/9NGD9ZVTHX1P.

# AgentCleanup 0.2.0-beta.2

AgentCleanup is the new name for Workspace Cleanup. AI proposes, you approve, and AgentCleanup executes. This beta retains existing proposal and recovery compatibility.

## Highlights

- Portable Rust + egui application, no installation or account.
- Review-based cleanup from local folders or version-1 JSON proposals.
- Context-aware discovery of regenerable project caches, Git protection,
  explicit manual and permanent confirmation, and measured free-space reports.
- Recoverable file and directory operations using verified NTFS handles,
  including empty directories and safe restoration without overwriting files.
- Bounded nested discovery, including a 10,000-file scan regression.
- Bounded local report and proposal retention, accessible selection controls,
  and portable adapter scripts.

## Download

Use `AgentCleanup-windows-x64.zip` for the complete portable package.
Extract and run `AgentCleanup.exe`. The standalone EXE is also provided.
Verify the SHA-256 using `SHA256SUMS.txt`. No administrator privileges are
required.

## Beta scope

Windows 11 x64, fixed NTFS volumes, medium-integrity local account were tested.
36 regression tests passed, including directory recovery and concurrency cases.
Windows 10/11 clean installations and live cloud placeholders were not
independently tested for this release. Unsupported volumes, hard links,
reparse points, ambiguous paths and long destination paths fail closed.
Recoverable mode retains allocated space until the retained data is removed.
Directory reconstruction preserves standard-user security and timestamps;
directory IDs may change, and audit SACL replication is outside this contract.
Directory disposition requires NTFS transaction support. If it is unavailable,
the app reports a partial operation and preserves affected directories.

The binary includes version metadata and is unsigned. Windows reputation
systems may show a warning for a newly released unsigned executable. Verify the
publisher repository and checksum before running.

See the README, PRIVACY.md, LICENSE and THIRD_PARTY_NOTICES.txt.
