# CCResDoc architecture and verification contract

CCResDoc uses the published zfb family and `@takazudo/zudo-doc` at the versions
in `scripts/lib/toolchain-contract.mjs`.
The main WebView serves documentation for the active source catalog.

## Landing and readiness

- `GET /` and `GET /docs/` serve the same generated document. The logo
  links to `/docs/` and navigation reflects the current mounts.
- The host checks the docs shell and current generation markers for the
  app-owned manager and every active source mount. Same-origin island entry
  bundles referenced by readiness pages must also be available. A generic 200
  or a stale shell cannot release the loading screen.
- Initial launch, Retry and View → Refresh use generation-guarded workspace,
  source publication, watcher, and native zfb startup. Each attempt owns its
  sidecar. An occupied loopback port can select a free fallback.
- The host reads only validated configured source and instructions scan roots.
  It removes `ZFB_DEV_BOOT_LAZY` from the sidecar environment.

## Generated theme assets and catalog

`@takazudo/zudo-doc/catalog` is the source of truth. Its schema-version-2
entries keep package metadata under `pack.meta`; the postinstall/prebuild
sync validates every metadata file, copies every current stylesheet pack `pack.css`
and its referenced fonts to `app/public/theme-packs/`, and writes `index.json`.
The runtime stage embeds the catalog/file list, then hashes every staged app and
dependency byte plus the staging/digest implementation into the generated
refresh token. Thus a route, catalog, CSS, font, package, config, or staging
change cannot reuse an older writable workspace. The verifier recomputes the
tree digest, and a focused test proves a `pages/` edit changes the token.

The frontend derives route settings, switcher order, and the typed registry
from the same catalog. The deterministic tests and staged probe verify that
the served index, each current stylesheet, every referenced font, and every
declared loaded font family agree. The default pack is `graphite`. The optional `classic` pack is metadata-only (`hasStylesheet: false`).

The theme head bootstrap restores the saved pack before paint, keeps a loading
attribute until its stylesheet settles, preserves the independent light/dark
state, and repairs the active pack head after soft navigation. Applying a pack
is atomic: a stylesheet error leaves the previous link, storage value, and
event untouched. Pack storage/events (`zudo-doc-theme-pack` /
`theme-pack-changed`) are intentionally independent from light/dark storage
(`zudo-doc-theme`). The hydrated `ThemePackSwitcher` is present in the docs
shell and browse-all loads the current catalog lazily.

## Ownership and intentional deviations

- zudo-doc owns sidebar/tree rendering, mobile and desktop toggles, theme
  controls, smart path breaks, and connector geometry. Its published resizer
  owns a 16px hitbox, 192–448px clamp, separator ARIA state, pointer/keyboard
  feedback, and width persistence. CCResDoc does not fork package CSS or
  navigation behavior.
- The Rust `ccresdoc-claude-md` generators/watchers own mounted document-source generation in-process. This is intentional: it avoids a Node
  plugin host and keeps the packaged runtime node-free.
- Find in Page is app-owned (`app/src/browser-chrome/find-in-page/`), not a
  Node plugin; see [`zudo-doc-find-search-patch.md`](zudo-doc-find-search-patch.md).
  The zfb config ends with `plugins: []`; the host
  owns the three route adapters because package route plugins require virtual
  modules and start Node.
- Node and pnpm are setup/build tools only. The staged runtime resolves the
  package-root carrier `node_modules/@takazudo/zfb-<platform>/zfb` directly,
  never `node_modules/.bin/zfb`, and excludes development tools, non-host
  binaries, and disabled plugin-host dependencies.

## Settings and isolation

