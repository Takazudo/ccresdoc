# src-tauri/ — CCResDoc Tauri host

Thin Tauri v2 host: resolves a writable workspace, runs the source
generators/watchers in-process, spawns the native `zfb dev` sidecar on the
effective loopback port, and navigates the WebView once semantic readiness
passes. Packaged lifecycle support is claimed for macOS arm64 only; the other
zfb platform mappings in the resolver are not shipped targets.

## Quick start

```sh
cargo tauri dev                     # uses the repo app/ directly; needs a frozen install in app/ once
cargo tauri build --bundles app     # beforeBuildCommand does the frozen install, zfb build and staging
pnpm rebuild:local-app              # build, verify, install to /Applications and launch (/l-build)
```

## Writable workspace

`.app` Resources are read-only, but `zfb dev` writes `dist/`, `.zfb/` and the
mounted source MDX. In dev the workspace is the repo `app/`; a bundled app
copies `Resources/runtime-workspace/app/` to `<app_data_dir>/app-workspace/`.

- The `.ccresdoc-workspace-ready` sentinel holds the bundle's refresh token and
  is written **last**, so an interrupted copy is re-copied instead of serving a
  partial tree. A token mismatch (newer bundle) also re-copies.
- The copy must preserve Unix permissions (the native `zfb` stays executable)
  and recreate symlinks.

## Sidecar lifecycle

- `zfb dev` runs in its own process group; teardown signals the whole group
  (TERM, then KILL) and waits for the group, not just the leader or the port.
- A process-exit hook repeats the bounded group shutdown because AppKit's
  Apple-event quit path can bypass Tauri run events.
- `SIGTERM` and `SIGINT` to the host request the normal Quit path (exit code 0).
  If teardown has not begun 1.5 s after the signal, or has not finished after
  3 s, the signal thread stops the recorded group itself and calls `_exit` with
  128 + signal. It must never call `exit`: the process-exit hook waits on the
  ownership lock that thread holds. The whole forced path must stay inside the
  5 s bound of `scripts/test-macos-lifecycle.sh`.
- Never discover or kill processes by port. A foreign listener on the preferred
  port stays alive; the runtime picks a fallback (or reports it in strict mode).
- Every launch and Retry bumps the runtime generation; a superseded launch must
  not navigate or emit.
- `ZFB_DEV_BOOT_LAZY` is removed from the sidecar environment: Finder and
  terminal launches may inherit it, but readiness must come from a fresh build
  of the privacy-scoped source tree, not a staged `dist/`.

## Window and menus

- The window opens on the bundled loading page with
  `WebviewUrl::App("index.html")` explicitly. `WebviewUrl::default()` resolves
  to `devUrl` in dev and would show connection-refused before `zfb dev` binds.
- `app.set_menu()` replaces the macOS menu wholesale, and AppKit binds ⌘H, ⌥⌘H
  and Services to items in the application menu, with no global fallback.
  Removing `Hide`/`Hide Others`/`Show All`/`Services` from `src/menu.rs` silently
  removes those shortcuts; `APP_MENU_SPEC` is the asserted source of truth.
- The Window submenu must use `tauri::menu::WINDOW_SUBMENU_ID`, or it is never
  registered with AppKit as the windows menu.
- ⌘W is deliberately absent: closing the main window stops the zfb sidecar.

## Tauri-free modules

`settings.rs`, `appearance.rs`, `runtime.rs`, `search_index_publication.rs` and
`source_publication.rs` are compiled by `crates/ccresdoc-host-domain` so their
tests run on Linux CI and b4push. Keep them free of Tauri imports. That coverage
is runtime policy only, not the Tauri app, WKWebView or packaged processes.

## Tests and fixtures

- Settings and launch tests use temporary `HOME`/`TMPDIR`/`XDG_CONFIG_HOME`/
  `CCRESDOC_CONFIG` and nonpersistent WebViews. Never read the developer's real
  `~/.claude`, and never use broad `pkill` or `lsof | xargs kill`.
- Test identities, capabilities, permissions and fixture paths must not reach
  production manifests or bundle resources; static guards check this.
- `scripts/test-macos-package.sh` is a mandatory macOS arm64 host gate. Linux
  can validate staged inputs and the native probe but cannot claim a packaged
  launch passed. The full procedure is in
  [`docs/architecture/verification-matrix.md`](../docs/architecture/verification-matrix.md#build-once-and-verify-the-retained-bundle-on-mac).

## macOS deployment floor

`Info.plist` sets `LSMinimumSystemVersion`, and `bundle.macOS.minimumSystemVersion`
in `tauri.conf.json` stays `null`. A non-null value exports
`MACOSX_DEPLOYMENT_TARGET` to the whole cargo build, and at 27.0 the host
proc-macro dylibs fail to load with Xcode 27.2's linker.
`scripts/build-macos-release.sh` reads the floor from `Info.plist`.
