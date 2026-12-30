# Security

Report suspected vulnerabilities privately through the repository's private
vulnerability reporting feature when available. If unavailable, open an issue
with only a brief request for a private contact. Do not include credentials,
sensitive paths, or a destructive proof of concept in public issues.

The beta is a local-only file operation tool. It requires explicit user review
and does not fall back from recoverable mode to permanent deletion.

## Dependency review

The release's 146 resolved Windows GNU x64 dependency packages were queried
against OSV. Two informational maintenance advisories were found:
[RUSTSEC-2024-0436](https://rustsec.org/advisories/RUSTSEC-2024-0436.html)
(paste) and [RUSTSEC-2026-0192](https://rustsec.org/advisories/RUSTSEC-2026-0192.html)
(ttf-parser). Both are transitive dependencies with no fixed version for the
maintenance advisory. No vulnerability findings were returned for the tested
versions. The font parser consumes bundled fonts and the local Windows UI font;
the app does not import fonts through proposals.