The settings store resolves `CCRESDOC_CONFIG`, then
`XDG_CONFIG_HOME/ccresdoc/config.toml`, then `HOME/.config/ccresdoc/config.toml`.
Missing files use schema-v3 defaults without creating TOML. Valid v2 files
migrate atomically and idempotently. A
recognized schema-v1 file is retired once at startup (rechecked before
removal); malformed, unreadable, unrecognized and future files are protected. Authored
source/preferred-port values are reported separately from canonical effective
source/active-port values; an occupied preferred loopback port uses a free
fallback only when `fallback_to_free_port` is true. Strict mode, malformed TOML,
semantic diagnostics, unsupported future versions, SHA-256 revision conflicts,
appearance authority, and saved-not-active restart failures retain Settings
recovery and never overwrite or signal foreign state.

The bounded fixture gate is deterministic and isolated:

```sh
bash scripts/test-macos-settings.sh --fixtures-only
node --test scripts/macos-acceptance.test.mjs
CCRESDOC_SETTINGS_APP=/absolute/path/to/CCResDoc.app pnpm run test:macos-settings
```

The Settings smoke exercises schema-v2 migration with synthetic v2 inputs.
Package mode passes a unique temporary `HOME`, `TMPDIR`, `XDG_CONFIG_HOME`, and
`CCRESDOC_CONFIG` through LaunchServices, creates a temporary source tree and
one exact foreign listener, and verifies docs readiness across relaunches,
fallback/effective ports, strict and bad-source recovery, malformed-byte
preservation, and app-owned child cleanup while the foreign listener remains
alive. It uses nonpersistent WebViews and refuses to run beside a preexisting
CCResDoc process. Production capabilities, generated permissions, bundle identity, native
driver hooks, and fixture paths are statically guarded against test-only
leakage. The separate manual Settings walkthrough covers picker/save/relaunch,
appearance preview/cancel/persistence, external-edit Reload/Reapply,
caller/navigation denial, and visual first-paint behavior.

## Source catalog, generation, and package privacy

Schema v3 stores `[[document_sources]]` and reusable `[[user_presets]]`.
Each source has a stable ID, unique mount, configured root, optional separate
instructions scan root, and a versioned built-in or custom rule snapshot.
Presets carry reusable reading rules without user paths. The initial catalog
enables Claude Code at `~/.claude` and leaves Codex at `~/.codex` disabled.
The app-owned article at `/docs/ccresdoc/document-sources/` remains available
with zero enabled sources or after first-launch source generation failure.

Each enabled source owns a watcher. A private manifest scopes transactional
promotion, rollback, stale output pruning and search. Generated routes are
scoped to the source mount. The search index associates each entry with a
source ID and route. Authored paths and catalog state stay in the trusted
native/editor boundary. Built-in Codex rules recognize instructions, config,
agents, hooks, rules and skill packages, including the narrow direct skill
symlink case. Custom rule snapshots define Markdown, code or skill input.

`scripts/stage-runtime-workspace.mjs` copies explicitly allowed app files and
generated theme assets. The build `dist`, generated source namespaces,
and private transition state are excluded. Staged text and served output are
checked for synthetic fixture and authored-root leakage. The manifest carries
the admitted inventory, excluded packages, native carrier and digest/token.

## Automated gates

The shared browser-chrome command catalog, page adapter, controlled Find/Search
surfaces, and host capability boundary are confirmed by the actual-key
Chromium harness described in
[`browser-navigation.md`](browser-navigation.md). The harness starts a real
native zfb dev server on an ephemeral loopback port, drives rendered routes with
Playwright `page.keyboard.press(...)`, and owns process-group teardown. Its
Tauri bootstrap is a deterministic page seam, so this evidence is intentionally
separate from native macOS menu delivery.

Run the focused current-toolchain gates with:

```sh
pnpm --dir app install --frozen-lockfile
pnpm --dir app run validate:dependencies
pnpm --dir app run validate:theme-packs
pnpm --dir app run typecheck
pnpm --dir app run check:zfb
pnpm --dir app run test:run
pnpm --dir app run test:theme-packs
pnpm --dir app exec playwright install chromium
pnpm run test:browser-navigation
pnpm --dir app exec zfb build
pnpm run test:runtime-digest
pnpm run test:runtime-files
pnpm run probe:runtime-package
pnpm run probe:runtime-content
pnpm --dir app exec playwright install --with-deps webkit
pnpm run test:hydration-readiness
pnpm run check:package-facts
pnpm b4push
```

