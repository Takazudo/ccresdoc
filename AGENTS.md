# CCResDoc

macOS arm64 Tauri app that renders configured local document sources (initially
Claude Code at `~/.claude`, enabled, and Codex at `~/.codex`, disabled) as a
zudo-doc site. Rust generators/watchers (`crates/ccresdoc-claude-md`) write MDX
in-process; the host spawns the native `zfb` binary and navigates the WebView
after semantic readiness.

## Rules

- **Node is a setup/build tool only.** `node_modules` comes from
  `pnpm install --frozen-lockfile`; nothing may need Node at app runtime.
- **Run the native carrier, never the wrapper.** The host resolves
  `<workspace>/node_modules/@takazudo/zfb-<platform>/zfb`. `node_modules/.bin/zfb`
  is a Node-shebang wrapper and would reintroduce a runtime Node dependency.
- **The zfb config ends with `plugins: []`.** zudoDoc contributes Node-hosted
  plugins and package routes; CCResDoc owns routes (`app/pages/`) and content
  generation, so an empty final override keeps `zfb dev` from spawning a Node host.
- **Toolchain versions live in one place.** The audited `@takazudo/zfb*` /
  `@takazudo/zudo-doc` tuple, runtime peers, Node and pnpm pins are written by
  hand in `scripts/lib/toolchain-contract.mjs`; validators compare manifests,
  lockfiles and installed trees against it. Change versions there and in the
  manifests, not in docs.
- **Port 4892 is the authored default**, not a guarantee. When it is occupied the
  host may pick a free loopback fallback; it never signals or kills a foreign
  port owner.
- **Never claim macOS results from Linux.** Linux CI, the staged runtime probe
  and the Chromium harness do not prove packaged `.app`, WKWebView, AppKit menu
  or FSEvents behavior. Those gates run on a macOS arm64 host; see
  [`docs/architecture/verification-matrix.md`](docs/architecture/verification-matrix.md).
- Packaging is privacy-scoped: the staged runtime workspace admits only
  release-owned files and never generated source namespaces or user paths.
- Keep dependency behavior and product guidance project-local; do not copy
  private provenance into this repository.
- For Tauri work, consult `/tauri-wisdom` (esp. `recipes/doc-viewer-app.mdx`).

## Per-directory context

Read the matching file before touching a subdirectory:

- `crates/AGENTS.md` — generator crate and the Tauri-free host-domain test crate
- `src-tauri/AGENTS.md` — host: sidecar, workspace copy, menus, macOS build floor
- `app/AGENTS.md` — zfb frontend: hoisted install, MDX content contract

Dependency decisions that must not be re-proposed without new evidence are in
[`DEPENDENCIES.md`](DEPENDENCIES.md).

## Delivery and maintenance

Use Node 26.15.0, pnpm 12.26.0 and rust-toolchain.toml. Install frozen
independently at root and app, then run `pnpm build`, `pnpm b4push` and
the checks below. Both roots require a 1440 minute wait except @takazudo/*
(first-party only). Keep audited exact pins, hoisting and build restrictions.
This migration targets main. After the coordinator creates develop, target it
for ordinary work and main syncs. Reserve main for reviewed releases and
approved corrections. Preserve supported base/** integration branches.
Never deploy on PRs. Only authorized maintainers merge or change settings.

Invoke explicitly. Codex and Grok Build Agents Window use the canonical
files below directly. Other clients may read these paths manually.

- `.agents/skills/l-release/SKILL.md` — frozen round and macOS publication
- `.agents/skills/l-release-audit/SKILL.md` — read-only impact report
- `.agents/skills/l-release-recover/SKILL.md` — resume by PR, run or version
- `.agents/skills/l-zudo-bump/SKILL.md` — first-party update plan
- `.agents/skills/l-deps-bump/SKILL.md` — composite advisory and update plan

Claude and Grok adapters forward once. l-make-release remains an alias.
Run `node scripts/agent-workflows/check.mjs --write` after description changes,
then omit --write to verify and run
`node --test scripts/agent-workflows/contract.test.mjs`.
Keep internal procedures outside app content and runtime allowlists.
