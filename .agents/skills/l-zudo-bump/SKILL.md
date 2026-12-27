---
name: l-zudo-bump
description: Plan reviewed updates to first-party packages and coordinated pins.
disable-model-invocation: true
---

From root run `node scripts/agent-workflows/resolve-bumps.mjs all --json`
or replace all with exact package names. Default plan only. Forward --dry-run
throughout, with no writes, installs, copies or commits. Stop on errors.
Compare published notes and package diffs with APIs, defaults and consumers.
Review peer compatibility, templates, catalogs, overrides, generated or
vendored assets and ZUDO_DEPS_PINS.md even if the plan has no changes.
Resolve stale tags and graduation explicitly. Never downgrade.

Only after explicit review and authorization pass --apply with the returned
plan fingerprint. Update affected consumers, all zfb carriers and co-version
pins in scripts/lib/toolchain-contract.mjs together. Install with the pinned
manager at each affected lock root, review lock changes and refresh admitted
facts via `node scripts/package-facts.mjs --refresh` only after auditing them.
Check theme packs, frozen installs, frontend, runtime and pnpm b4push.
Record old/new versions, reasons, results and holds. No release.
