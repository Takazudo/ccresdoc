---
name: l-release-audit
description: Inspect delivery scope and documentation gaps without changing state.
---

Read-only, standalone. Accept a candidate SHA or PR and intended targets.
Resolve each last verified delivered SHA from published Release, peeled tag,
downloaded checksums and prior ledger. Block unknown history. Inspect
`git diff --name-status <delivered> <candidate>` plus full patches and history,
including generated changes and bot commits. For first delivery inspect the
whole tree. Compare actual scope with the request and flag extras.

Return a table per target and affected API, defaults, migrations, README,
language guide, example, template, skill, package changelog and release note.
Give path and evidence, gap, reason, suggested correction, compatibility
level, smoke coverage and ship/skip decision. Mark irrelevant surfaces with
reasons. Include the native runtime, packaged resources and privacy boundary.
No edits, installs, builds, comments or dispatches. Repeat on the final head.
