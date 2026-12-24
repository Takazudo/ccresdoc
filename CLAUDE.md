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

- `crates/CLAUDE.md` — generator crate and the Tauri-free host-domain test crate
- `src-tauri/CLAUDE.md` — host: sidecar, workspace copy, menus, macOS build floor
- `app/CLAUDE.md` — zfb frontend: hoisted install, MDX content contract

Dependency decisions that must not be re-proposed without new evidence are in
[`DEPENDENCIES.md`](DEPENDENCIES.md).
