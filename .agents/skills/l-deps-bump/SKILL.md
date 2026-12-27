---
name: l-deps-bump
description: Combine dependency maintenance with native advisory comparisons.
disable-model-invocation: true
---

One explicit invocation. Use composite() from scripts/agent-workflows/composite.mjs
with native report, review and apply callbacks. Inventory once and include the
local l-zudo-bump plan once. Never recursively invoke another skill.
Capture pnpm audit --json per pnpm lock and npm audit --json per npm lock,
or the supported native equivalent elsewhere. Separate network, unsupported
and auth failures from findings. Stop on incomplete data. Inspect Cargo.lock
separately with supported Rust tooling. Never audit deployed services.

Reconcile published remediation versions and compatible third-party patch/minor
updates with that plan by root. Review notes, package diffs, peers, consumers,
pins and generated resources per .agents/skills/l-zudo-bump/SKILL.md.
No automatic majors, forced fixes, blanket overrides, policy changes,
suppression or npm install in pnpm projects. Dry-run stops at report with
no writes or installs. After explicit authorization apply one reviewed batch
per affected root with its pinned manager, then reinstall, verify frozen,
test and compare final native reports. Record versions, rationale, tests,
resolved and remaining advisories and blockers. Never release.
