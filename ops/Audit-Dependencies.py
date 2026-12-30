# Audit the locked Windows graph against OSV. No local paths are sent.
import json
import subprocess
import urllib.request

metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--filter-platform", "x86_64-pc-windows-gnu",
     "--format-version", "1"], text=True, encoding="utf-8"
))
resolved = {node["id"] for node in metadata["resolve"]["nodes"]}
packages = [p for p in metadata["packages"] if p["source"] and p["id"] in resolved]
query = {"queries": [
    {"package": {"ecosystem": "crates.io", "name": p["name"]}, "version": p["version"]}
    for p in packages
]}
request = urllib.request.Request(
    "https://api.osv.dev/v1/querybatch",
    data=json.dumps(query).encode("utf-8"),
    headers={"Content-Type": "application/json"},
)
with urllib.request.urlopen(request, timeout=30) as response:
    results = json.load(response)["results"]
if len(results) != len(packages):
    raise SystemExit("Incomplete OSV response")
informational = {"RUSTSEC-2024-0436", "RUSTSEC-2026-0192"}
unexpected = []
for package, result in zip(packages, results):
    for finding in result.get("vulns", []):
        advisory = finding["id"]
        print(package["name"], package["version"], advisory)
        if advisory not in informational:
            unexpected.append(advisory)
print(f"Audited {len(packages)} packages; unexpected findings: {len(unexpected)}")
if unexpected:
    raise SystemExit(1)
