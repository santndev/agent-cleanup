# AgentCleanup 0.2.0-beta.3

- AI proposal context, copyable one-prompt workflow, clear blocked reasons and direct recovery menu.
- Stable selection layout and explicit cleanup error feedback.
- Full NTFS hard link groups within a selected directory are supported, with transactional operations and one count of shared data.
- Preserve directory indexing attributes during recovery. Retain NTFS file identities and prevent restore collisions.
- Open restore review via `--review-restore` and confirm in the app.
- Verified on an actual Rust project: all 27 files recovered, both hard link names preserved, matching File ID and SHA-256, recovery receipt removed.

Download the Windows x64 portable ZIP or standalone EXE and verify SHA256SUMS.txt. This beta is unsigned. The separate Store submission remains pending.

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
