# CCResDoc

A macOS app for reading your local Claude Code and Codex resources (instructions,
commands, skills, agents, configuration) and other document folders as a
searchable documentation site. You choose the folders; CCResDoc renders them,
keeps them updated live as files change, and never modifies them.

Out of the box the catalog contains Claude Code at `~/.claude` (enabled) and Codex
at `~/.codex` (disabled). Further sources can use built-in or custom reading
presets.

## Install

GitHub Releases is the canonical download. The current artifact is
Apple Silicon (`aarch64`) and requires macOS 27 or later:
`CCResDoc_<version>_aarch64.dmg` with its matching
`CCResDoc_<version>_aarch64.dmg.sha256` file.

Download both files, verify the DMG from the directory containing them, then
open the DMG and drag `CCResDoc.app` to Applications:

```bash
shasum -a 256 -c CCResDoc_<version>_aarch64.dmg.sha256
```

The current build is ad-hoc signed but not notarized. On first launch,
right-click `CCResDoc.app` and choose **Open**, or explicitly approve it in
**System Settings → Privacy & Security**. Developer ID signing, notarization and
other architectures are future improvements, not current distribution claims.

## First launch

CCResDoc shows a loading screen while it generates pages for every enabled source
and starts its local documentation server. The documents appear once the
server answers for all of them; the first launch takes longest. If a source
fails, the loading screen offers Retry, and the source manager stays reachable
so you can fix the source.

## Configure document sources

- **Document sources** — open **Edit document sources…** in Settings, or the link
  on the docs home page (`/docs/ccresdoc/document-sources/`). Each source has a
  label, root folder, optional separate instructions scan folder, a unique mount
  (URL segment), an enabled switch and a reading preset. **Save** stores a draft;
  **Apply saved** generates and activates it. Invalid roots, duplicate mounts
  and output collisions are rejected before anything is published, and a failed
  apply keeps the previous output available. Disabling or removing a source
  removes only its pages and search entries; your files are never touched.
- **Settings** — open from the docs gear, the app menu or ⌘, for appearance,
  shortcuts, server options and diagnostics. Appearance changes apply
  immediately; source and server changes restart the documentation server.

Settings are stored as a human-editable TOML file, found in this order:

1. `CCRESDOC_CONFIG` when set to a non-empty path;
2. `$XDG_CONFIG_HOME/ccresdoc/config.toml` when `XDG_CONFIG_HOME` is non-empty;
3. `$HOME/.config/ccresdoc/config.toml`.

A missing file means defaults; CCResDoc does not create it until you save. Saves
are atomic and keep your comments, unknown keys, newline style and file
permissions. Both editors check a revision before saving, so one window cannot
overwrite changes made in the other or in an external editor. Malformed TOML is
preserved byte for byte until you explicitly choose Replace malformed, and a
file from a newer, unsupported schema version is read-only. Schema-v2 files
migrate automatically; a recognized schema-v1 file is retired (removed) at
startup, while anything unrecognized is left untouched.

The server prefers port 4892. If another program holds it, CCResDoc picks a free
loopback port instead and never stops the other program. Set
`fallback_to_free_port = false` for strict mode: an occupied port then leaves
the server stopped and Settings open for recovery.

## Open in an ordinary browser

**Open in Default Browser** opens the current `/docs/...` page in your browser.
It works only while CCResDoc is running, because the app owns the local server.
In the browser, History, Home, Find, Search and Copy work; Settings, Reload
Documentation and Open in Default Browser are unavailable. Reload Documentation
in the app restarts generation and the server, unlike a browser reload.

## Development

The rest of this file is for building CCResDoc from source.

### Prerequisites

- Rust stable, plus the Tauri CLI (`cargo install tauri-cli`)
- Node and pnpm for setup and build only; the app does not use Node at runtime.
  The required versions are the `engines`/`packageManager` fields in
  `package.json` and `app/package.json`, checked against
  `scripts/lib/toolchain-contract.mjs`, which also pins the zfb and zudo-doc
  toolchain.

### Develop

```bash
pnpm --dir app install --frozen-lockfile   # once; installs the native zfb carrier
cargo tauri dev
```

`cargo tauri dev` runs the generators and watchers in-process, starts `zfb dev`
from `app/`, and opens the window after readiness. Source edits appear live.

### Build and install locally

```bash
cargo tauri build --bundles app
pnpm rebuild:local-app   # build, verify, install to /Applications, launch, confirm readiness
```

The build stages a pruned, digest-checked runtime workspace that contains only
release-owned routes, configuration and assets, never generated documents or
your source paths. Validate it on any host with `pnpm run probe:runtime-package`.
On macOS arm64, `scripts/test-macos-package.sh` builds and launches the packaged
app; for release acceptance use the
[retained bundle workflow](docs/architecture/verification-matrix.md#build-once-and-verify-the-retained-bundle-on-mac).
Resolve Cargo's target directory with `cargo metadata` rather than assuming
`src-tauri/target/`. See `.claude/skills/l-build/SKILL.md` for `/l-build`.

### Build a release artifact

On a clean macOS arm64 host, build and verify the DMG/checksum pair
without uploading or publishing anything:

```bash
bash scripts/build-macos-release.sh
```

It stages the pair under `release-artifacts/`. The upload path is documented in
the release skill (`.agents/skills/l-release/SKILL.md`).

Retain the exact pair and its SHA-256 digests for upload and remote
verification. Only an authorized main dispatch can publish. After cutover,
send development PRs to develop and reviewed release PRs to main.

### Before pushing

```bash
pnpm --dir app exec playwright install chromium   # once
pnpm b4push
```

b4push runs the cross-platform checks (dependency contract, typecheck, tests,
Rust fmt/clippy/tests, native zfb build, runtime probes, Chromium navigation).
It excludes the `ccresdoc` Tauri crate, as Linux CI does because WebKitGTK is
unavailable there; its Tauri-free host modules are still tested through
`crates/ccresdoc-host-domain`. A release still needs the macOS acceptance in
[`docs/architecture/verification-matrix.md`](docs/architecture/verification-matrix.md).

### Project structure

```
crates/          Rust crates: source generators/watchers, host-domain tests
src-tauri/       Tauri host
app/             zfb frontend project (zudo-doc consumer)
scripts/         build, verification and release commands
docs/            architecture notes and the verification matrix
```

Per-directory `AGENTS.md` files hold the rules for each part. Dependency
decisions are recorded in [`DEPENDENCIES.md`](DEPENDENCIES.md).
