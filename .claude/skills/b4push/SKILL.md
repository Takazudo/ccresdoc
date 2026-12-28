---
name: b4push
description: >-
  Run the repository's pre-push validation (`pnpm b4push`): frozen install and dependency contract,
  frontend and Settings tests, Rust fmt/clippy/tests, native zfb build, runtime probes, package facts,
  and actual-key Chromium browser navigation. Use when: (1) Completing a PR or feature implementation,
  (2) Before pushing significant changes, (3) After large refactors or multi-file edits, (4) User says
  'b4push', 'before push', 'check everything', 'run all checks', or 'ready to push'.
user-invocable: true
allowed-tools:
  - Bash
---

# Before Push Check

Run `pnpm b4push` from the project root. The step list is
`scripts/run-b4push.sh`; every step must pass.

The browser step needs the pinned Playwright Chromium. Install it once with
`pnpm --dir app exec playwright install chromium`.

b4push does not run the theme-pack validation or its standalone Node test; run
them first when theme packs are affected:

```sh
pnpm --dir app run validate:theme-packs
pnpm --dir app run test:theme-packs
pnpm b4push
```

An isolated checkout needs no machine-wide queue installation. Heavy steps
run directly in CI or when no local guard is configured or discovered.
Outside CI, b4push uses a nonempty `HEAVY_GUARD` path or the first executable
`scripts/heavy-guard.sh` under `~/.claude` or `~/.codex`. Keep host resource
limits and supervision in place. A broken explicit path fails the step.

## What it does not cover

b4push excludes the `ccresdoc` Tauri crate from clippy/test on every host, macOS
included. It does not run the macOS arm64 packaged app/WebView gate
(`scripts/test-macos-package.sh`) or any native/manual acceptance. Run those
separately on that host and report them separately.

## On failure

1. Read the output to find the failing step.
2. Fix what you can: `cargo fmt` for formatting; address clippy lints and failing
   tests; install Chromium if the browser step reports it missing; for the app
   build, confirm the frozen install completed and rerun
   `pnpm --dir app exec zfb build`.
3. Re-run `pnpm b4push` and report the final status.

Only the guard prints `heavy-guard: verdict=PASS|FAIL|ENV_SUSPECT`.
A queue timeout (guard status 75) means the step never ran. The runner
records a failure and exits 1. Do not retry outside the queue.
On `ENV_SUSPECT`, rerun once. If it is still red with
no assertion, type or lint error, defer that step to CI under a
`deferred-verification` issue and report it as deferred, never as passed.