Two more browser probes run in the CI frontend job only (not in b4push).
`test:search-shortcuts` drives Cmd/Ctrl+F Find in Page and Cmd/Ctrl+K search
in Chromium against a native `zfb dev` that CI starts on port 4892; run it
locally against `pnpm dev`. `test:hydration-readiness` checks semantic
readiness and island hydration on a 361-page synthetic tree in WebKit, using a
temporary copy of the staged runtime workspace. On Linux (2026-12-24) each ran
three times in a row and passed every time: about 1.6 s for search shortcuts
against a warm dev server, and 18 to 21 s for hydration readiness. WebKit on
Linux is not WKWebView; it does not stand in for the packaged-app check.

The frontend suite covers route aliases/chrome, generated fixture semantics,
catalog/index/CSS/font parity, theme no-flash/bootstrap/switcher hydration,
failed-pack rollback, font-bearing replacement, independent storage/events,
and package-owned sidebar resizer DOM behavior. Rust tests cover formatting,
generation/watch/live smoke, no-home scoping, readiness classification,
boot-lazy neutralization, refresh/retry generations, workspace refresh tokens,
native binary resolution, and process-group teardown. The host's Tauri-free
`settings.rs`, `appearance.rs` and `runtime.rs` (port choice, origin/navigation
policy, semantic readiness, supersession and serialized apply) run through
`crates/ccresdoc-host-domain` in the Linux workspace gate; that is runtime-policy
coverage, not a Tauri app build or native WebView/FSEvents/packaged acceptance.

`pnpm b4push` is the repository's real ten-step sequence: zfb pin check; frozen
app install and installed-tree validation; app typecheck/zfb check/Vitest and
the Settings Node tests; Rust
fmt; Linux-boundary clippy and tests with `--exclude ccresdoc`; native zfb build;
the staged runtime digest/verification, serialized two-launch probe and
runtime-content publication probe; the
admitted package facts; and the
actual-key Chromium browser-navigation confirmation. Install Chromium before
the local b4push run. CI strictly installs the pinned Chromium with
`playwright install chromium`, then runs a separate best-effort
`playwright install-deps chromium` step for Ubuntu system packages (a warning,
not a failure); the browser-navigation step must still launch Chromium and
pass. That apt step is Linux CI provisioning, not a macOS setup step. Theme-pack validation and its standalone Node test are explicit
focused gates above and are not silently implied by b4push's Vitest step.

The staged runtime gate is:

```sh
pnpm run probe:runtime-package
```

It stages a lockfile-faithful workspace, checks the dynamic theme catalog and
served assets, asserts the exact root/docs shell and semantic `/docs/` readiness,
exercises content HMR, samples the process group with a recording/failing Node
sentinel, rejects `plugin-host.mjs`, and proves two clean launches with port 4892
released between attempts. Its static checks also recompute the SHA-256 tree
`sha256-tree-v1` digest and refresh token, verify the direct package-root native
carrier against canonical package facts, and reject forbidden runtime packages.

The runtime-content gate runs after it, on the same staged workspace:

```sh
pnpm run probe:runtime-content
```

One native `zfb dev` (sentinel Node on `PATH`, free loopback port, constant
PID) serves a copy of the staged workspace with two schema-v3 sources (a
built-in Claude Code rule and a custom Markdown rule) from temporary roots.
Every revision is published by `runtime-content-driver` through the host's
production `source_publication` path. After each commit the probe waits for
zfb's first SSE `page` event, then fetches each URL exactly once; no sleep and
no retry-until-success GET counts as evidence. Scenarios:

- **Failing source at first launch.** Nothing is promoted. The management
  article answers 200 and the unpublished mount answers 404.
