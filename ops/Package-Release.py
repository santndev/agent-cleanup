# Package only the explicitly reviewed public release files.
from pathlib import Path
import hashlib
import zipfile

root = Path(__file__).resolve().parent.parent
dist = root / "dist"
exe = dist / "AgentCleanup.exe"
if not exe.is_file():
    raise SystemExit("Build the release before packaging")
files = {
    "AgentCleanup.exe": exe,
    **{name: root / name for name in (
        "README.md", "AI-QUICKSTART.md", "llms.txt", "LICENSE", "THIRD_PARTY_NOTICES.txt", "PRIVACY.md",
        "RELEASE_NOTES.md", "SECURITY.md",
        "assets/AgentCleanup-icon.png",
        "examples/proposal.schema.json", "examples/proposal.json",
        "adapter/Open-WorkspaceCleanup.ps1", "adapter/SKILL.md",
    )},
}
archive = dist / "AgentCleanup-windows-x64.zip"
with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as package:
    for name, path in sorted(files.items()):
        info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = 0o644 << 16
        package.writestr(info, path.read_bytes(), compresslevel=9)
with zipfile.ZipFile(archive) as package:
    if package.testzip() is not None or sorted(package.namelist()) != sorted(files):
        raise SystemExit("Archive verification failed")
sums = []
for path in (exe, archive):
    sums.append(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.name}")
(dist / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n", encoding="ascii")
print("\n".join(sums))
