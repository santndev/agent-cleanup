---
name: workspace-cleanup
description: Analyze local Windows workspace candidates read-only and open the portable Workspace Cleanup proposal for human review.
---

# Workspace cleanup proposal adapter

Resolve only the authorized workspace scope. Perform a bounded, read-only
scan without following reparse points. Prioritize independently substantiated
regenerable artifacts; leave tracked data, source, release artifacts,
configuration, and user data out of suggestions. Never turn a refused
deletion into a proposal.

Write a UTF-8 version-1 JSON proposal following
../examples/proposal.schema.json. Use absolute local drive paths and concrete
reasons. Logical sizes are optional and must be observed. The application
performs its own verification and requires the user to Review and Confirm.

Open the proposal using the companion script:

```powershell
.\adapter\Open-WorkspaceCleanup.ps1 -Proposal C:\Work\proposal.json -Executable C:\Apps\WorkspaceCleanup.exe
```

The explicit executable path is optional if WORKSPACECLEANUP_EXE or PATH
points to the application. Do not execute deletion commands, automatically
confirm, or operate destructive UI controls on behalf of the user.