- **Recovery.** Both mounts publish with one generation marker, CategoryNav
  links, and search entries scoped to each source.
- **Single committed body edit.** The driver rewrites the edited page and the
  marker-bearing landings in place. The publishing tick logs
  `content-fast-path: rebundle=skipped documents=N` with N equal to those
  rewrites, and prepares exactly those documents. The first GET shows the new
  term and not the old one, and search drops the old term in the same
  generation. Each `content-prepare` line in that tick ends with zfb's
  `representation=` token (zfb 8.3.0 or newer). The edited ordinary page
  (`docs/alpha-notes/skills/edited/index`) must report `static`. The landing
  (`docs/alpha-notes/index`, like `docs/beta-docs/index`) contains a trusted `<CategoryNav>` and must
  report `static` too, because zfb's static shape admits required components
  with literal props. Its first GET must still contain the category link that
  CategoryNav renders. A missing token, a `failed` or swapped value, or a token
  for another entry fails the gate (`scripts/lib/content-prepare.test.mjs`).
- **Addition, then deletion.** Page, navigation, category landing and search
  agree each time.
- **Generation failure.** An unreadable file keeps the previous revision: the
  search index stays byte-identical, and the marker and body are unchanged.
- **Recovery after the failure.** The fixed revision publishes. This is the
  only step that adds a new directory inside a kept mount. The host renames that
  directory in with its files already present, because on Linux zfb could
  otherwise tick on the directory alone, and the first `page` event after the
  commit would answer 404 for the new page (issue #378).
- **Zero enabled sources.** The management article and `/docs/` stay up, both
  mounts answer 404, and search has no source entries.

Every response is checked for absolute temporary paths, and each page for the
other source's content. Adds and deletes take zfb's full SSR rebundle (about
10-20 s), not the fast path; only in-place body edits skip it. zfb starts
that rebundle when its watcher sees the promoted files, which can be before
the driver exits. The probe therefore looks for its start from the beginning of
the publication, not from the commit instant. During the add
rebundle, pages answer at once with the previous revision. During a delete
rebundle, zfb may hold a request until publication and answer it then; the
previous toolchain behaved the same. Swapping the whole mount directory
instead holds adds too, and once answered `/docs/` with a transient 404, which
is why kept mounts are promoted file by file. The probe asserts
200 and one of those two outcomes for each page. The packaged launch gate
therefore judges page health after the host's own `watch[...] republished` log
line, which follows its readiness probe, not right after search publication.

Process lifecycle during compilation and rebuilds (issue #323) has its own
packaged gate:

```sh
bash scripts/test-macos-lifecycle.sh --bundle /absolute/path/CCResDoc.app
```

It runs `cold-quit`, `cold-cancel` (main-window close), `rebuild-quit` (Quit
while a Settings port change recompiles), `supersede` (two Settings applies
back to back), `refresh-cancel` (Command-R once generation 1 has started rebuilding
an edited source: the host must log that rebuild as withdrawn, and the new
generation serves the edit), `watchers` (issue #175: simultaneous Claude Code and Codex
source edits publish under one generation marker, and after a Settings
restart no superseded watcher publishes), and `host-term` and `host-int` (issue
#348: a direct SIGTERM or SIGINT to the ready host PID alone, never to the
sidecar group; the host must stop its own group and release the port) with a foreign process and listener alive throughout and Node as
a failing sentinel. It records PID, PPID and PGID tables and teardown times,
and requires every owned group to exit within 5 s. Those two scenarios signal a
responsive app. The forced exit of a hung app is covered by the
`termination_` subprocess tests in `cargo test -p ccresdoc`.

## Build once and verify the retained bundle on Mac

Use macOS 27 or newer on arm64, a logged-in GUI session, the repository tool
pins, and a terminal with Accessibility and System Events UI scripting access.
Close any existing CCResDoc instance. Run from a clean checkout at the exact
candidate SHA. The app-only build stays in the caller-owned Cargo target
directory so every probe can use the same bundle.

```bash
set -euo pipefail
task_dir="$(mktemp -d "${TMPDIR:-/tmp}/ccresdoc-acceptance.XXXXXX")"
task_dir="$(cd "$task_dir" && pwd -P)"
export CARGO_TARGET_DIR="$task_dir/cargo-target"
evidence_dir="$task_dir/evidence"

{
  git rev-parse HEAD
  node --version
  pnpm --version
  rustc --version
  cargo tauri --version
} | tee "$task_dir/build-input.txt"
pnpm --dir app install --frozen-lockfile
cargo tauri build --bundles app 2>&1 | tee "$task_dir/build.log"
app_path="$CARGO_TARGET_DIR/release/bundle/macos/CCResDoc.app"
bash scripts/test-macos-acceptance.sh "$app_path" "$evidence_dir"
```

The runner records the source SHA, host and tool versions, absolute bundle
path, executables, full contents fingerprint, and runtime workspace token and
digest. It refuses a checkout with uncommitted changes, runs these commands in
order, compares bundle identity after each checker (including a failed one),
keeps running after a failure so every checker leaves evidence, and exits with
the first failing status. A checker that would start beside a leftover app or
port-4892 listener is recorded as contaminated (exit 78) rather than run. Keep
the evidence directory outside the checkout: untracked files count as
uncommitted changes. The recorded `revision` is the clean verifier checkout;
the bundle carries no embedded SHA, so build it from that same checkout (as
the procedure above does) and keep `build-input.txt` with the evidence.

```bash
bash scripts/test-macos-package.sh --existing-bundle "$app_path"
CCRESDOC_SETTINGS_APP="$app_path" pnpm run test:macos-settings
bash scripts/test-launch.sh --bundle "$app_path" --controls
```

The package smoke audits the staged bundle and launches the real app twice.
It verifies an authored synthetic route, the Node sentinel, and sidecar
shutdown. Settings exercises migration, recovery and port ownership. The
launch smoke checks the owned app, manager, a synthetic source at a variable
mount, and the live search index. Its Accessibility pass observes ThemeToggle,
the menus and Settings shortcut, Command-H, and Command-K/Command-F. It also
adds and removes a synthetic skill and checks both search-index transitions.
The probes inject isolated LaunchServices paths and a nonpersistent WebView
setting. A missing native capability yields SKIP or BLOCKED evidence.

The default `bash scripts/test-macos-package.sh` builds an ephemeral app, whose
printed path is removed on exit. Use the retained workflow for follow-up
checks. Keep the evidence directory, build inputs and build log with the result, including
failure details and any retained runtime directory.

Portable/unit checks, actual-key Chromium, and the staged native runtime
probe cover different parts of the contract. The bounded macOS smoke leaves
the broader [native browser-navigation checklist](macos-browser-navigation.md),
historical viewport walkthrough, and cold-compilation cancellation matrix
pending until their respective acceptance records are complete.

To time cold and warm launches of the same retained bundle, run nothing else
heavy and keep port 4892 free:

```bash
bash scripts/measure-macos-launch.sh --bundle "$app_path"
```

Each of the three default pairs launches with a fresh temporary `HOME` (the app
copies its workspace), quits, and launches again with that `HOME` (the copy is
skipped). The output is a per-phase table and JSON. It does not clear the macOS
disk cache, include Gatekeeper's first-open check, or time the WebView render.

## Residual visual handoff

The final Computer Use pass remains a post-merge release check on the exact
fresh bundle: 1280×1049, native 1200×800, and a narrower desktop viewport;
light/dark and two materially different font-bearing packs; reload/relaunch
persistence; resizer pointer/keyboard/focus/feedback/clamp; soft navigation;
and clean quit. Unit tests and the package probe are deterministic contracts,
but they do not substitute for native WebView visual inspection.
