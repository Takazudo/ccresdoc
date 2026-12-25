#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! CCResDoc — thin sidecar host (Wave 3 / #44).
//!
//! Runtime is **node-free**: the host resolves a writable app-project, the
//! native `zfb` binary (NOT the Node-shebang `node_modules/.bin/zfb` wrapper),
//! and the settings-selected Claude/Codex paths, then:
//!
//!   1. generates a complete selected-resource candidate outside the served
//!      tree and journal-promotes only the managed namespaces,
//!   2. starts exactly the enabled in-process watcher set,
//!   3. selects a settings-driven loopback port and spawns native `zfb dev` as a
//!      process-group sidecar,
//!   4. polls the neutral shell plus both selection overviews for the exact
//!      transition marker before publishing/navigating the runtime.
//!
//! On main-window close the sidecar process group is SIGTERM→SIGKILL'd so
//! nothing is left holding its effective port. Closing Settings only hides it.

pub mod appearance;
pub mod browser_bridge;
mod menu;
pub mod runtime;
mod search_index_publication;
pub mod settings;
pub mod settings_commands;
pub mod settings_window;
pub mod source_commands;
pub mod source_publication;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
#[cfg(unix)]
use std::sync::atomic::AtomicI32;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, thread};

use ccresdoc_claude_md::{watch_source, SourceWatchEvent, SourceWatchHandle, DEFAULT_DEBOUNCE};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use runtime::{
    NavigationDecision, PortBoundary, PortChoice, ReadyResult, RuntimeDiagnostic,
    RuntimeDiagnosticKind, SystemPortBoundary,
};
use search_index_publication::publish_search_index;
use settings::{EffectiveSettings, SettingsStore};
use settings_window::{
    lifecycle_action, open_or_focus_settings, LifecycleAction, SETTINGS_MENU_ID,
    SETTINGS_WINDOW_LABEL,
};
use source_publication::{build_candidate, promote_and_publish, rollback_source_and_republish};
const LOADING_URL: &str = "tauri://localhost/index.html";
const IS_DEV: bool = cfg!(debug_assertions);

/// Cold first launch must walk + render ~135 skills (plus commands/agents/
/// CLAUDE.md) and then let `zfb dev` build the whole site once. That is far
/// slower than a warm relaunch, so the readiness window is generous; the
/// loading page stays informative (spinner + "still building" hint) meanwhile.
const READY_TIMEOUT: Duration = Duration::from_secs(300);

/// Sentinel filename written into the writable workspace once a copy fully
/// completes. Its presence + matching version token is what marks the
/// workspace "ready"; a partial/interrupted copy lacks it and is re-copied.
use runtime::WORKSPACE_READY_FILE;
const EPHEMERAL_WEBVIEW_ENV: &str = "CCRESDOC_EPHEMERAL_WEBVIEW";

/// Process-exit backstop for the one native sidecar group CCResDoc can own at
/// a time. AppKit's Apple-event quit path can bypass Tauri run events on macOS,
/// so normal `teardown` clears this only after the exact group is gone; an
/// `atexit` hook consumes it otherwise. It is never populated from a port or
/// process scan.
///
/// `0` is unowned and a positive value is the owned PGID. Any negative value is
/// terminal, so later spawns are refused: `SIDECAR_OWNERSHIP_EXITING` when no
/// group was recorded, otherwise the negated PGID that exit still has to stop.
/// Keeping the PGID lets a forced exit finish a stop that another thread began.
#[cfg(unix)]
static OWNED_SIDECAR_PROCESS_GROUP: AtomicI32 = AtomicI32::new(0);
#[cfg(unix)]
const SIDECAR_OWNERSHIP_EXITING: i32 = -1;
#[cfg(unix)]
static SIDECAR_OWNERSHIP_TRANSITION: Mutex<()> = Mutex::new(());

/// Maps `std::env::consts::OS`-`ARCH` to the zfb platform package name.
/// Mirrors `@takazudo/zfb/bin/zfb.mjs` exactly (biome's pattern). The native
/// binary lives at `<pkgDir>/zfb` (`zfb.exe` on Windows) — NEVER the
/// `node_modules/.bin/zfb` Node-shebang wrapper, which would require Node.
fn zfb_platform_package_for(os: &str, arch: &str) -> Option<&'static str> {
    match (os, arch) {
        ("macos", "aarch64") => Some("@takazudo/zfb-darwin-arm64"),
        ("macos", "x86_64") => Some("@takazudo/zfb-darwin-x64"),
        ("linux", "aarch64") => Some("@takazudo/zfb-linux-arm64-gnu"),
        ("linux", "x86_64") => Some("@takazudo/zfb-linux-x64-gnu"),
        ("windows", "x86_64") => Some("@takazudo/zfb-win32-x64-msvc"),
        _ => None,
    }
}

fn zfb_platform_package() -> Option<&'static str> {
    zfb_platform_package_for(env::consts::OS, env::consts::ARCH)
}

fn zfb_binary_name() -> &'static str {
    if cfg!(windows) {
        "zfb.exe"
    } else {
        "zfb"
    }
}

// ── Shared state ──────────────────────────────────

struct Sidecar {
    child: Child,
    #[cfg(unix)]
    process_group_id: i32,
}

struct ResourceWatchers {
    sources: Vec<SourceWatchHandle>,
    /// Serializes coordinator-owned overview publications across both source
    /// watchers. Detail namespaces remain disjoint and generator-owned.
    publication: Arc<Mutex<()>>,
}

struct ResourceRuntime {
    generation: u64,
    marker: String,
    source_mounts: std::collections::BTreeMap<String, String>,
    effective: EffectiveSettings,
    counts: runtime::ResourceCounts,
    workspace: PathBuf,
    sidecar: Sidecar,
    watchers: ResourceWatchers,
}

#[derive(Debug, Clone)]
struct PreviousRuntime {
    marker: String,
    effective: EffectiveSettings,
    counts: runtime::ResourceCounts,
    workspace: PathBuf,
}

struct AppState {
    /// Cohesive ownership: a published runtime always owns its exact sidecar,
    /// selected watcher set, generation marker, workspace, and settings.
    resources: Arc<Mutex<Option<ResourceRuntime>>>,
    zoom: Mutex<f64>,
    /// Filled in during setup() (app_data_dir/ccresdoc.log).
    log_path: Mutex<String>,
    runtime: Arc<runtime::ApplyCoordinator>,
    settings_store: SettingsStore,
    appearance: appearance::AppearanceState,
    browser_bridge: browser_bridge::BrowserBridge,
    /// Read by the navigation callback without consulting Tauri state.
    effective_port: Arc<AtomicU16>,
    /// Set before exit teardown. Publication handshakes with this flag so a
    /// watcher or child spawned concurrently with exit cannot escape tracking.
    shutting_down: AtomicBool,
}

// ── Helpers ───────────────────────────────────────

/// `$HOME`, or `None` if it is unset/empty. Returning `Option` instead of
/// panicking lets the launch thread surface a dedicated error in the UI rather
/// than aborting the process (a missing/empty `HOME` is a recoverable launch
/// failure, not a crash).
fn home_dir() -> Option<String> {
    env::var("HOME").ok().filter(|h| !h.is_empty())
}

fn ephemeral_webview_enabled_value(value: Option<&str>) -> bool {
    value == Some("1")
}

pub(crate) fn ephemeral_webview_enabled() -> bool {
    ephemeral_webview_enabled_value(env::var(EPHEMERAL_WEBVIEW_ENV).ok().as_deref())
}

fn resource_publication_allowed(shutting_down: bool, current: u64, expected: u64) -> bool {
    !shutting_down && current == expected
}

/// Atomically recheck the launch lease and install an owned runtime relative
/// to teardown's resource slot. Teardown sets `shutting_down`/generation before
/// taking this same lock, so either it sees and stops the published value or a
/// stale publisher receives its value back for local rollback.
fn publish_owned_resource_if_current<T>(
    slot: &Mutex<Option<T>>,
    shutting_down: &AtomicBool,
    generation: &AtomicU64,
    expected: u64,
    value: T,
) -> Result<(), T> {
    let mut slot = slot.lock().unwrap();
    if !resource_publication_allowed(
        shutting_down.load(Ordering::SeqCst),
        generation.load(Ordering::SeqCst),
        expected,
    ) {
        return Err(value);
    }
    *slot = Some(value);
    Ok(())
}

fn watcher_publication_allowed(app_handle: &AppHandle, expected: u64) -> bool {
    let state = app_handle.state::<AppState>();
    if state.shutting_down.load(Ordering::SeqCst) {
        return false;
    }
    let allowed = state.resources.lock().unwrap().as_ref().map_or_else(
        || state.runtime.generation().load(Ordering::SeqCst) == expected,
        |runtime| runtime.generation == expected,
    );
    allowed
}

/// The log path resolved in setup(), read out of shared state.
fn log_path(app_handle: &AppHandle) -> String {
    app_handle
        .state::<AppState>()
        .log_path
        .lock()
        .unwrap()
        .clone()
}

/// Navigate the main window to the doc site. Parse errors are impossible for
/// the runtime-generated docs URL, so they are silently ignored. Shared by the
/// launch-success path, the dev retry path, and the Refresh menu item.
fn navigate_to_docs(app_handle: &AppHandle) {
    if let Some(w) = app_handle.get_webview_window("main") {
        let state = app_handle.state::<AppState>();
        let port = state.effective_port.load(Ordering::SeqCst);
        if let Ok(url) = runtime::docs_url(port).parse::<tauri::Url>() {
            // One WebKit task updates the appearance-only navigation seed and
            // starts navigation. The installed initialization script consumes
            // it at DocumentStart on the exact destination origin.
            let snapshot = state.settings_store.load();
            let seed =
                appearance::bootstrap_seed(&snapshot, state.settings_store.available_theme_packs());
            let script = appearance::window_name_script(&seed, url.as_str());
            let _ = w.eval(script);
        }
    }
}

/// A freshly built main WebView already carries a current static DocumentStart
/// seed, so reopen can use native navigation without racing an eval against the
/// loading document's creation.
#[cfg(target_os = "macos")]
fn navigate_fresh_main_to_docs(app_handle: &AppHandle) {
    let state = app_handle.state::<AppState>();
    let port = state.effective_port.load(Ordering::SeqCst);
    if let (Some(window), Ok(url)) = (
        app_handle.get_webview_window("main"),
        runtime::docs_url(port).parse::<tauri::Url>(),
    ) {
        let _ = window.navigate(url);
    }
}

/// Restore the bundled loading surface before a Refresh begins. Retry already
/// runs from this page's error panel, so both paths converge on the same launch
/// lease and semantic-readiness classifier.
fn navigate_to_loading(app_handle: &AppHandle) {
    let state = app_handle.state::<AppState>();
    state.browser_bridge.deactivate();
    if let Some(w) = app_handle.get_webview_window("main") {
        if let Ok(url) = LOADING_URL.parse::<tauri::Url>() {
            let _ = w.navigate(url);
        }
    }
}

/// Build a `Command` for an external tool, preferring the macOS absolute path
/// but falling back to a bare name (resolved via `PATH`) when that absolute
/// path does not exist. macOS ships `cp` at `/bin/cp`; on other Unixes the
/// layout can differ, so we let `PATH` resolve the bare name. This keeps
/// current macOS behavior while making the host portable for local dev/CI.
#[cfg(target_os = "macos")]
fn tool_command(abs_path: &str, bare_name: &str) -> Command {
    if Path::new(abs_path).exists() {
        Command::new(abs_path)
    } else {
        Command::new(bare_name)
    }
}

fn log_to(path: &str, msg: &str) {
    use std::io::Write;
    if path.is_empty() {
        return;
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(path) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(f, "[{secs}] {msg}");
    }
}

// ── Bundle version token (writable-workspace refresh gate) ─

/// The version token used to decide whether the writable workspace copy is
/// stale. The effective token is the app's Cargo package version, embedded at
/// compile time. The package build emits a verified content-derived
/// `version.txt` beside the bundled `app/`; the Cargo version is only the
/// defensive fallback for a malformed or missing staging token.
fn bundled_version_token(resources_app_parent: &Path) -> String {
    let version_file = resources_app_parent.join("version.txt");
    if let Ok(v) = fs::read_to_string(&version_file) {
        let v = v.trim();
        if is_valid_version_token(v) {
            return v.to_string();
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

/// A `version.txt` override must look like a sane token before it is trusted to
/// gate the workspace-refresh decision: a single non-empty line, bounded
/// length, and limited to version-ish characters (alphanumerics plus
/// `. _ - +`, the chars that show up in semver / build identifiers). Junk
/// (multi-line, control chars, absurd length) is rejected so a corrupt file
/// cannot wedge the refresh logic; the caller then falls back to the
/// compiled-in `CARGO_PKG_VERSION`.
fn is_valid_version_token(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 64
        && !v.contains(['\n', '\r'])
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

/// Write the ready sentinel and fsync it (plus its parent dir) so the "ready"
/// marker is durable only once the bytes it implies are also durable. We sync
/// the file's own data, then fsync the containing directory so the new
/// directory entry itself survives a crash. Dir fsync is best-effort (some
/// platforms reject `O_RDONLY` dir sync); failing it does not fail the write.
fn write_sentinel_durable(sentinel: &Path, dir: &Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut f = fs::File::create(sentinel)?;
    f.write_all(token.as_bytes())?;
    f.sync_all()?;
    // Best-effort: persist the directory entry for the sentinel too.
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

// ── Workspace resolution ──────────────────────────

/// How the writable app-project root was resolved.
#[derive(Debug)]
enum WorkspaceResolution {
    /// `cargo tauri dev` — use the repo `app/` directly (already writable,
    /// already has `node_modules` from the dev `pnpm install`).
    DevRepo(PathBuf),
    /// Bundled `.app` — a versioned copy of the read-only bundled `app/` placed
    /// in the app-data dir (writable; `zfb dev` writes `dist/`, `.zfb/`,
    /// `.zfb-build/`, and the generated `claude*/` MDX there).
    AppDataCopy(PathBuf),
}

impl WorkspaceResolution {
    fn path(&self) -> &Path {
        match self {
            WorkspaceResolution::DevRepo(p) | WorkspaceResolution::AppDataCopy(p) => p,
        }
    }
}

/// Resolve the bundled (read-only) staged runtime workspace inside `.app`
/// Resources. The build hook creates this deliberately pruned tree; bundling
/// the repository `app/` directly would ship TypeScript/Vitest and every
/// optional platform binary.
fn bundled_resources_app_parent(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().resource_dir()?.join("runtime-workspace"))
}

/// Resolve a **writable** app-project root.
///
/// - Dev: the repo `app/` (sibling of `src-tauri/`, found via `CARGO_MANIFEST_DIR`).
/// - Bundled: copy the read-only bundled `app/` into the app-data dir, with a
///   **versioned refresh** (re-copy when the bundled token differs from the
///   one recorded in the copy, or when the previous copy never completed).
fn resolve_workspace(app: &AppHandle, log_path: &str) -> Result<WorkspaceResolution, String> {
    if IS_DEV {
        // src-tauri/ sibling: ../app
        let repo_app = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(|p| p.join("app"))
            .ok_or_else(|| "could not resolve repo app/ dir in dev".to_string())?;
        log_to(
            log_path,
            &format!("resolve_workspace: DEV repo app = {}", repo_app.display()),
        );
        return Ok(WorkspaceResolution::DevRepo(repo_app));
    }

    let resources_parent =
        bundled_resources_app_parent(app).map_err(|e| format!("resource_dir unavailable: {e}"))?;
    let bundled_app = resources_parent.join("app");
    if !bundled_app.exists() {
        return Err(format!(
            "bundled app/ missing at {} (build did not stage it)",
            bundled_app.display()
        ));
    }

    let app_data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("app_data_dir unavailable: {e}"))?;
    fs::create_dir_all(&app_data).map_err(|e| format!("create app_data dir: {e}"))?;
    let workspace = app_data.join("app-workspace");

    let bundled_token = bundled_version_token(&resources_parent);
    let ready_sentinel = workspace.join(WORKSPACE_READY_FILE);
    let recorded_token = fs::read_to_string(&ready_sentinel)
        .ok()
        .map(|s| s.trim().to_string());

    let up_to_date = recorded_token.as_deref() == Some(bundled_token.as_str());
    if workspace.exists() && up_to_date {
        log_to(
            log_path,
            &format!(
                "resolve_workspace: reusing workspace {} (token={bundled_token})",
                workspace.display()
            ),
        );
        return Ok(WorkspaceResolution::AppDataCopy(workspace));
    }

    log_to(
        log_path,
        &format!(
            "resolve_workspace: (re)copying bundled app -> {} (bundled_token={bundled_token}, recorded={recorded_token:?})",
            workspace.display()
        ),
    );

    // Remove any partial/stale copy, then copy fresh. The sentinel is written
    // LAST so an interrupted copy is detected (missing sentinel ⇒ not ready).
    if workspace.exists() {
        fs::remove_dir_all(&workspace).map_err(|e| format!("clear stale workspace: {e}"))?;
    }
    copy_workspace(&bundled_app, &workspace, log_path)
        .map_err(|e| format!("copy bundled app into workspace: {e}"))?;
    // The sentinel is written LAST (after the copy succeeds) so a partial copy
    // is detected as not-ready. The bundled app/ has no sentinel of its own, so
    // a fast `cp` cannot drag a stale "ready" marker into a partial dest; still,
    // writing it here unconditionally after success keeps the invariant.
    //
    // fsync the sentinel (and its parent dir) before treating the workspace as
    // ready: a crash between `write` and the OS flushing its page cache could
    // otherwise leave a "ready" sentinel durably on disk over a workspace tree
    // whose file contents had not yet been flushed — exactly the partial-but-
    // marked-ready state the sentinel exists to prevent.
    write_sentinel_durable(&ready_sentinel, &workspace, &bundled_token)
        .map_err(|e| format!("write ready sentinel: {e}"))?;

    log_to(
        log_path,
        &format!("resolve_workspace: workspace ready (token={bundled_token})"),
    );
    Ok(WorkspaceResolution::AppDataCopy(workspace))
}

/// Copy the bundled `src` tree into `dst`, preserving permissions and symlinks.
///
/// The workspace contains a large native binary plus many package files. A
/// byte-for-byte [`copy_dir_recursive`] of the former unpruned tree measured
/// ~41s on cold first launch, which alone blows the 60s acceptance budget. So
/// on macOS we prefer **APFS clonefile** (copy-on-write — near-instant, no data
/// is moved):
///
///   1. `cp -Rc src/. dst` — `-c` uses `clonefile(2)`, `-R` recurses,
///      symlinks are copied as symlinks and permissions preserved (matching
///      [`copy_dir_recursive`]'s semantics). The `src/.` form copies the
///      CONTENTS of `src` into `dst` (so `dst/node_modules/…`, NOT
///      `dst/app/node_modules/…`).
///   2. If that fails (clonefile only works within one APFS volume — a
///      cross-volume app-data dir returns non-zero), fall back to `cp -R`
///      (still a fast native copy).
///   3. If `cp` is unavailable/fails entirely, fall back to the portable
///      [`copy_dir_recursive`] byte copy.
///
/// On non-macOS we always use [`copy_dir_recursive`].
///
/// `dst` is expected to be freshly created/empty (the caller removes any stale
/// copy first); the sentinel is written by the caller AFTER this returns Ok.
fn copy_workspace(src: &Path, dst: &Path, log_path: &str) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        // `cp -Rc src/. dst` clones the CONTENTS of src into dst via clonefile.
        let src_contents = format!("{}/.", src.display());
        if run_cp(
            dst,
            &["-Rc", &src_contents, &dst.to_string_lossy()],
            log_path,
        ) {
            log_to(log_path, "copy_workspace: used clonefile (cp -Rc)");
            return Ok(());
        }
        log_to(
            log_path,
            "copy_workspace: cp -Rc failed (cross-volume?) — falling back to cp -R",
        );
        if run_cp(
            dst,
            &["-R", &src_contents, &dst.to_string_lossy()],
            log_path,
        ) {
            log_to(log_path, "copy_workspace: used native copy (cp -R)");
            return Ok(());
        }
        log_to(
            log_path,
            "copy_workspace: cp -R failed — falling back to byte copy",
        );
        // Start the byte-copy fallback from a clean dest so a partially-written
        // failed `cp` cannot leave stray files behind.
        let _ = fs::remove_dir_all(dst);
    }
    log_to(
        log_path,
        "copy_workspace: using byte copy (copy_dir_recursive)",
    );
    copy_dir_recursive(src, dst)
}

/// Run `/bin/cp` with the given args; returns true on a zero exit status. `dst`
/// is wiped and recreated empty first so each attempt starts clean — a failed
/// `cp` (e.g. cross-volume `-Rc`) cannot leave a partial tree for the next
/// fallback hop, and the `src/. → dst` form writes contents INTO an existing
/// `dst` rather than erroring. `cp`'s stderr is logged on failure so a field
/// diagnosis can see WHY the fast path was rejected (cross-volume, perms, …).
#[cfg(target_os = "macos")]
fn run_cp(dst: &Path, args: &[&str], log_path: &str) -> bool {
    let _ = fs::remove_dir_all(dst);
    if fs::create_dir_all(dst).is_err() {
        return false;
    }
    match tool_command("/bin/cp", "cp").args(args).output() {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            log_to(
                log_path,
                &format!(
                    "run_cp: cp {args:?} failed ({}): {}",
                    out.status,
                    stderr.trim()
                ),
            );
            false
        }
        Err(e) => {
            log_to(log_path, &format!("run_cp: cp {args:?} spawn error: {e}"));
            false
        }
    }
}

/// Recursively copy `src` into `dst`, preserving Unix permissions (the native
/// `zfb` binary and `node_modules/.bin` shims must stay executable). Symlinks
/// are recreated as symlinks (pnpm's `node_modules` is symlink-heavy).
///
/// Cross-platform fallback for [`copy_workspace`]; used directly on non-macOS
/// and when the macOS `cp` fast paths fail.
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());

        if file_type.is_symlink() {
            let target = fs::read_link(&from)?;
            // Best-effort: replace any pre-existing entry at `to`.
            let _ = fs::remove_file(&to);
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &to)?;
            #[cfg(windows)]
            {
                // Windows symlink kind depends on the target; fall back to a
                // file symlink (node_modules layout is dir-symlink-heavy, but
                // Tauri targets macOS here so this branch is rarely taken).
                let _ = std::os::windows::fs::symlink_file(&target, &to);
            }
        } else if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            fs::copy(&from, &to)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = fs::metadata(&from) {
                    let _ = fs::set_permissions(
                        &to,
                        fs::Permissions::from_mode(meta.permissions().mode()),
                    );
                }
            }
        }
    }
    Ok(())
}

// ── zfb binary resolution ─────────────────────────

/// Resolve the **native** zfb binary inside the workspace's `node_modules`.
///
/// Path: `<workspace>/node_modules/@takazudo/zfb-<platform>/zfb`. This is the
/// platform package's binary (`main: "zfb"`), NOT the `node_modules/.bin/zfb`
/// Node-shebang wrapper — running the wrapper would require Node at runtime,
/// defeating the node-free goal.
fn resolve_zfb_binary(workspace: &Path) -> Result<PathBuf, String> {
    let pkg = zfb_platform_package().ok_or_else(|| {
        format!(
            "unsupported platform: {}-{}",
            env::consts::OS,
            env::consts::ARCH
        )
    })?;
    let bin = workspace
        .join("node_modules")
        .join(pkg)
        .join(zfb_binary_name());
    if !bin.exists() {
        return Err(format!(
            "native zfb binary missing at {} — node_modules not installed or platform package absent",
            bin.display()
        ));
    }
    if !bin.is_file() {
        return Err(format!("native zfb path is not a file: {}", bin.display()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&bin)
            .map_err(|e| format!("inspect native zfb binary {}: {e}", bin.display()))?
            .permissions()
            .mode();
        if mode & 0o111 == 0 {
            return Err(format!(
                "native zfb binary is not executable: {}",
                bin.display()
            ));
        }
    }
    Ok(bin)
}

// ── Sidecar (zfb dev) management ──────────────────

/// Build the native zfb command. `ZFB_DEV_BOOT_LAZY` is removed explicitly:
/// Finder and terminal launches may inherit it, but readiness must come from a
/// fresh sidecar build over the privacy-scoped source tree, not staged `dist/`.
fn zfb_dev_command(zfb_bin: &Path, workspace: &Path, port: u16) -> Command {
    let mut cmd = Command::new(zfb_bin);
    cmd.args(["dev", "--host", "127.0.0.1", "--port", &port.to_string()])
        .current_dir(workspace)
        .env_remove("ZFB_DEV_BOOT_LAZY");
    cmd
}

/// Spawn `zfb dev` on the selected port with cwd = the writable workspace, in
/// its own process group so the whole owned tree dies on window close.
fn spawn_zfb_dev(
    zfb_bin: &Path,
    workspace: &Path,
    port: u16,
    log_path: &str,
) -> Result<Sidecar, String> {
    log_to(
        log_path,
        &format!(
            "spawn_zfb_dev: bin={} cwd={} port={port}",
            zfb_bin.display(),
            workspace.display()
        ),
    );

    let sidecar_log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)
        .map_err(|e| format!("open sidecar log {log_path}: {e}"))?;
    let sidecar_stderr = sidecar_log
        .try_clone()
        .map_err(|e| format!("clone sidecar log {log_path}: {e}"))?;

    let mut cmd = zfb_dev_command(zfb_bin, workspace, port);
    cmd.stdout(Stdio::from(sidecar_log))
        .stderr(Stdio::from(sidecar_stderr));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    // Serialize the tiny spawn-to-PGID-publication window with the process-exit
    // hook. If exit wins, no new child is created; if spawn wins, the hook waits
    // until the exact new PGID has been published and then consumes it.
    #[cfg(unix)]
    let _ownership_transition = SIDECAR_OWNERSHIP_TRANSITION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    #[cfg(unix)]
    if OWNED_SIDECAR_PROCESS_GROUP.load(Ordering::SeqCst) <= SIDECAR_OWNERSHIP_EXITING {
        return Err("refusing to start zfb dev while process exit is in progress".to_string());
    }

    let mut child = cmd.spawn().map_err(|e| {
        log_to(log_path, &format!("spawn_zfb_dev: spawn failed: {e}"));
        format!("failed to spawn zfb dev in {}: {e}", workspace.display())
    })?;
    #[cfg(all(test, unix))]
    tests::before_sidecar_claim();
    log_to(log_path, &format!("spawn_zfb_dev: pid={}", child.id()));
    #[cfg(unix)]
    let process_group_id = match i32::try_from(child.id()) {
        Ok(pid) if pid > 0 => pid,
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return Err("spawned zfb dev with an invalid process-group id".to_string());
        }
    };
    let sidecar = Sidecar {
        child,
        #[cfg(unix)]
        process_group_id,
    };
    #[cfg(unix)]
    let sidecar = {
        let mut sidecar = sidecar;
        if let Err(existing) = claim_owned_process_group(process_group_id) {
            kill_sidecar(&mut sidecar, log_path);
            return Err(if existing <= SIDECAR_OWNERSHIP_EXITING {
                "refusing to start zfb dev while process exit is in progress".to_string()
            } else {
                format!(
                    "refusing to replace live owned process group {existing} with {process_group_id}"
                )
            });
        }
        sidecar
    };
    Ok(sidecar)
}

/// Tear down the live sidecar + watcher: drop the `WatchHandle` (stops the
/// watcher) and SIGTERM→SIGKILL the `zfb dev` process group so no owned child
/// remains.
///
/// This MUST run on every app-exit path, not just window close. An app-level
/// Quit (Cmd+Q, Dock → Quit, `osascript 'tell application … to quit'`) can
/// terminate the app WITHOUT reliably emitting `WindowEvent::Destroyed` first,
/// which previously left `zfb dev` orphaned. So the run-event handler
/// calls this from `WindowEvent::Destroyed` AND `ExitRequested` AND `Exit`.
///
/// It is idempotent: the cohesive runtime is removed with `Option::take()`, so
/// whichever exit event fires first does the work and any later call is a
/// no-op. A process-exit hook owns the same exact PGID as a final backstop on
/// macOS, where LaunchServices can finish application termination without
/// giving the run-event callback a usable teardown window.
fn teardown(
    app_handle: &AppHandle,
    resources: &Arc<Mutex<Option<ResourceRuntime>>>,
    log_path: &str,
    shutting_down: bool,
) {
    let state = app_handle.state::<AppState>();
    if shutting_down {
        state.shutting_down.store(true, Ordering::SeqCst);
    }
    let stopped_generation = state.runtime.claim_generation();
    state.runtime.publish_stopped(stopped_generation);
    stop_owned_runtime_resources(app_handle, resources, log_path);
}

/// `libc::kill(target, sig)` with its return value checked and logged on
/// failure (the bare call drops it, so a failed signal — e.g. `ESRCH` for a
/// already-dead target, or `EPERM` — was previously invisible). Returns whether
/// the signal was delivered. `target` is the raw argument (a negative value
/// signals the process group); the caller is responsible for only passing a
/// target it has confirmed is still live (so a recycled PID/PGID is not hit).
#[cfg(unix)]
fn signal_checked(target: i32, sig: i32, log_path: &str, what: &str) -> bool {
    // SAFETY: `kill(2)` is a plain syscall with no memory contract; we only
    // pass an integer pid/pgid and signal number.
    let rc = unsafe { libc::kill(target, sig) };
    if rc != 0 {
        let err = std::io::Error::last_os_error();
        log_to(
            log_path,
            &format!("{what}: kill({target}, {sig}) failed: {err}"),
        );
        false
    } else {
        true
    }
}

/// Poll `try_wait` up to `max` (in `step` increments), returning `true` as soon
/// as the child is reaped. Unlike a fixed `sleep`, this returns immediately once
/// the child exits — important on the main event loop (`ExitRequested`/`Exit`),
/// where a blanket `sleep(500ms)` would stall the loop even when the child has
/// already gone.
fn wait_reaped(child: &mut Child, max: Duration, step: Duration) -> bool {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {}
            // try_wait errored (e.g. already reaped elsewhere) — stop polling.
            Err(_) => return true,
        }
        if start.elapsed() >= max {
            return false;
        }
        thread::sleep(step);
    }
}

#[cfg(unix)]
fn process_group_exists(process_group_id: i32) -> bool {
    if process_group_id <= 0 {
        return false;
    }
    // SAFETY: signal 0 performs an existence/permission check only. The
    // negative id addresses the process group created for this exact child.
    if unsafe { libc::kill(-process_group_id, 0) } == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(unix)]
fn claim_owned_process_group(process_group_id: i32) -> Result<(), i32> {
    let existing = OWNED_SIDECAR_PROCESS_GROUP.load(Ordering::SeqCst);
    if existing > 0 && !process_group_exists(existing) {
        let _ = OWNED_SIDECAR_PROCESS_GROUP.compare_exchange(
            existing,
            0,
            Ordering::SeqCst,
            Ordering::SeqCst,
        );
    }
    OWNED_SIDECAR_PROCESS_GROUP
        .compare_exchange(0, process_group_id, Ordering::SeqCst, Ordering::SeqCst)
        .map(|_| ())
}

#[cfg(unix)]
fn release_owned_process_group(process_group_id: i32) {
    let _ = OWNED_SIDECAR_PROCESS_GROUP.compare_exchange(
        process_group_id,
        0,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
}

/// `applicationWillTerminate` can end a macOS app without Tauri dispatching a
/// usable run event. libc's normal process-exit hook runs inside that native
/// termination path. It has no discovery step: the only target is the PGID
/// stored immediately after this host created it with `process_group(0)`.
#[cfg(unix)]
extern "C" fn stop_owned_sidecar_at_process_exit() {
    let _ownership_transition = SIDECAR_OWNERSHIP_TRANSITION
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Keep the slot terminal while exit handlers run. A late background launch
    // may still reach `spawn` when AppKit bypassed Tauri's shutdown flag; its
    // subsequent claim must fail so that exact new child is torn down too.
    if let Some(process_group_id) = mark_sidecar_ownership_exiting() {
        stop_process_group_at_exit(process_group_id, true);
    }
}

/// Make the ownership slot terminal and return the group exit must stop, even
/// when another exit path has already marked it.
#[cfg(unix)]
fn mark_sidecar_ownership_exiting() -> Option<i32> {
    let exiting = |slot: i32| match slot {
        0 => SIDECAR_OWNERSHIP_EXITING,
        owned if owned > 0 => -owned,
        already_exiting => already_exiting,
    };
    let previous = OWNED_SIDECAR_PROCESS_GROUP
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |slot| {
            Some(exiting(slot))
        })
        .unwrap_or_else(|slot| slot);
    let marked = exiting(previous);
    (marked < SIDECAR_OWNERSHIP_EXITING).then_some(-marked)
}

/// Bounded stop of one exact group: at most 1 s after TERM and 1 s after KILL.
#[cfg(unix)]
fn stop_process_group_at_exit(process_group_id: i32, term_first: bool) -> bool {
    if term_first {
        if process_group_exists(process_group_id) {
            // SAFETY: the negative id is the exact group claimed at sidecar spawn.
            let _ = unsafe { libc::kill(-process_group_id, libc::SIGTERM) };
        }
        if wait_process_group_gone_at_exit(process_group_id, Duration::from_millis(1000)) {
            return true;
        }
    }
    repeat_group_kill(
        GROUP_KILL_BUDGET,
        || {
            if process_group_exists(process_group_id) {
                // SAFETY: the group is still allocated, so the stored PGID still
                // names this exact owned group rather than a recycled identifier.
                let _ = unsafe { libc::kill(-process_group_id, libc::SIGKILL) };
            }
        },
        || wait_process_group_gone_at_exit(process_group_id, Duration::from_millis(25)),
    )
}

#[cfg(unix)]
const GROUP_KILL_BUDGET: Duration = Duration::from_millis(1000);

/// On macOS one group KILL usually misses a member that is being forked at that
/// moment, so repeat it until the group is gone or `budget` is spent. On a
/// starved machine one short wait can spend the whole budget, so a KILL always
/// follows the last wait: every group gets at least two.
#[cfg(unix)]
fn repeat_group_kill(
    budget: Duration,
    mut kill: impl FnMut(),
    mut wait_gone: impl FnMut() -> bool,
) -> bool {
    let start = Instant::now();
    loop {
        kill();
        if wait_gone() {
            return true;
        }
        if start.elapsed() >= budget {
            kill();
            return wait_gone();
        }
    }
}

#[cfg(unix)]
fn wait_process_group_gone_at_exit(process_group_id: i32, max: Duration) -> bool {
    let start = Instant::now();
    loop {
        let mut status = 0;
        // SAFETY: the group leader is the direct child whose PID equals PGID.
        // WNOHANG makes this a bounded reap attempt during process exit.
        let _ = unsafe { libc::waitpid(process_group_id, &mut status, libc::WNOHANG) };
        if !process_group_exists(process_group_id) {
            return true;
        }
        if start.elapsed() >= max {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
fn register_sidecar_process_exit_hook() -> Result<(), String> {
    // SAFETY: the callback has C ABI, no captures, and remains valid for the
    // entire process lifetime.
    let result = unsafe { libc::atexit(stop_owned_sidecar_at_process_exit) };
    if result == 0 {
        Ok(())
    } else {
        Err(format!(
            "register sidecar process-exit hook: status {result}"
        ))
    }
}

/// Direct `SIGTERM`/`SIGINT` must enter the same Quit path as the menu.
/// The default disposition ends the process without Tauri run events, so the
/// owned `zfb` group stays alive. The handler only writes a byte; a watcher
/// thread then asks the app to exit, and `ExitRequested`/`Exit` tear down. A
/// blocked main loop never handles that request, so the same thread stops the
/// owned group and ends the process once a deadline passes.
#[cfg(unix)]
const TERMINATION_SIGNALS: [i32; 2] = [libc::SIGTERM, libc::SIGINT];
// Forced-exit budget. With the 1 s KILL wait these must sum to less than the
// 5 s teardown bound in scripts/test-macos-lifecycle.sh.
#[cfg(unix)]
const TEARDOWN_START_DEADLINE: Duration = Duration::from_millis(1500);
#[cfg(unix)]
const TEARDOWN_FINISH_DEADLINE: Duration = Duration::from_millis(3000);
#[cfg(unix)]
const FORCED_EXIT_LOCK_WAIT: Duration = Duration::from_millis(500);
#[cfg(unix)]
const FORCED_EXIT_LOG_WAIT: Duration = Duration::from_millis(100);

#[cfg(unix)]
static TERMINATION_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
#[cfg(unix)]
static TERMINATION_HANDLERS_RUNNING: AtomicI32 = AtomicI32::new(0);

#[cfg(unix)]
fn errno_location() -> *mut libc::c_int {
    // SAFETY: both calls only return the calling thread's errno address, and
    // both are async-signal-safe.
    #[cfg(target_vendor = "apple")]
    return unsafe { libc::__error() };
    #[cfg(not(target_vendor = "apple"))]
    return unsafe { libc::__errno_location() };
}

#[cfg(unix)]
extern "C" fn note_termination_signal(signal: i32) {
    // SAFETY: the pointer is this thread's errno, valid for the whole call.
    let saved_errno = unsafe { *errno_location() };
    TERMINATION_HANDLERS_RUNNING.fetch_add(1, Ordering::SeqCst);
    let fd = TERMINATION_WRITE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte = [signal as u8];
        // SAFETY: `write` is async-signal-safe. The fd is nonblocking, and a
        // failed installation waits for running handlers before closing it.
        let _ = unsafe { libc::write(fd, byte.as_ptr().cast(), 1) };
    }
    TERMINATION_HANDLERS_RUNNING.fetch_sub(1, Ordering::SeqCst);
    // SAFETY: as above.
    unsafe { *errno_location() = saved_errno };
}

/// Both ends are close-on-exec, so no sidecar inherits them. Only the write end
/// is nonblocking: the handler must never wait, the watcher thread must.
#[cfg(unix)]
fn termination_pipe() -> std::io::Result<(std::io::PipeReader, std::io::PipeWriter)> {
    use std::os::fd::AsRawFd;

    let (reader, writer) = std::io::pipe()?;
    let fd = writer.as_raw_fd();
    // SAFETY: `fd` is open and owned by `writer`; these calls only read and set
    // its status flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((reader, writer))
}

#[cfg(unix)]
fn install_termination_handlers(signals: &[i32]) -> Result<(), String> {
    let mut previous: Vec<(i32, libc::sigaction)> = Vec::with_capacity(signals.len());
    for &signal in signals {
        // SAFETY: a zeroed `sigaction` is a valid value; the handler has C ABI
        // and is async-signal-safe, and both pointers outlive the call.
        let (result, old) = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = note_termination_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old: libc::sigaction = std::mem::zeroed();
            (libc::sigaction(signal, &action, &mut old), old)
        };
        if result != 0 {
            let error = std::io::Error::last_os_error();
            for (signal, old) in previous.iter().rev() {
                // SAFETY: `old` was returned by `sigaction` for this signal.
                let _ = unsafe { libc::sigaction(*signal, old, std::ptr::null_mut()) };
            }
            return Err(format!(
                "install termination handler for signal {signal}: {error}"
            ));
        }
        previous.push((signal, old));
    }
    Ok(())
}

/// `request_exit` must only ask the app to quit. `teardown_started` reports
/// whether the normal path has begun stopping owned resources.
#[cfg(unix)]
fn install_termination_signal_router(
    signals: &[i32],
    log_path: String,
    request_exit: impl FnOnce() + Send + 'static,
    teardown_started: impl Fn() -> bool + Send + 'static,
) -> Result<(), String> {
    use std::io::Read;
    use std::os::fd::{AsRawFd, IntoRawFd};

    let (mut reader, writer) =
        termination_pipe().map_err(|error| format!("termination signal pipe: {error}"))?;
    thread::Builder::new()
        .name("ccresdoc-termination-signal".into())
        .spawn(move || {
            let mut byte = [0u8; 1];
            // `read_exact` retries interrupted reads. It fails only when a
            // failed installation closed the write end.
            if reader.read_exact(&mut byte).is_ok() {
                route_termination_signal(
                    i32::from(byte[0]),
                    log_path,
                    request_exit,
                    teardown_started,
                );
            }
        })
        .map_err(|error| format!("spawn termination signal watcher: {error}"))?;

    TERMINATION_WRITE_FD.store(writer.as_raw_fd(), Ordering::SeqCst);
    if let Err(error) = install_termination_handlers(signals) {
        TERMINATION_WRITE_FD.store(-1, Ordering::SeqCst);
        while TERMINATION_HANDLERS_RUNNING.load(Ordering::SeqCst) != 0 {
            thread::yield_now();
        }
        return Err(error);
    }
    // The handlers use the write end for the rest of the process lifetime.
    let _ = writer.into_raw_fd();
    Ok(())
}

#[cfg(unix)]
fn route_termination_signal(
    signal: i32,
    log_path: String,
    request_exit: impl FnOnce() + Send + 'static,
    teardown_started: impl Fn() -> bool,
) -> ! {
    let received = Instant::now();
    let request_log = log_path.clone();
    // A separate thread, so neither a blocked log write nor a blocked exit
    // request can hold up the deadlines.
    let _ = thread::Builder::new()
        .name("ccresdoc-termination-request".into())
        .spawn(move || {
            log_to(
                &request_log,
                &format!("termination signal {signal}: requesting normal exit"),
            );
            request_exit();
        });

    let deadline = loop {
        let deadline = if teardown_started() {
            TEARDOWN_FINISH_DEADLINE
        } else {
            TEARDOWN_START_DEADLINE
        };
        let elapsed = received.elapsed();
        if elapsed >= deadline {
            break deadline;
        }
        thread::sleep((deadline - elapsed).min(Duration::from_millis(25)));
    };
    force_termination(signal, deadline == TEARDOWN_FINISH_DEADLINE, &log_path)
}

/// Stop the recorded sidecar group without the main loop and end the process.
/// The ownership lock, once taken, is held until `_exit`, so no launch can
/// spawn behind it. `_exit` skips the `atexit` hook, which waits on that lock.
#[cfg(unix)]
fn force_termination(signal: i32, teardown_began: bool, log_path: &str) -> ! {
    let ownership_transition = lock_ownership_transition_within(FORCED_EXIT_LOCK_WAIT);
    let process_group_id = mark_sidecar_ownership_exiting();
    // Teardown that already began has sent TERM; do not grant a second grace.
    let stopped = process_group_id.map(|id| stop_process_group_at_exit(id, !teardown_began));

    let reason = if teardown_began {
        "teardown did not finish"
    } else {
        "teardown did not begin"
    };
    let lock = if ownership_transition.is_some() {
        "taken"
    } else {
        "timed out"
    };
    let group = match (process_group_id, stopped) {
        (Some(id), Some(true)) => format!("group {id} stopped"),
        (Some(id), _) => format!("group {id} survived SIGKILL timeout"),
        (None, _) => "no recorded group".to_string(),
    };
    let message = format!(
        "termination signal {signal}: forced exit ({reason}; ownership lock {lock}; {group})"
    );
    let log_path = log_path.to_string();
    let (logged, wait_logged) = std::sync::mpsc::channel();
    let _ = thread::Builder::new().spawn(move || {
        log_to(&log_path, &message);
        let _ = logged.send(());
    });
    let _ = wait_logged.recv_timeout(FORCED_EXIT_LOG_WAIT);
    // SAFETY: `_exit` ends the process immediately and has no preconditions.
    unsafe { libc::_exit(128 + signal) }
}

#[cfg(unix)]
fn lock_ownership_transition_within(max: Duration) -> Option<std::sync::MutexGuard<'static, ()>> {
    let start = Instant::now();
    loop {
        match SIDECAR_OWNERSHIP_TRANSITION.try_lock() {
            Ok(guard) => return Some(guard),
            Err(std::sync::TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if start.elapsed() >= max {
            return None;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// Reap the direct child while waiting for every member of its exact process
/// group to disappear. The group, rather than the listening port or group
/// leader alone, is the lifecycle contract.
#[cfg(unix)]
fn wait_owned_process_group_gone(
    child: &mut Child,
    process_group_id: i32,
    max: Duration,
    step: Duration,
) -> bool {
    let start = Instant::now();
    loop {
        let _ = child.try_wait();
        if !process_group_exists(process_group_id) {
            return true;
        }
        if start.elapsed() >= max {
            return false;
        }
        thread::sleep(step);
    }
}

#[cfg(unix)]
fn kill_owned_process_group(child: &mut Child, process_group_id: i32, log_path: &str) -> bool {
    repeat_group_kill(
        GROUP_KILL_BUDGET,
        || {
            if process_group_exists(process_group_id) {
                signal_checked(-process_group_id, libc::SIGKILL, log_path, "kill_sidecar");
            }
        },
        || {
            wait_owned_process_group_gone(
                child,
                process_group_id,
                Duration::from_millis(25),
                Duration::from_millis(5),
            )
        },
    )
}

fn kill_sidecar(sidecar: &mut Sidecar, log_path: &str) {
    let pid = sidecar.child.id();
    #[cfg(unix)]
    let process_group_id = sidecar.process_group_id;
    #[cfg(unix)]
    log_to(
        log_path,
        &format!("kill_sidecar: pid={pid} pgid={process_group_id}"),
    );
    #[cfg(not(unix))]
    log_to(log_path, &format!("kill_sidecar: pid={pid}"));

    #[cfg(unix)]
    {
        // Signal the stored group even if its leader exited between readiness
        // and teardown. A surviving group member keeps the PGID allocated, so
        // this still targets the exact app-owned tree rather than a port owner.
        if process_group_exists(process_group_id) {
            signal_checked(-process_group_id, libc::SIGTERM, log_path, "kill_sidecar");
        }

        let gone_after_term = wait_owned_process_group_gone(
            &mut sidecar.child,
            process_group_id,
            Duration::from_millis(1000),
            Duration::from_millis(50),
        );
        if gone_after_term {
            log_to(log_path, "kill_sidecar: group exited after SIGTERM");
        } else {
            log_to(log_path, "kill_sidecar: escalating group to SIGKILL");
            if !kill_owned_process_group(&mut sidecar.child, process_group_id, log_path) {
                log_to(
                    log_path,
                    &format!(
                        "kill_sidecar: process group {process_group_id} survived SIGKILL timeout"
                    ),
                );
            }
        }

        // A child that moved itself out of the group is still represented by
        // the exact `Child` handle. Bound the final reap, then terminate only
        // that owned PID as a defensive fallback.
        if !wait_reaped(
            &mut sidecar.child,
            Duration::from_millis(250),
            Duration::from_millis(25),
        ) {
            let _ = sidecar.child.kill();
            let _ = sidecar.child.wait();
        }
        if !process_group_exists(process_group_id) {
            release_owned_process_group(process_group_id);
        }
    }

    #[cfg(not(unix))]
    {
        if !wait_reaped(
            &mut sidecar.child,
            Duration::from_millis(1000),
            Duration::from_millis(50),
        ) {
            let _ = sidecar.child.kill();
        }
        let _ = sidecar.child.wait();
    }
}

fn stop_owned_runtime_resources(
    app_handle: &AppHandle,
    resources: &Arc<Mutex<Option<ResourceRuntime>>>,
    log_path: &str,
) {
    let state = app_handle.state::<AppState>();
    let mut owned = resources.lock().ok().and_then(|mut slot| slot.take());
    if let Some(ref mut owned) = owned {
        log_to(
            log_path,
            &format!(
                "stop runtime[{}]: sources={}",
                owned.generation,
                owned.source_mounts.len()
            ),
        );
        // Never hold the resource slot while joining: an in-flight callback
        // may be completing its final generation ownership check.
        let watchers = std::mem::replace(
            &mut owned.watchers,
            ResourceWatchers {
                sources: Vec::new(),
                publication: Arc::new(Mutex::new(())),
            },
        );
        drop(watchers);
        kill_sidecar(&mut owned.sidecar, log_path);
    }
    state.effective_port.store(0, Ordering::SeqCst);
}

// ── Error emission ────────────────────────────────

fn emit_launch_error_str(app_handle: &AppHandle, reason: &str) {
    let log_path = log_path(app_handle);
    let payload = serde_json::json!({
        "reason": reason,
        "logPath": log_path,
    });
    log_to(&log_path, &format!("emit_launch_error: reason={reason}"));
    if let Some(w) = app_handle.get_webview_window("main") {
        if let Err(e) = w.emit("launch-error", payload) {
            log_to(&log_path, &format!("emit_launch_error: emit failed: {e}"));
        }
    } else {
        log_to(&log_path, "emit_launch_error: no main window to emit to");
    }
}

fn emit_launch_error(app_handle: &AppHandle, result: &ReadyResult) {
    let reason = match result {
        ReadyResult::Ready | ReadyResult::Superseded => return,
        ReadyResult::Timeout => "timeout",
        ReadyResult::SidecarExited { code } => {
            log_to(
                &log_path(app_handle),
                &format!("emit_launch_error: zfb dev exit code = {code:?}"),
            );
            "sidecar_exited"
        }
    };
    emit_launch_error_str(app_handle, reason);
}

// ── Launch (boot + retry) ─────────────────────────

fn launch_is_current(app_handle: &AppHandle, generation: u64) -> bool {
    app_handle
        .state::<AppState>()
        .runtime
        .generation()
        .load(Ordering::SeqCst)
        == generation
}

fn emit_launch_error_if_current(app_handle: &AppHandle, generation: u64, reason: &str) {
    if launch_is_current(app_handle, generation) {
        emit_launch_error_str(app_handle, reason);
    } else {
        log_to(
            &log_path(app_handle),
            &format!("launch[{generation}]: superseded — suppressing error {reason}"),
        );
    }
}

fn publish_launch_failure(
    state: &AppState,
    generation: u64,
    desired: &EffectiveSettings,
    kind: RuntimeDiagnosticKind,
    attempted_port: Option<u16>,
    message: String,
) {
    state.runtime.publish_failed(
        RuntimeDiagnostic {
            kind,
            preferred_port: desired.preferred_port,
            attempted_port,
            message,
        },
        generation,
    );
}

/// How a watcher rebuild ended when it did not fail.
#[derive(Debug, PartialEq, Eq)]
enum WatchOutcome {
    Published,
    /// A newer generation took over; nothing of this rebuild stays published.
    Superseded,
}

fn rebuild_watched_sources(
    app_handle: &AppHandle,
    desired: &EffectiveSettings,
    workspace: &Path,
    docs_dir: &Path,
    generation: u64,
    log_path: &str,
) -> Result<WatchOutcome, String> {
    if !watcher_publication_allowed(app_handle, generation) {
        return Ok(WatchOutcome::Superseded);
    }
    let candidate = build_candidate(workspace, desired, generation, &|message| {
        log_to(log_path, message)
    })?;
    if !watcher_publication_allowed(app_handle, generation) {
        return Ok(WatchOutcome::Superseded);
    }
    // Promotion and search publication commit one revision together; a
    // superseded watcher generation restores the previous revision.
    let journal = promote_and_publish(workspace, &candidate, "watch-backup")
        .map_err(|error| format!("watch {error}"))?;
    if !watcher_publication_allowed(app_handle, generation) {
        return rollback_source_and_republish(journal, workspace, docs_dir)
            .map(|()| WatchOutcome::Superseded);
    }
    let mounts = candidate
        .source_mounts
        .values()
        .cloned()
        .collect::<Vec<_>>();
    let state = app_handle.state::<AppState>();
    let port = state.effective_port.load(Ordering::SeqCst);
    let ready = runtime::wait_for_ready(
        port,
        Duration::from_secs(45),
        (state.runtime.generation(), generation),
        || None,
        |port| {
            runtime::probe_source_readiness(
                port,
                &mounts,
                &candidate.marker,
                Duration::from_secs(1),
            )
        },
    );
    if ready == ReadyResult::Superseded {
        return rollback_source_and_republish(journal, workspace, docs_dir)
            .map(|()| WatchOutcome::Superseded);
    }
    if ready != ReadyResult::Ready {
        return Err(format!(
            "watch readiness failed: {ready:?}; {}",
            rollback_source_and_republish(journal, workspace, docs_dir)
                .err()
                .unwrap_or_default()
        ));
    }
    if !watcher_publication_allowed(app_handle, generation) {
        return rollback_source_and_republish(journal, workspace, docs_dir)
            .map(|()| WatchOutcome::Superseded);
    }
    journal
        .commit()
        .map_err(|error| format!("watch backup cleanup failed: {error}"))?;
    let recovered = {
        let mut slot = state.resources.lock().unwrap();
        let Some(runtime) = slot
            .as_mut()
            .filter(|runtime| runtime.generation == generation)
        else {
            return Ok(WatchOutcome::Superseded);
        };
        let recovered = runtime.effective.sources != desired.sources;
        runtime.marker.clone_from(&candidate.marker);
        runtime.source_mounts.clone_from(&candidate.source_mounts);
        runtime.effective.sources.clone_from(&desired.sources);
        runtime.counts.clone_from(&candidate.counts);
        recovered
    };
    if recovered {
        state.runtime.publish_ready(
            desired.clone(),
            PortChoice {
                preferred_port: desired.preferred_port,
                effective_port: port,
                fallback_used: desired.preferred_port != port,
            },
            generation,
        );
    }
    state
        .runtime
        .publish_generated(candidate.counts.clone(), generation);
    state.runtime.clear_watch_failure(generation);
    Ok(WatchOutcome::Published)
}

fn start_resource_watchers(
    app_handle: &AppHandle,
    desired: &EffectiveSettings,
    workspace: &Path,
    docs_dir: &Path,
    generation: u64,
    _marker: &str,
    log_path: &str,
) -> Result<ResourceWatchers, String> {
    let mut watchers = ResourceWatchers {
        sources: Vec::new(),
        publication: Arc::new(Mutex::new(())),
    };
    for source in &desired.sources {
        let spec = source_publication::source_spec(source);
        let source_id = source.id.clone();
        let callback_app = app_handle.clone();
        let callback_desired = desired.clone();
        let callback_workspace = workspace.to_path_buf();
        let callback_docs = docs_dir.to_path_buf();
        let callback_log = log_path.to_string();
        let publication = watchers.publication.clone();
        let handle = watch_source(spec, DEFAULT_DEBOUNCE, move |event| {
            if !watcher_publication_allowed(&callback_app, generation) {
                return;
            }
            let _lease = publication.lock().unwrap();
            if !watcher_publication_allowed(&callback_app, generation) {
                return;
            }
            match event {
                SourceWatchEvent::Changed => {
                    match rebuild_watched_sources(
                        &callback_app,
                        &callback_desired,
                        &callback_workspace,
                        &callback_docs,
                        generation,
                        &callback_log,
                    ) {
                        Ok(WatchOutcome::Published) => log_to(
                            &callback_log,
                            &format!("watch[{generation}]: source {source_id} republished"),
                        ),
                        Ok(WatchOutcome::Superseded) => log_to(
                            &callback_log,
                            &format!("watch[{generation}]: source {source_id} superseded; rebuild withdrawn"),
                        ),
                        Err(error) => {
                            callback_app
                                .state::<AppState>()
                                .runtime
                                .publish_watch_failure(error.clone(), generation);
                            log_to(
                                &callback_log,
                                &format!("watch[{generation}]: source {source_id} failed: {error}"),
                            );
                        }
                    }
                }
                SourceWatchEvent::Error(error) => {
                    callback_app
                        .state::<AppState>()
                        .runtime
                        .publish_watch_failure(error.to_string(), generation);
                    log_to(
                        &callback_log,
                        &format!("watch[{generation}]: source {source_id} event failed: {error}"),
                    );
                }
            }
        })
        .map_err(|error| format!("start source watcher '{}': {error}", source.id))?;
        watchers.sources.push(handle);
    }
    Ok(watchers)
}

fn relaunch_previous_runtime(
    app_handle: &AppHandle,
    previous: PreviousRuntime,
    generation: u64,
    log_path: &str,
) -> Result<(ResourceRuntime, PortChoice), String> {
    let docs_dir = previous.workspace.join("src").join("content").join("docs");
    let mounts = previous
        .effective
        .sources
        .iter()
        .map(|source| source.mount.clone())
        .collect::<Vec<_>>();
    let watchers = start_resource_watchers(
        app_handle,
        &previous.effective,
        &previous.workspace,
        &docs_dir,
        generation,
        &previous.marker,
        log_path,
    )?;
    let zfb_bin = resolve_zfb_binary(&previous.workspace)?;
    let port = previous.effective.effective_port;
    let mut sidecar = match spawn_zfb_dev(&zfb_bin, &previous.workspace, port, log_path) {
        Ok(sidecar) => sidecar,
        Err(error) => {
            drop(watchers);
            return Err(error);
        }
    };
    let state = app_handle.state::<AppState>();
    let ready = runtime::wait_for_ready(
        port,
        READY_TIMEOUT,
        (state.runtime.generation(), generation),
        || match sidecar.child.try_wait() {
            Ok(Some(status)) => Some(status.code()),
            _ => None,
        },
        |port| {
            runtime::probe_source_readiness(port, &mounts, &previous.marker, Duration::from_secs(1))
        },
    );
    if ready != ReadyResult::Ready {
        drop(watchers);
        kill_sidecar(&mut sidecar, log_path);
        return Err(format!("restored runtime readiness failed: {ready:?}"));
    }
    let choice = PortChoice {
        preferred_port: previous.effective.preferred_port,
        effective_port: port,
        fallback_used: previous.effective.preferred_port != port,
    };
    Ok((
        ResourceRuntime {
            generation,
            marker: previous.marker,
            source_mounts: previous
                .effective
                .sources
                .iter()
                .map(|source| (source.id.clone(), source.mount.clone()))
                .collect(),
            effective: previous.effective,
            counts: previous.counts,
            workspace: previous.workspace,
            sidecar,
            watchers,
        },
        choice,
    ))
}

fn recover_previous_runtime(
    app_handle: &AppHandle,
    resources: &Arc<Mutex<Option<ResourceRuntime>>>,
    previous: Option<PreviousRuntime>,
    generation: u64,
    log_path: &str,
) -> Result<(), String> {
    let previous = previous.ok_or_else(|| "no previous active runtime".to_string())?;
    let active = previous.effective.clone();
    let counts = previous.counts.clone();
    let (runtime, choice) = relaunch_previous_runtime(app_handle, previous, generation, log_path)?;
    let state = app_handle.state::<AppState>();
    if let Err(mut unpublished) = publish_owned_resource_if_current(
        resources,
        &state.shutting_down,
        state.runtime.generation(),
        generation,
        runtime,
    ) {
        drop(unpublished.watchers);
        kill_sidecar(&mut unpublished.sidecar, log_path);
        return Err("restored runtime superseded before publication".to_string());
    }
    state
        .effective_port
        .store(choice.effective_port, Ordering::SeqCst);
    state.runtime.publish_ready(active, choice, generation);
    state.runtime.publish_generated(counts, generation);
    state.browser_bridge.activate(generation);
    Ok(())
}

/// The full node-free boot, runnable from initial setup, Refresh, and Retry.
/// Resolves workspace + zfb binary, builds/promotes the selected candidate,
/// starts its exact watcher set, spawns `zfb dev`, polls readiness, then
/// publishes and navigates.
///
/// The runtime coordinator's generation guards against stale terminal work,
/// while its serialized apply lease prevents interleaved replacement.
fn launch(app_handle: &AppHandle, my_gen: u64, desired: EffectiveSettings) {
    let log_path = log_path(app_handle);
    let resources_arc = app_handle.state::<AppState>().resources.clone();
    let state = app_handle.state::<AppState>();

    if !launch_is_current(app_handle, my_gen) {
        log_to(
            &log_path,
            &format!("launch[{my_gen}]: superseded before acquiring launch lock"),
        );
        return;
    }

    log_to(&log_path, &format!("launch[{my_gen}]: start"));

    // 1. Resolve a writable workspace.
    let workspace = match resolve_workspace(app_handle, &log_path) {
        Ok(w) => w.path().to_path_buf(),
        Err(e) => {
            log_to(
                &log_path,
                &format!("launch: workspace resolution failed: {e}"),
            );
            publish_launch_failure(
                &state,
                my_gen,
                &desired,
                RuntimeDiagnosticKind::WorkspaceUnavailable,
                None,
                e,
            );
            emit_launch_error_if_current(app_handle, my_gen, "workspace_unavailable");
            return;
        }
    };

    // 2. Resolve the native zfb binary (missing node_modules → error UI).
    let zfb_bin = match resolve_zfb_binary(&workspace) {
        Ok(b) => b,
        Err(e) => {
            log_to(&log_path, &format!("launch: zfb binary unresolved: {e}"));
            publish_launch_failure(
                &state,
                my_gen,
                &desired,
                RuntimeDiagnosticKind::ZfbBinaryMissing,
                None,
                e,
            );
            emit_launch_error_if_current(app_handle, my_gen, "zfb_binary_missing");
            return;
        }
    };

    // 3. Select before disturbing the previous working runtime whenever the
    // requested port is not the port owned by that runtime.
    let previous = state.runtime.snapshot().active;
    let mut ports = SystemPortBoundary;
    let initial_choice = if previous
        .as_ref()
        .is_some_and(|active| active.effective_port == desired.preferred_port)
    {
        Ok(PortChoice {
            preferred_port: desired.preferred_port,
            effective_port: desired.preferred_port,
            fallback_used: false,
        })
    } else {
        runtime::choose_port(
            &mut ports,
            desired.preferred_port,
            desired.fallback_to_free_port,
        )
    };
    let mut choice = match initial_choice {
        Ok(choice) => choice,
        Err(error) => {
            let diagnostic = RuntimeDiagnostic {
                kind: if matches!(error, runtime::PortError::PreferredOccupied { .. }) {
                    RuntimeDiagnosticKind::PreferredPortOccupied
                } else {
                    RuntimeDiagnosticKind::SpawnFailed
                },
                preferred_port: desired.preferred_port,
                attempted_port: Some(desired.preferred_port),
                message: error.to_string(),
            };
            state.runtime.publish_failed(diagnostic, my_gen);
            emit_launch_error_if_current(app_handle, my_gen, "preferred_port_occupied");
            return;
        }
    };

    // Build outside the served tree. On a cold source failure, start the
    // app-owned article without selected sources so the user can repair the
    // persisted catalog there. A working previous runtime is left untouched.
    let mut active_desired = desired.clone();
    let mut cold_source_error = None;
    let candidate = match build_candidate(&workspace, &desired, my_gen, &|message| {
        log_to(&log_path, message)
    }) {
        Ok(candidate) => candidate,
        Err(error) => {
            if resources_arc.lock().unwrap().is_some() {
                publish_launch_failure(
                    &state,
                    my_gen,
                    &desired,
                    RuntimeDiagnosticKind::GenerateFailed,
                    None,
                    error,
                );
                emit_launch_error_if_current(app_handle, my_gen, "generate_failed");
                return;
            }
            log_to(
                &log_path,
                &format!(
                    "launch[{my_gen}]: source generation failed; opening recovery article: {error}"
                ),
            );
            cold_source_error = Some(error);
            active_desired.sources.clear();
            match build_candidate(&workspace, &active_desired, my_gen, &|message| {
                log_to(&log_path, message)
            }) {
                Ok(candidate) => candidate,
                Err(recovery_error) => {
                    publish_launch_failure(
                        &state,
                        my_gen,
                        &desired,
                        RuntimeDiagnosticKind::GenerateFailed,
                        None,
                        recovery_error,
                    );
                    emit_launch_error_if_current(app_handle, my_gen, "generate_failed");
                    return;
                }
            }
        }
    };

    if !launch_is_current(app_handle, my_gen) {
        log_to(
            &log_path,
            &format!("launch[{my_gen}]: superseded after generation"),
        );
        return;
    }

    // 5. Cutover begins here. Capture metadata, then synchronously stop/join
    // only the cohesive app-owned watcher/sidecar set.
    let previous_runtime = resources_arc.lock().unwrap().take();
    let previous_metadata = previous_runtime.as_ref().map(|runtime| PreviousRuntime {
        marker: runtime.marker.clone(),
        // The settings snapshot is authoritative for restart-free appearance
        // changes; the owned runtime retains the source/port identity.
        effective: previous
            .clone()
            .unwrap_or_else(|| runtime.effective.clone()),
        counts: runtime.counts.clone(),
        workspace: runtime.workspace.clone(),
    });
    if let Some(mut old) = previous_runtime {
        drop(old.watchers);
        kill_sidecar(&mut old.sidecar, &log_path);
    }
    state.effective_port.store(0, Ordering::SeqCst);
    state.browser_bridge.deactivate();

    let docs_dir = workspace.join("src").join("content").join("docs");
    let backup_dir = workspace
        .join(".ccresdoc-resource-transitions")
        .join(format!("backup-{}", candidate.marker));
    let journal = match runtime::ManagedSourceJournal::promote(
        &docs_dir,
        &candidate.root,
        &backup_dir,
        &workspace.join(".ccresdoc-owned-sources.json"),
        &candidate.source_mounts,
    ) {
        Ok(journal) => journal,
        Err(error) => {
            let mut diagnostic = RuntimeDiagnostic {
                kind: RuntimeDiagnosticKind::PromotionFailed,
                preferred_port: desired.preferred_port,
                attempted_port: None,
                message: format!("candidate promotion/restore failed: {error}"),
            };
            if let Err(publication) = publish_search_index(&workspace, &docs_dir) {
                diagnostic.kind = RuntimeDiagnosticKind::RestoreFailed;
                diagnostic.message.push_str(&format!(
                    "; restored search-index publication failed: {publication}"
                ));
            }
            if previous_metadata.is_some() {
                if let Err(relaunch) = recover_previous_runtime(
                    app_handle,
                    &resources_arc,
                    previous_metadata,
                    my_gen,
                    &log_path,
                ) {
                    diagnostic.kind = RuntimeDiagnosticKind::RelaunchFailed;
                    diagnostic
                        .message
                        .push_str(&format!("; previous relaunch failed: {relaunch}"));
                    state.runtime.clear_active(my_gen);
                }
            } else {
                state.runtime.clear_active(my_gen);
            }
            state.runtime.publish_failed(diagnostic, my_gen);
            emit_launch_error_if_current(app_handle, my_gen, "promotion_failed");
            return;
        }
    };

    // The old sidecar is stopped, so promote + publication form an
    // unobservable cutover. The new sidecar and watchers never start against a
    // tree whose shared index still describes the previous selection.
    if let Err(error) = publish_search_index(&workspace, &docs_dir) {
        let rollback = rollback_source_and_republish(journal, &workspace, &docs_dir);
        let mut kind = RuntimeDiagnosticKind::PromotionFailed;
        let mut message = format!("candidate search-index publication failed: {error}");
        if let Err(restore) = rollback {
            kind = RuntimeDiagnosticKind::RestoreFailed;
            message.push_str(&format!("; {restore}"));
        }
        if kind != RuntimeDiagnosticKind::RestoreFailed && previous_metadata.is_some() {
            if let Err(relaunch) = recover_previous_runtime(
                app_handle,
                &resources_arc,
                previous_metadata,
                my_gen,
                &log_path,
            ) {
                kind = RuntimeDiagnosticKind::RelaunchFailed;
                message.push_str(&format!("; previous relaunch failed: {relaunch}"));
                state.runtime.clear_active(my_gen);
            }
        } else if kind == RuntimeDiagnosticKind::RestoreFailed {
            state.runtime.clear_active(my_gen);
        }
        publish_launch_failure(&state, my_gen, &desired, kind, None, message);
        emit_launch_error_if_current(app_handle, my_gen, "promotion_failed");
        return;
    }

    // Enabled watcher startup is part of activation. A partial second-watcher
    // failure drops/joins the first before the tree journal is rolled back.
    let watchers = match start_resource_watchers(
        app_handle,
        if cold_source_error.is_some() {
            &desired
        } else {
            &active_desired
        },
        &workspace,
        &docs_dir,
        my_gen,
        &candidate.marker,
        &log_path,
    ) {
        Ok(watchers) => watchers,
        Err(error) if cold_source_error.is_some() => {
            log_to(
                &log_path,
                &format!("launch[{my_gen}]: recovery shell watcher unavailable: {error}"),
            );
            ResourceWatchers {
                sources: Vec::new(),
                publication: Arc::new(Mutex::new(())),
            }
        }
        Err(error) => {
            let rollback = rollback_source_and_republish(journal, &workspace, &docs_dir);
            let mut kind = RuntimeDiagnosticKind::WatchFailed;
            let mut message = match rollback {
                Ok(()) => error,
                Err(restore) => {
                    kind = RuntimeDiagnosticKind::RestoreFailed;
                    format!("{error}; {restore}")
                }
            };
            if kind != RuntimeDiagnosticKind::RestoreFailed && previous_metadata.is_some() {
                if let Err(relaunch) = recover_previous_runtime(
                    app_handle,
                    &resources_arc,
                    previous_metadata,
                    my_gen,
                    &log_path,
                ) {
                    kind = RuntimeDiagnosticKind::RelaunchFailed;
                    message.push_str(&format!("; previous relaunch failed: {relaunch}"));
                    state.runtime.clear_active(my_gen);
                }
            } else if kind == RuntimeDiagnosticKind::RestoreFailed {
                state.runtime.clear_active(my_gen);
            }
            publish_launch_failure(&state, my_gen, &desired, kind, None, message);
            emit_launch_error_if_current(app_handle, my_gen, "watch_failed");
            return;
        }
    };

    // 5/6. Spawn and probe. If the released preflight socket was stolen,
    // retry with a fresh OS-assigned loopback candidate, boundedly.
    let mut result = ReadyResult::Timeout;
    let mut candidate_sidecar = None;
    let mut bind_retry_exhausted = false;
    let mut spawn_failure = None;
    for attempt in 0..runtime::MAX_BIND_ATTEMPTS {
        if attempt > 0 {
            match runtime::choose_port(&mut ports, desired.preferred_port, true) {
                Ok(next) if next.effective_port != desired.preferred_port => choice = next,
                Ok(_) => match ports.fallback_candidate() {
                    Ok(port) => {
                        choice = PortChoice {
                            preferred_port: desired.preferred_port,
                            effective_port: port,
                            fallback_used: true,
                        }
                    }
                    Err(error) => {
                        log_to(&log_path, &format!("fallback allocation failed: {error}"));
                        break;
                    }
                },
                Err(error) => {
                    log_to(&log_path, &format!("fallback allocation failed: {error}"));
                    break;
                }
            }
        }
        match spawn_zfb_dev(&zfb_bin, &workspace, choice.effective_port, &log_path) {
            Ok(sidecar) => candidate_sidecar = Some(sidecar),
            Err(error) => {
                log_to(&log_path, &format!("launch: spawn failed: {error}"));
                spawn_failure = Some(error);
                result = ReadyResult::SidecarExited { code: None };
                break;
            }
        }
        result = runtime::wait_for_ready(
            choice.effective_port,
            READY_TIMEOUT,
            (state.runtime.generation(), my_gen),
            || {
                candidate_sidecar
                    .as_mut()
                    .and_then(|sidecar| match sidecar.child.try_wait() {
                        Ok(Some(status)) => Some(status.code()),
                        _ => None,
                    })
            },
            |port| {
                runtime::probe_source_readiness(
                    port,
                    &candidate
                        .source_mounts
                        .values()
                        .cloned()
                        .collect::<Vec<_>>(),
                    &candidate.marker,
                    Duration::from_secs(1),
                )
            },
        );
        if result != (ReadyResult::SidecarExited { code: None })
            && !matches!(result, ReadyResult::SidecarExited { .. })
        {
            break;
        }
        if let Some(mut sidecar) = candidate_sidecar.take() {
            kill_sidecar(&mut sidecar, &log_path);
        }
        if !desired.fallback_to_free_port
            || ports.is_available(choice.effective_port).unwrap_or(true)
        {
            break;
        }
        bind_retry_exhausted = attempt + 1 == runtime::MAX_BIND_ATTEMPTS;
    }

    // 7. Skip navigate/emit if a newer launch superseded this one.
    if !launch_is_current(app_handle, my_gen) {
        log_to(
            &log_path,
            "launch: superseded by a newer launch — skipping navigate/emit",
        );
        drop(watchers);
        if let Some(mut sidecar) = candidate_sidecar {
            kill_sidecar(&mut sidecar, &log_path);
        }
        match rollback_source_and_republish(journal, &workspace, &docs_dir) {
            Err(error) => log_to(
                &log_path,
                &format!("launch: supersession restore failed: {error}"),
            ),
            Ok(()) if !state.shutting_down.load(Ordering::SeqCst) => {
                let handoff_generation = state.runtime.generation().load(Ordering::SeqCst);
                if previous_metadata.is_some() {
                    if let Err(error) = recover_previous_runtime(
                        app_handle,
                        &resources_arc,
                        previous_metadata,
                        handoff_generation,
                        &log_path,
                    ) {
                        log_to(
                            &log_path,
                            &format!("launch: supersession relaunch failed: {error}"),
                        );
                        state.runtime.clear_active(handoff_generation);
                    }
                }
            }
            Ok(()) => {}
        }
        return;
    }

    match result {
        ReadyResult::Ready => {
            let sidecar = candidate_sidecar.expect("ready sidecar remains owned");
            let marker = candidate.marker.clone();
            let mut active_effective = active_desired.clone();
            active_effective.effective_port = choice.effective_port;
            let ready_runtime = ResourceRuntime {
                generation: my_gen,
                marker,
                source_mounts: candidate.source_mounts.clone(),
                effective: active_effective,
                counts: candidate.counts.clone(),
                workspace: workspace.clone(),
                sidecar,
                watchers,
            };
            if let Err(mut unpublished) = publish_owned_resource_if_current(
                &resources_arc,
                &state.shutting_down,
                state.runtime.generation(),
                my_gen,
                ready_runtime,
            ) {
                let shutting_down = state.shutting_down.load(Ordering::SeqCst);
                let handoff_generation = state.runtime.generation().load(Ordering::SeqCst);
                drop(unpublished.watchers);
                kill_sidecar(&mut unpublished.sidecar, &log_path);
                match rollback_source_and_republish(journal, &workspace, &docs_dir) {
                    Err(error) => log_to(
                        &log_path,
                        &format!("launch: publication restore failed: {error}"),
                    ),
                    Ok(()) if !shutting_down && previous_metadata.is_some() => {
                        if let Err(error) = recover_previous_runtime(
                            app_handle,
                            &resources_arc,
                            previous_metadata,
                            handoff_generation,
                            &log_path,
                        ) {
                            log_to(
                                &log_path,
                                &format!("launch: publication relaunch failed: {error}"),
                            );
                            state.runtime.clear_active(handoff_generation);
                        }
                    }
                    Ok(()) => {}
                }
                return;
            }
            state
                .effective_port
                .store(choice.effective_port, Ordering::SeqCst);
            state.runtime.publish_ready(active_desired, choice, my_gen);
            if let Some(error) = cold_source_error {
                state.runtime.publish_failed(
                    RuntimeDiagnostic {
                        kind: RuntimeDiagnosticKind::GenerateFailed,
                        preferred_port: desired.preferred_port,
                        attempted_port: Some(choice.effective_port),
                        message: error,
                    },
                    my_gen,
                );
            }
            state.browser_bridge.activate(my_gen);
            state
                .runtime
                .publish_generated(candidate.counts.clone(), my_gen);
            if let Err(error) = journal.commit() {
                log_to(
                    &log_path,
                    &format!("launch: backup cleanup failed: {error}"),
                );
            }
            navigate_to_docs(app_handle)
        }
        ReadyResult::Timeout | ReadyResult::SidecarExited { .. } => {
            drop(watchers);
            if let Some(mut sidecar) = candidate_sidecar {
                kill_sidecar(&mut sidecar, &log_path);
            }
            let kind = if spawn_failure.is_some() {
                RuntimeDiagnosticKind::SpawnFailed
            } else if bind_retry_exhausted {
                RuntimeDiagnosticKind::BindRetryExhausted
            } else if matches!(result, ReadyResult::Timeout) {
                RuntimeDiagnosticKind::Timeout
            } else {
                RuntimeDiagnosticKind::SidecarExited
            };
            let mut diagnostic = RuntimeDiagnostic {
                kind,
                preferred_port: desired.preferred_port,
                attempted_port: Some(choice.effective_port),
                message: spawn_failure
                    .clone()
                    .unwrap_or_else(|| format!("{result:?}")),
            };
            let restore_result = rollback_source_and_republish(journal, &workspace, &docs_dir);
            let had_previous = previous_metadata.is_some();
            let recovery = match restore_result {
                Ok(()) if had_previous => recover_previous_runtime(
                    app_handle,
                    &resources_arc,
                    previous_metadata,
                    my_gen,
                    &log_path,
                ),
                Ok(()) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = recovery {
                log_to(&log_path, &format!("launch: recovery failed: {error}"));
                diagnostic.kind = if error.starts_with("source-tree restore failed") {
                    RuntimeDiagnosticKind::RestoreFailed
                } else {
                    RuntimeDiagnosticKind::RelaunchFailed
                };
                diagnostic.message.push_str(&format!("; {error}"));
                state.runtime.clear_active(my_gen);
            } else if !had_previous {
                state.runtime.clear_active(my_gen);
            }
            state.runtime.publish_failed(diagnostic, my_gen);
            if spawn_failure.is_some() {
                emit_launch_error_if_current(app_handle, my_gen, "spawn_failed");
            } else {
                emit_launch_error(app_handle, &result);
            }
        }
        ReadyResult::Superseded => {}
    }
}

fn start_launch(app_handle: &AppHandle) {
    let state = app_handle.state::<AppState>();
    if state.shutting_down.load(Ordering::SeqCst) {
        return;
    }
    let generation = state.runtime.claim_generation();
    let authored = state.runtime.snapshot().authored;
    let desired = authored.effective.clone();
    state.runtime.publish_starting(authored, generation);
    let coordinator = state.runtime.clone();
    let handle = app_handle.clone();
    thread::spawn(move || {
        coordinator.with_serialized_apply(|| launch(&handle, generation, desired))
    });
}

/// The JS that applies a zoom level to the page body. Used both by `apply_zoom`
/// (menu actions) and by the `on_page_load` handler that re-applies the stored
/// zoom after every navigation — `document.body.style.zoom` is page-scoped, so
/// a `navigate_to_docs` (Refresh, launch, retry) would otherwise reset it to 1.
/// Guards on `document.body` existing so it is harmless if eval'd before the
/// body is parsed.
fn zoom_script(level: f64) -> String {
    format!("if (document.body) {{ document.body.style.zoom = '{level}'; }}")
}

fn apply_zoom(app_handle: &AppHandle, level: f64) {
    let state = app_handle.state::<AppState>();
    *state.zoom.lock().unwrap() = level;
    if let Some(w) = app_handle.get_webview_window("main") {
        let _ = w.eval(zoom_script(level));
    }
}

/// Re-apply the stored zoom to the main window's current page. Called after a
/// page finishes loading (via `on_page_load`) so a navigation does not lose the
/// user's chosen zoom. No-op at the default 1.0 level.
fn reapply_zoom(app_handle: &AppHandle) {
    let level = *app_handle.state::<AppState>().zoom.lock().unwrap();
    if let Some(w) = app_handle.get_webview_window("main") {
        let _ = w.eval(zoom_script(level));
    }
}

// ── Navigation filter ─────────────────────────────

/// Allow in-window navigation only for the pinned doc-site origin
/// (`localhost:PORT` / `127.0.0.1:PORT`), tauri/asset protocol URLs, and
/// about:blank. Any other http(s) URL is opened in the OS browser and rejected
/// for in-window navigation.
fn allow_navigation(url: &tauri::Url, effective_port: u16) -> bool {
    match runtime::navigation_decision(url, (effective_port != 0).then_some(effective_port)) {
        NavigationDecision::Allow => true,
        NavigationDecision::OpenExternal => {
            if let Err(e) = open::that(url.as_str()) {
                eprintln!("allow_navigation: failed to open {url} in OS browser: {e}");
            }
            false
        }
        NavigationDecision::Reject => false,
    }
}

fn create_main_window(
    app: &AppHandle,
    navigation_port: Arc<AtomicU16>,
    appearance_seed: appearance::BootstrapSeed,
) -> Result<(), tauri::Error> {
    let mut builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("CCResDoc")
        .inner_size(1200.0, 800.0)
        .initialization_script(appearance::initialization_script(&appearance_seed))
        .on_navigation(move |url| allow_navigation(url, navigation_port.load(Ordering::SeqCst)))
        .on_page_load(|window, payload| {
            if let tauri::webview::PageLoadEvent::Finished = payload.event() {
                reapply_zoom(window.app_handle());
            }
        });
    if ephemeral_webview_enabled() {
        builder = builder.incognito(true);
    }
    builder.build()?;
    Ok(())
}

// ── Main ──────────────────────────────────────────

fn main() {
    #[cfg(unix)]
    register_sidecar_process_exit_hook().expect("sidecar process-exit hook must register");

    let home = match home_dir() {
        Some(home) => PathBuf::from(home),
        None => PathBuf::from("/"),
    };
    let config_path = settings::resolve_config_path()
        .unwrap_or_else(|_| home.join(".config/ccresdoc/config.toml"));
    let settings_store =
        SettingsStore::with_theme_packs(config_path, home, settings::bundled_theme_pack_slugs());
    // Schema v1 is intentionally retired. Recognized v2 settings are instead
    // upgraded atomically so authored source paths and app choices survive.
    match settings_store.retire_recognized_v1() {
        Ok(settings::V1Retirement::Retired(revision)) => eprintln!(
            "settings: retired schema-v1 config {} ({})",
            settings_store.path().display(),
            revision.0
        ),
        Ok(settings::V1Retirement::Changed) => {
            eprintln!("settings: schema-v1 config changed during retirement and was kept")
        }
        Ok(settings::V1Retirement::Absent | settings::V1Retirement::NotRecognized) => {}
        Err(error) => eprintln!("settings: schema-v1 retirement failed: {error}"),
    }
    if let Err(error) = settings_store.migrate_v2() {
        eprintln!("settings: schema-v2 migration failed: {error}");
    }
    let settings_snapshot = settings_store.load();
    let appearance_seed =
        appearance::bootstrap_seed(&settings_snapshot, settings_store.available_theme_packs());
    let browser_bridge =
        browser_bridge::BrowserBridge::new(settings_snapshot.effective.shortcuts.clone());
    let runtime = Arc::new(runtime::ApplyCoordinator::new(settings_snapshot));
    let effective_port = Arc::new(AtomicU16::new(0));
    let app_state = AppState {
        resources: Arc::new(Mutex::new(None)),
        zoom: Mutex::new(1.0),
        log_path: Mutex::new(String::new()),
        runtime,
        settings_store,
        appearance: appearance::AppearanceState::default(),
        browser_bridge,
        effective_port: effective_port.clone(),
        shutting_down: AtomicBool::new(false),
    };
    let resources_for_exit = app_state.resources.clone();
    let navigation_port = effective_port.clone();
    #[cfg(target_os = "macos")]
    let reopen_navigation_port = navigation_port.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_state)
        .invoke_handler(tauri::generate_handler![
            browser_bridge::get_browser_bootstrap,
            browser_bridge::update_browser_navigation_state,
            browser_bridge::set_shortcut_capture_active,
            browser_bridge::open_current_page_in_default_browser,
            browser_bridge::reload_documentation,
            settings_commands::retry_launch,
            settings_commands::open_settings_window,
            settings_commands::get_settings_snapshot,
            settings_commands::update_appearance,
            settings_commands::preview_appearance,
            settings_commands::clear_appearance_preview,
            settings_commands::validate_settings_draft,
            settings_commands::save_and_apply_settings,
            settings_commands::rebase_stale_settings,
            settings_commands::replace_malformed_settings,
            settings_commands::pick_source_directory,
            settings_commands::open_config_file,
            settings_commands::reveal_config_file,
            source_commands::get_source_editor_snapshot,
            source_commands::validate_source_editor_draft,
            source_commands::save_source_editor_draft,
            source_commands::rebase_source_editor_draft,
            source_commands::apply_saved_sources,
            source_commands::pick_document_source_directory,
            source_commands::recover_document_source,
            source_commands::open_document_source_editor,
        ])
        .setup(move |app| {
            // Resolve the log path under the app-data dir (always writable).
            let app_data = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| PathBuf::from("/tmp"));
            let _ = fs::create_dir_all(&app_data);
            let log_path = app_data.join("ccresdoc.log").to_string_lossy().into_owned();
            {
                let state = app.state::<AppState>();
                *state.log_path.lock().unwrap() = log_path.clone();
            }
            log_to(&log_path, "setup: starting CCResDoc");
            #[cfg(unix)]
            {
                let exit_handle = app.handle().clone();
                let state_handle = app.handle().clone();
                install_termination_signal_router(
                    &TERMINATION_SIGNALS,
                    log_path.clone(),
                    move || exit_handle.exit(0),
                    move || {
                        state_handle
                            .state::<AppState>()
                            .shutting_down
                            .load(Ordering::SeqCst)
                    },
                )
                .unwrap_or_else(|error| {
                    log_to(
                        &log_path,
                        &format!("termination signal router failed: {error}"),
                    );
                });
            }

            // ── Menu ──
            let built_menu = menu::build(app)?;
            app.set_menu(built_menu.menu)?;
            app.state::<AppState>()
                .browser_bridge
                .install_handles(built_menu.browser);

            app.on_menu_event(|app_handle, event| match event.id().as_ref() {
                SETTINGS_MENU_ID => {
                    if let Err(error) = open_or_focus_settings(app_handle) {
                        log_to(
                            &self::log_path(app_handle),
                            &format!("open Settings failed: {error}"),
                        );
                    }
                }
                "devtools" => {
                    if let Some(w) = app_handle.get_webview_window("main") {
                        if w.is_devtools_open() {
                            w.close_devtools();
                        } else {
                            w.open_devtools();
                        }
                    }
                }
                "actual_size" => apply_zoom(app_handle, 1.0),
                "zoom_in" => {
                    let state = app_handle.state::<AppState>();
                    let z = (*state.zoom.lock().unwrap() + 0.1).min(3.0);
                    apply_zoom(app_handle, z);
                }
                "zoom_out" => {
                    let state = app_handle.state::<AppState>();
                    let z = (*state.zoom.lock().unwrap() - 0.1).max(0.1);
                    apply_zoom(app_handle, z);
                }
                menu_id => {
                    let Some(command_id) = menu::browser_command_id(menu_id) else {
                        return;
                    };
                    if browser_bridge::emit_native_command(app_handle, command_id).is_none() {
                        return;
                    }
                    if command_id == "open-in-default-browser" {
                        let app = app_handle.clone();
                        tauri::async_runtime::spawn(async move {
                            let Some(window) = app.get_webview_window("main") else {
                                return;
                            };
                            let _ = browser_bridge::open_current_page_in_default_browser(
                                window,
                                app.clone(),
                            )
                            .await;
                        });
                    }
                }
            });

            // ── Window ──
            // Open immediately with the bundled loading page (anti-white-flash),
            // then a background thread does the node-free boot and navigates.
            // Use App("index.html") (the bundled frontendDist page) explicitly —
            // NOT WebviewUrl::default(), which in dev resolves to `devUrl`
            // (:4892) and would show connection-refused before zfb dev binds.
            // The host owns `zfb dev` in BOTH dev and prod, so the loading page
            // + readiness-navigate flow must run in both modes.
            create_main_window(
                app.handle(),
                navigation_port.clone(),
                appearance_seed.clone(),
            )?;

            start_launch(app.handle());

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(move |app_handle, event| {
            // Main-window destruction stops owned runtime resources but leaves
            // the macOS app available for Dock reopen. Settings close is
            // intercepted and hidden. App-level Quit still tears down through
            // ExitRequested/Exit; take-once cleanup makes repeated events safe.
            let action = match &event {
                tauri::RunEvent::WindowEvent { label, event, .. } => {
                    let kind = match event {
                        tauri::WindowEvent::CloseRequested { .. } => "close_requested",
                        tauri::WindowEvent::Destroyed => "destroyed",
                        _ => "other",
                    };
                    lifecycle_action(kind, Some(label))
                }
                tauri::RunEvent::ExitRequested { .. } => lifecycle_action("exit_requested", None),
                tauri::RunEvent::Exit => lifecycle_action("exit", None),
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => lifecycle_action("reopen", None),
                _ => LifecycleAction::Ignore,
            };
            match action {
                LifecycleAction::HideSettings => {
                    if let tauri::RunEvent::WindowEvent {
                        event: tauri::WindowEvent::CloseRequested { api, .. },
                        ..
                    } = &event
                    {
                        api.prevent_close();
                        let state = app_handle.state::<AppState>();
                        state.browser_bridge.set_capture_active(false);
                        browser_bridge::emit_browser_bootstrap(app_handle);
                        state.appearance.clear_preview();
                        let authoritative = state.settings_store.load();
                        let _ = app_handle.emit(
                            appearance::APPEARANCE_EVENT,
                            state.appearance.envelope(&authoritative),
                        );
                        if let Some(window) = app_handle.get_webview_window(SETTINGS_WINDOW_LABEL) {
                            let _ = window.eval(
                                "window.dispatchEvent(new Event('ccresdoc-settings-native-close'))",
                            );
                            let _ = window.hide();
                        }
                        if let Some(main) = app_handle.get_webview_window("main") {
                            let _ = main.set_focus();
                        }
                    }
                }
                LifecycleAction::StopForMainClose => {
                    app_handle.state::<AppState>().browser_bridge.deactivate();
                    let log_path = log_path(app_handle);
                    teardown(app_handle, &resources_for_exit, &log_path, false);
                }
                LifecycleAction::Shutdown => {
                    app_handle.state::<AppState>().browser_bridge.deactivate();
                    let log_path = log_path(app_handle);
                    teardown(app_handle, &resources_for_exit, &log_path, true);
                }
                LifecycleAction::ReopenMain => {
                    #[cfg(target_os = "macos")]
                    if let Some(main) = app_handle.get_webview_window("main") {
                        let _ = main.show();
                        if main.is_minimized().unwrap_or(false) {
                            let _ = main.unminimize();
                        }
                        let _ = main.set_focus();
                    } else {
                        let state = app_handle.state::<AppState>();
                        let seed = appearance::bootstrap_seed(
                            &state.settings_store.load(),
                            state.settings_store.available_theme_packs(),
                        );
                        match create_main_window(app_handle, reopen_navigation_port.clone(), seed) {
                            Ok(()) => {
                                if app_handle.state::<AppState>().runtime.snapshot().phase
                                    == runtime::RuntimePhase::Ready
                                {
                                    navigate_fresh_main_to_docs(app_handle);
                                } else {
                                    start_launch(app_handle);
                                }
                            }
                            Err(error) => log_to(
                                &log_path(app_handle),
                                &format!("reopen main window failed: {error}"),
                            ),
                        }
                    }
                }
                LifecycleAction::Ignore => {}
            }
            if let tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Focused(false),
                ..
            } = &event
            {
                if label == SETTINGS_WINDOW_LABEL {
                    app_handle
                        .state::<AppState>()
                        .browser_bridge
                        .set_capture_active(false);
                    browser_bridge::emit_browser_bootstrap(app_handle);
                }
            }
        });
}

// ── Tests ─────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{EffectiveSource, RuleSnapshot};

    fn read_tauri_conf() -> serde_json::Value {
        let conf_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
        let raw = std::fs::read_to_string(&conf_path).expect("Failed to read tauri.conf.json");
        serde_json::from_str(&raw).expect("Failed to parse tauri.conf.json")
    }

    #[test]
    fn docs_path_starts_with_slash() {
        assert!(
            runtime::DOCS_PATH.starts_with('/'),
            "DOCS_PATH must start with /"
        );
    }

    #[test]
    fn stale_or_shutdown_launches_cannot_publish_owned_resources() {
        assert!(resource_publication_allowed(false, 7, 7));
        assert!(!resource_publication_allowed(false, 8, 7));
        assert!(!resource_publication_allowed(true, 7, 7));
    }

    #[test]
    fn owned_resource_publication_rechecks_the_lease_inside_the_slot_lock() {
        let slot = Mutex::new(None);
        let shutting_down = AtomicBool::new(false);
        let generation = AtomicU64::new(7);

        assert_eq!(
            publish_owned_resource_if_current(&slot, &shutting_down, &generation, 6, "stale",),
            Err("stale")
        );
        assert!(slot.lock().unwrap().is_none());

        shutting_down.store(true, Ordering::SeqCst);
        assert_eq!(
            publish_owned_resource_if_current(&slot, &shutting_down, &generation, 7, "shutdown",),
            Err("shutdown")
        );
        assert!(slot.lock().unwrap().is_none());

        shutting_down.store(false, Ordering::SeqCst);
        assert_eq!(
            publish_owned_resource_if_current(&slot, &shutting_down, &generation, 7, "current",),
            Ok(())
        );
        assert_eq!(*slot.lock().unwrap(), Some("current"));
    }

    #[test]
    fn ephemeral_webview_is_explicitly_opted_in() {
        assert!(!ephemeral_webview_enabled_value(None));
        assert!(!ephemeral_webview_enabled_value(Some("true")));
        assert!(ephemeral_webview_enabled_value(Some("1")));
    }

    #[test]
    fn docs_url_is_canonical_docs_shell_on_port() {
        assert_eq!(runtime::DOCS_PATH, "/docs/");
        let docs_url = runtime::docs_url(settings::DEFAULT_PORT);
        assert_eq!(
            docs_url,
            format!("http://localhost:{}/docs/", settings::DEFAULT_PORT)
        );
        let url: Result<tauri::Url, _> = docs_url.parse();
        assert!(url.is_ok(), "docs_url should parse: {docs_url}");
    }

    #[test]
    fn candidate_generation_covers_variable_sources_without_touching_live_tree() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("workspace");
        let live_docs = workspace.join("src/content/docs");
        fs::create_dir_all(&live_docs).unwrap();
        fs::write(live_docs.join("foreign.mdx"), "served-before-cutover").unwrap();
        let claude = temp.path().join("claude");
        let codex = temp.path().join("codex");
        fs::create_dir_all(&claude).unwrap();
        fs::create_dir_all(&codex).unwrap();
        fs::write(claude.join("CLAUDE.md"), "# Claude").unwrap();
        fs::write(codex.join("AGENTS.md"), "# Codex").unwrap();

        for (generation, claude_enabled, codex_enabled) in [
            (1, false, false),
            (2, true, false),
            (3, false, true),
            (4, true, true),
        ] {
            let mut sources = Vec::new();
            if claude_enabled {
                sources.push(EffectiveSource {
                    id: "source-claude".into(),
                    label: "Claude".into(),
                    root: claude.clone(),
                    scan_root: claude.clone(),
                    mount: "claude".into(),
                    rules: RuleSnapshot::ClaudeCode {
                        definition_version: 1,
                    },
                });
            }
            if codex_enabled {
                sources.push(EffectiveSource {
                    id: "source-codex".into(),
                    label: "Codex".into(),
                    root: codex.clone(),
                    scan_root: codex.clone(),
                    mount: "codex".into(),
                    rules: RuleSnapshot::Codex {
                        definition_version: 1,
                    },
                });
            }
            let effective = EffectiveSettings {
                sources,
                claude_resources: claude_enabled,
                codex_resources: codex_enabled,
                claude_dir: claude_enabled.then(|| claude.clone()),
                codex_dir: codex_enabled.then(|| codex.clone()),
                appearance_mode: settings::AppearanceMode::System,
                theme_pack: "default".into(),
                preferred_port: settings::DEFAULT_PORT,
                effective_port: settings::DEFAULT_PORT,
                fallback_to_free_port: true,
                shortcuts: settings::default_shortcut_entries(),
            };
            let candidate = build_candidate(&workspace, &effective, generation, &|_| {}).unwrap();
            assert_eq!(
                candidate
                    .root
                    .join("claude/instructions/index.mdx")
                    .exists(),
                claude_enabled
            );
            assert_eq!(
                candidate.root.join("codex/instructions/index.mdx").exists(),
                codex_enabled
            );
            assert_eq!(
                candidate.counts.source_pages.len(),
                usize::from(claude_enabled) + usize::from(codex_enabled)
            );
            for mount in candidate.source_mounts.values() {
                let overview =
                    fs::read_to_string(candidate.root.join(mount).join("index.mdx")).unwrap();
                assert!(overview.contains(&candidate.marker));
            }
            assert_eq!(
                fs::read_to_string(live_docs.join("foreign.mdx")).unwrap(),
                "served-before-cutover"
            );
        }
    }

    #[test]
    fn partial_second_generator_failure_discards_candidate_and_preserves_live_tree() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("workspace");
        let live_docs = workspace.join("src/content/docs");
        let claude = temp.path().join("claude");
        fs::create_dir_all(&live_docs).unwrap();
        fs::create_dir_all(&claude).unwrap();
        fs::write(claude.join("CLAUDE.md"), "# generated first").unwrap();
        fs::write(live_docs.join("served.mdx"), "previous").unwrap();
        let effective = EffectiveSettings {
            sources: vec![
                EffectiveSource {
                    id: "first".into(),
                    label: "First".into(),
                    root: claude.clone(),
                    scan_root: claude.clone(),
                    mount: "first".into(),
                    rules: RuleSnapshot::ClaudeCode {
                        definition_version: 1,
                    },
                },
                EffectiveSource {
                    id: "second".into(),
                    label: "Second".into(),
                    root: workspace.clone(),
                    scan_root: workspace.clone(),
                    mount: "second".into(),
                    rules: RuleSnapshot::Codex {
                        definition_version: 1,
                    },
                },
            ],
            claude_resources: true,
            codex_resources: true,
            claude_dir: Some(claude),
            // The candidate is below workspace, so Codex rejects this source
            // before walking it under the source↔docs ancestry contract.
            codex_dir: Some(workspace.clone()),
            appearance_mode: settings::AppearanceMode::System,
            theme_pack: "default".into(),
            preferred_port: settings::DEFAULT_PORT,
            effective_port: settings::DEFAULT_PORT,
            fallback_to_free_port: true,
            shortcuts: settings::default_shortcut_entries(),
        };
        let error = build_candidate(&workspace, &effective, 9, &|_| {}).unwrap_err();
        assert!(error.contains("source 'second' candidate generation failed"));
        assert_eq!(
            fs::read_to_string(live_docs.join("served.mdx")).unwrap(),
            "previous"
        );
        let transitions = workspace.join(".ccresdoc-resource-transitions");
        assert!(
            !transitions.exists() || fs::read_dir(&transitions).unwrap().next().is_none(),
            "failed candidate should be cleaned exactly"
        );
    }

    #[test]
    fn promoted_and_rolled_back_sources_republish_matching_search_indexes() {
        let temp = tempfile::TempDir::new().unwrap();
        let workspace = temp.path().join("workspace");
        let docs = workspace.join("src/content/docs");
        let initial = workspace.join("initial");
        let initial_backup = workspace.join("initial-backup");
        let manifest = workspace.join(".ccresdoc-owned-sources.json");
        fs::create_dir_all(initial.join("first")).unwrap();
        fs::write(
            initial.join("first/old.mdx"),
            "---\ntitle: Old\n---\n\nold body\n",
        )
        .unwrap();
        runtime::ManagedSourceJournal::promote(
            &docs,
            &initial,
            &initial_backup,
            &manifest,
            &std::collections::BTreeMap::from([("source-a".into(), "first".into())]),
        )
        .unwrap()
        .commit()
        .unwrap();
        publish_search_index(&workspace, &docs).unwrap();
        assert!(
            fs::read_to_string(workspace.join("public/docs/search-index.json"))
                .unwrap()
                .contains("source-a:first/old")
        );

        let candidate = workspace.join("candidate");
        let backup = workspace.join("backup");
        fs::create_dir_all(candidate.join("second")).unwrap();
        fs::write(
            candidate.join("second/new.mdx"),
            "---\ntitle: New\n---\n\nnew body\n",
        )
        .unwrap();
        let journal = runtime::ManagedSourceJournal::promote(
            &docs,
            &candidate,
            &backup,
            &manifest,
            &std::collections::BTreeMap::from([("source-b".into(), "second".into())]),
        )
        .unwrap();
        publish_search_index(&workspace, &docs).unwrap();
        let promoted = fs::read_to_string(workspace.join("public/docs/search-index.json")).unwrap();
        assert!(promoted.contains("source-b:second/new"));
        assert!(!promoted.contains("source-a:first/old"));

        rollback_source_and_republish(journal, &workspace, &docs).unwrap();
        let restored = fs::read_to_string(workspace.join("public/docs/search-index.json")).unwrap();
        assert!(restored.contains("source-a:first/old"));
        assert!(!restored.contains("source-b:second/new"));
    }

    #[test]
    fn appearance_bootstrap_is_document_start_not_page_load_eval() {
        let source = include_str!("main.rs");
        assert!(source.contains(".initialization_script(appearance::initialization_script"));
        assert!(source.contains("appearance::window_name_script"));
        let page_load = source
            .split(".on_page_load")
            .nth(1)
            .and_then(|tail| tail.split(".build()?").next())
            .unwrap();
        assert!(page_load.contains("reapply_zoom"));
        assert!(!page_load.contains("appearance"));
    }

    #[test]
    fn zfb_command_removes_inherited_boot_lazy() {
        let command = zfb_dev_command(Path::new("/tmp/native-zfb"), Path::new("/tmp/app"), 53003);
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(args, ["dev", "--host", "127.0.0.1", "--port", "53003"]);
        let boot_lazy = command
            .get_envs()
            .find(|(key, _)| *key == "ZFB_DEV_BOOT_LAZY");
        assert!(
            matches!(boot_lazy, Some((_, None))),
            "ZFB_DEV_BOOT_LAZY must be explicitly removed from the child environment"
        );
    }

    #[test]
    fn claude_dir_is_absolute_and_not_home() {
        let c = PathBuf::from(home_dir().expect("HOME should resolve")).join(".claude");
        assert!(c.is_absolute(), "claude_dir must be absolute");
        assert!(
            c.ends_with(".claude"),
            "claude_dir must end with .claude, not be $HOME"
        );
    }

    #[test]
    fn zfb_platform_package_resolves_on_supported_targets() {
        // On any host this crate compiles for here, the map must hit.
        let pkg = zfb_platform_package();
        assert!(
            pkg.is_some(),
            "no zfb platform package for {}-{}",
            env::consts::OS,
            env::consts::ARCH
        );
        assert!(pkg.unwrap().starts_with("@takazudo/zfb-"));
    }

    #[test]
    fn zfb_platform_package_preserves_the_five_published_targets() {
        assert_eq!(
            zfb_platform_package_for("macos", "aarch64"),
            Some("@takazudo/zfb-darwin-arm64")
        );
        assert_eq!(
            zfb_platform_package_for("macos", "x86_64"),
            Some("@takazudo/zfb-darwin-x64")
        );
        assert_eq!(
            zfb_platform_package_for("linux", "aarch64"),
            Some("@takazudo/zfb-linux-arm64-gnu")
        );
        assert_eq!(
            zfb_platform_package_for("linux", "x86_64"),
            Some("@takazudo/zfb-linux-x64-gnu")
        );
        assert_eq!(
            zfb_platform_package_for("windows", "x86_64"),
            Some("@takazudo/zfb-win32-x64-msvc")
        );
        assert_eq!(zfb_platform_package_for("windows", "aarch64"), None);
    }

    #[test]
    fn zfb_binary_name_is_not_the_node_wrapper() {
        // Must be the bare platform binary, never `.bin/zfb` (Node shebang).
        let name = zfb_binary_name();
        assert!(name == "zfb" || name == "zfb.exe");
    }

    #[test]
    fn resolve_zfb_binary_errors_when_node_modules_absent() {
        let tmp = std::env::temp_dir().join("ccresdoc-test-no-nm");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let res = resolve_zfb_binary(&tmp);
        assert!(res.is_err(), "missing node_modules should error");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(unix)]
    #[test]
    fn resolve_zfb_binary_rejects_a_non_executable_file() {
        use std::os::unix::fs::PermissionsExt;

        let tmp =
            std::env::temp_dir().join(format!("ccresdoc-test-nonexec-zfb-{}", std::process::id()));
        let binary = tmp
            .join("node_modules")
            .join(zfb_platform_package().unwrap())
            .join(zfb_binary_name());
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, b"not executable").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o644)).unwrap();

        let error = resolve_zfb_binary(&tmp).expect_err("non-executable binary must fail");
        assert!(
            error.contains("not executable"),
            "unexpected error: {error}"
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn navigation_filter_allows_localhost_only() {
        let ok: tauri::Url = "http://localhost:4892/docs/".parse().unwrap();
        let loop_ok: tauri::Url = "http://127.0.0.1:4892/".parse().unwrap();
        let external: tauri::Url = "https://example.com/".parse().unwrap();
        assert!(allow_navigation(&ok, 4892));
        assert!(allow_navigation(&loop_ok, 4892));
        assert!(
            !allow_navigation(&external, 4892),
            "external links must open in OS browser"
        );
    }

    // ── tauri.conf.json assertions ──────────────────

    #[test]
    fn tauri_conf_devurl_points_to_canonical_docs_shell() {
        let conf = read_tauri_conf();
        let dev_url = conf["build"]["devUrl"]
            .as_str()
            .expect("devUrl must be a string");
        assert_eq!(
            dev_url,
            runtime::docs_url(settings::DEFAULT_PORT),
            "devUrl should equal the canonical docs URL"
        );
    }

    #[test]
    fn tauri_conf_enables_global_tauri() {
        let conf = read_tauri_conf();
        let flag = conf["app"]["withGlobalTauri"].as_bool();
        assert_eq!(
            flag,
            Some(true),
            "app.withGlobalTauri must be true for the bundled loading page"
        );
    }

    #[test]
    fn tauri_conf_keeps_product_and_identifier() {
        let conf = read_tauri_conf();
        assert_eq!(conf["productName"].as_str(), Some("CCResDoc"));
        assert_eq!(conf["identifier"].as_str(), Some("com.takazudo.ccresdoc"));
    }

    #[test]
    fn tauri_conf_has_real_icon() {
        let conf = read_tauri_conf();
        let icons = conf["bundle"]["icon"]
            .as_array()
            .expect("bundle.icon must be an array");
        assert!(!icons.is_empty(), "bundle.icon must be populated (was [])");
    }

    #[test]
    fn tauri_conf_leaves_the_macos_floor_to_the_merged_info_plist() {
        let conf = read_tauri_conf();
        assert!(
            conf["bundle"]["macOS"]["minimumSystemVersion"].is_null(),
            "minimumSystemVersion must stay null; a value is exported as MACOSX_DEPLOYMENT_TARGET to every crate"
        );
        let plist =
            std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Info.plist"))
                .expect("Failed to read Info.plist");
        let compact: String = plist.split_whitespace().collect();
        assert!(
            compact.contains("<key>LSMinimumSystemVersion</key><string>27.0</string>"),
            "Info.plist must require macOS 27.0"
        );
    }

    #[test]
    fn tauri_conf_bundles_only_the_staged_runtime_workspace() {
        let conf = read_tauri_conf();
        let resources = conf["bundle"]["resources"].clone();
        let bundles_runtime = match &resources {
            serde_json::Value::String(s) => s.contains("runtime-workspace/"),
            serde_json::Value::Array(arr) => arr.iter().any(|v| {
                v.as_str()
                    .map(|s| s.contains("runtime-workspace/"))
                    .unwrap_or(false)
            }),
            _ => false,
        };
        assert!(
            bundles_runtime,
            "bundle.resources should include runtime-workspace/**, got: {resources}"
        );
        assert!(
            !resources.to_string().contains("../app"),
            "bundle.resources must not ship the unpruned app tree: {resources}"
        );
    }

    // ── copy_workspace / copy_dir_recursive ─────────

    /// Build a small source tree: a file, a nested subdir with a file, and a
    /// symlink. Returns the temp dir root (caller removes it).
    fn make_sample_tree(root: &Path) {
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("top.txt"), b"top-contents").unwrap();
        std::fs::write(root.join("sub").join("nested.txt"), b"nested-contents").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("top.txt", root.join("link-to-top")).unwrap();
    }

    /// Assert `dst` mirrors the tree `make_sample_tree` created in `src`:
    /// identical file contents, nested structure, and a preserved symlink.
    fn assert_tree_copied(dst: &Path) {
        assert_eq!(
            std::fs::read(dst.join("top.txt")).unwrap(),
            b"top-contents",
            "top file contents must match"
        );
        assert_eq!(
            std::fs::read(dst.join("sub").join("nested.txt")).unwrap(),
            b"nested-contents",
            "nested file contents must match"
        );
        #[cfg(unix)]
        {
            let link = dst.join("link-to-top");
            let meta =
                std::fs::symlink_metadata(&link).expect("symlink entry must exist in the copy");
            assert!(
                meta.file_type().is_symlink(),
                "link-to-top must be preserved AS a symlink, not dereferenced into a regular file"
            );
            assert_eq!(
                std::fs::read_link(&link).unwrap(),
                Path::new("top.txt"),
                "symlink target must be preserved"
            );
        }
    }

    /// `copy_workspace` produces a faithful copy regardless of which path it
    /// took (clonefile/native `cp` on macOS, byte copy elsewhere or on `cp`
    /// failure). This exercises the macOS fast path on macOS and the portable
    /// fallback on other platforms.
    #[test]
    fn copy_workspace_preserves_files_and_symlinks() {
        let base =
            std::env::temp_dir().join(format!("ccresdoc-test-copyws-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        let _ = std::fs::remove_dir_all(&base);
        make_sample_tree(&src);

        copy_workspace(&src, &dst, "").expect("copy_workspace should succeed");
        assert_tree_copied(&dst);

        let _ = std::fs::remove_dir_all(&base);
    }

    /// The portable fallback copies an identical tree (file contents, nested
    /// dirs, symlink preserved as a symlink) — this is the path used on
    /// non-macOS and whenever the macOS `cp` fast paths fail.
    #[test]
    fn copy_dir_recursive_preserves_files_and_symlinks() {
        let base =
            std::env::temp_dir().join(format!("ccresdoc-test-copyrec-{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        let _ = std::fs::remove_dir_all(&base);
        make_sample_tree(&src);

        copy_dir_recursive(&src, &dst).expect("copy_dir_recursive should succeed");
        assert_tree_copied(&dst);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    const TERMINATION_MODE_ENV: &str = "CCRESDOC_TEST_TERMINATION_MODE";
    #[cfg(unix)]
    const TERMINATION_DIR_ENV: &str = "CCRESDOC_TEST_TERMINATION_DIR";
    /// The bound `scripts/test-macos-lifecycle.sh` holds the packaged app to.
    #[cfg(unix)]
    const TERMINATION_BOUND: Duration = Duration::from_millis(5000);

    #[cfg(unix)]
    const COOPERATIVE_SIDECAR: &str = "#!/bin/sh
trap 'echo term > got-term; exit 0' TERM
echo $$ > pgid.tmp && mv pgid.tmp pgid
while :; do sleep 0.05; done
";
    #[cfg(unix)]
    const STUBBORN_SIDECAR: &str = "#!/bin/sh
trap '' TERM HUP INT
(while :; do sleep 1; done) &
echo $$ > pgid.tmp && mv pgid.tmp pgid
while :; do sleep 1; done
";

    /// Called by `spawn_zfb_dev` between the spawn and the ownership claim.
    /// In the `claim-window` helper it signals the process there and keeps the
    /// window open until the forced path is already waiting for the lock.
    #[cfg(unix)]
    pub(super) fn before_sidecar_claim() {
        if std::env::var_os(TERMINATION_MODE_ENV).is_some_and(|mode| mode == "claim-window") {
            // SAFETY: signals only this helper process.
            unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
            thread::sleep(TEARDOWN_START_DEADLINE + Duration::from_millis(100));
        }
    }

    #[cfg(unix)]
    fn write_fake_zfb(dir: &Path, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let bin = dir.join("fake-zfb");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        bin
    }

    #[cfg(unix)]
    fn wait_for_file(path: &Path) -> String {
        let start = Instant::now();
        loop {
            if let Ok(contents) = std::fs::read_to_string(path) {
                if contents.ends_with('\n') {
                    return contents;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{} never appeared",
                path.display()
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Body of the helper process: the production spawn, claim, exit hook and
    /// signal router, with only the app's main loop replaced per mode.
    #[cfg(unix)]
    #[test]
    fn termination_helper_process() {
        let Some(mode) = std::env::var_os(TERMINATION_MODE_ENV) else {
            return;
        };
        let mode = mode.into_string().unwrap();
        let dir = PathBuf::from(std::env::var_os(TERMINATION_DIR_ENV).unwrap());
        let log = dir.join("host.log").to_string_lossy().into_owned();
        let teardown_began = Arc::new(AtomicBool::new(false));

        register_sidecar_process_exit_hook().unwrap();
        let exit_mode = mode.clone();
        let exit_flag = teardown_began.clone();
        install_termination_signal_router(
            &TERMINATION_SIGNALS,
            log.clone(),
            move || match exit_mode.as_str() {
                "healthy" => std::process::exit(0),
                "teardown-stalled" => exit_flag.store(true, Ordering::SeqCst),
                "exit-hook-running" => {
                    thread::sleep(Duration::from_millis(1200));
                    std::process::exit(0);
                }
                _ => {}
            },
            move || teardown_began.load(Ordering::SeqCst),
        )
        .unwrap();
        let _sidecar = spawn_zfb_dev(&dir.join("fake-zfb"), &dir, 1, &log).unwrap();
        let _lock = (mode == "lock-held").then(|| SIDECAR_OWNERSHIP_TRANSITION.lock().unwrap());
        std::fs::write(dir.join("ready"), "ready\n").unwrap();
        thread::sleep(Duration::from_secs(30));
        panic!("the helper outlived its test");
    }

    #[cfg(unix)]
    fn describe_process_group(process_group_id: i32) -> String {
        let output = Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,pgid=,stat=,etime=,command="])
            .output()
            .unwrap();
        let wanted = process_group_id.to_string();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| line.split_whitespace().nth(2) == Some(wanted.as_str()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[cfg(unix)]
    struct TerminationRun {
        code: Option<i32>,
        elapsed: Duration,
        log: String,
        got_term: bool,
    }

    /// The fork-heavy KILL test starves the timed runs on a small CI runner, so
    /// these tests take turns.
    #[cfg(unix)]
    static PROCESS_STOP_TESTS: Mutex<()> = Mutex::new(());

    #[cfg(unix)]
    fn run_termination(mode: &str, script: &str, signals: &[i32]) -> TerminationRun {
        let _turn = PROCESS_STOP_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        struct Cleanup {
            helper: Child,
            pgid: Option<i32>,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = self.helper.kill();
                let _ = self.helper.wait();
                if let Some(pgid) = self.pgid.filter(|pgid| process_group_exists(*pgid)) {
                    // SAFETY: the group this test's own helper created.
                    unsafe { libc::kill(-pgid, libc::SIGKILL) };
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        write_fake_zfb(dir.path(), script);
        let helper = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::termination_helper_process"])
            .env(TERMINATION_MODE_ENV, mode)
            .env(TERMINATION_DIR_ENV, dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut run = Cleanup { helper, pgid: None };
        let pgid: i32 = wait_for_file(&dir.path().join("pgid"))
            .trim()
            .parse()
            .unwrap();
        run.pgid = Some(pgid);
        if !signals.is_empty() {
            wait_for_file(&dir.path().join("ready"));
        }

        let started = Instant::now();
        for (index, signal) in signals.iter().enumerate() {
            if index > 0 {
                thread::sleep(Duration::from_millis(200));
            }
            // SAFETY: the target is this test's own unreaped direct child.
            assert_eq!(
                unsafe { libc::kill(run.helper.id() as i32, *signal) },
                0,
                "signal the helper"
            );
        }
        let status = loop {
            if let Some(status) = run.helper.try_wait().unwrap() {
                break status;
            }
            assert!(
                started.elapsed() < TERMINATION_BOUND,
                "{mode}: the host outlived the bound; group {pgid}:\n{}\nhost log:\n{}",
                describe_process_group(pgid),
                std::fs::read_to_string(dir.path().join("host.log")).unwrap_or_default()
            );
            thread::sleep(Duration::from_millis(10));
        };
        while process_group_exists(pgid) {
            assert!(
                started.elapsed() < TERMINATION_BOUND,
                "{mode}: sidecar group {pgid} outlived the bound:\n{}",
                describe_process_group(pgid)
            );
            thread::sleep(Duration::from_millis(10));
        }
        let elapsed = started.elapsed();
        let log = std::fs::read_to_string(dir.path().join("host.log")).unwrap();
        println!(
            "{mode} {signals:?}: {} ms, {status}\n{log}",
            elapsed.as_millis()
        );
        TerminationRun {
            code: status.code(),
            elapsed,
            log,
            got_term: dir.path().join("got-term").exists(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn termination_of_a_responsive_app_takes_the_normal_path() {
        for signal in TERMINATION_SIGNALS {
            let run = run_termination("healthy", COOPERATIVE_SIDECAR, &[signal]);
            assert_eq!(run.code, Some(0));
            assert!(run.log.contains("requesting normal exit"));
            assert!(!run.log.contains("forced exit"));
            assert!(
                run.got_term,
                "the sidecar must keep a default, unblocked SIGTERM"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn termination_is_forced_when_the_main_loop_is_stalled() {
        for signal in TERMINATION_SIGNALS {
            let run = run_termination("main-loop-stalled", STUBBORN_SIDECAR, &[signal]);
            assert_eq!(run.code, Some(128 + signal));
            assert!(run.elapsed >= TEARDOWN_START_DEADLINE);
            assert!(run
                .log
                .contains("teardown did not begin; ownership lock taken"));
            assert!(run.log.contains(" stopped)"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn termination_is_forced_when_teardown_stalls_after_it_began() {
        let run = run_termination(
            "teardown-stalled",
            STUBBORN_SIDECAR,
            &[libc::SIGTERM, libc::SIGINT],
        );
        assert_eq!(run.code, Some(128 + libc::SIGTERM));
        assert!(run.elapsed >= TEARDOWN_FINISH_DEADLINE);
        assert!(run
            .log
            .contains("teardown did not finish; ownership lock taken"));
        assert!(run.log.contains(" stopped)"));
    }

    #[cfg(unix)]
    #[test]
    fn termination_between_spawn_and_claim_leaves_no_child() {
        let run = run_termination("claim-window", STUBBORN_SIDECAR, &[]);
        assert_eq!(run.code, Some(128 + libc::SIGTERM));
        assert!(run.log.contains("ownership lock taken; group"));
        assert!(run.log.contains(" stopped)"));
    }

    #[cfg(unix)]
    #[test]
    fn termination_is_forced_when_the_ownership_lock_is_unavailable() {
        let run = run_termination("lock-held", STUBBORN_SIDECAR, &[libc::SIGTERM]);
        assert_eq!(run.code, Some(128 + libc::SIGTERM));
        assert!(run.log.contains("ownership lock timed out; group"));
        assert!(run.log.contains(" stopped)"));
    }

    /// The hook holds the lock and has already marked the slot, so the forced
    /// path must still learn which group to stop. Either path may finish first.
    #[cfg(unix)]
    #[test]
    fn termination_during_the_exit_hook_leaves_no_child() {
        run_termination("exit-hook-running", STUBBORN_SIDECAR, &[libc::SIGTERM]);
    }

    /// A group whose leader is forking when this returns, at a different point
    /// for each attempt.
    #[cfg(unix)]
    fn spawn_forking_group(attempt: u64) -> (Child, i32) {
        use std::os::unix::process::CommandExt;

        let child = Command::new("/bin/sh")
            .args([
                "-c",
                "n=0; while [ $n -lt 60 ]; do sleep 30 & n=$((n+1)); done; wait",
            ])
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let pgid = i32::try_from(child.id()).unwrap();
        thread::sleep(Duration::from_micros(20_000 + attempt * 500));
        (child, pgid)
    }

    /// A starved machine can take over 1 s to finish a killed process. A member
    /// that KILL missed would keep running its 30 s sleep, so the group must be
    /// gone well before that, with no further signal.
    #[cfg(unix)]
    fn assert_no_member_was_missed(attempt: u64, pgid: i32) {
        let returned = Instant::now();
        while process_group_exists(pgid) {
            if returned.elapsed() >= Duration::from_secs(10) {
                let survivors = describe_process_group(pgid);
                // SAFETY: the group this test created, still allocated.
                unsafe { libc::kill(-pgid, libc::SIGKILL) };
                panic!("attempt {attempt}: KILL missed a member of {pgid}:\n{survivors}");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn group_kill_reaches_members_forked_while_it_is_sent() {
        let _turn = PROCESS_STOP_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for attempt in 0..60 {
            let (mut child, pgid) = spawn_forking_group(attempt);
            if attempt % 2 == 0 {
                stop_process_group_at_exit(pgid, false);
            } else {
                kill_owned_process_group(&mut child, pgid, "");
            }
            // Already reaped by the call above; this only settles the handle.
            let _ = child.wait();
            assert_no_member_was_missed(attempt, pgid);
        }
    }

    /// A zero budget stands in for a starved caller whose first wait used it up.
    #[cfg(unix)]
    #[test]
    fn group_kill_is_repeated_even_when_the_first_wait_spends_the_budget() {
        let _turn = PROCESS_STOP_TESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for attempt in 0..20 {
            let (mut child, pgid) = spawn_forking_group(attempt);
            repeat_group_kill(
                Duration::ZERO,
                || {
                    if process_group_exists(pgid) {
                        // SAFETY: the group this test created, still allocated.
                        unsafe { libc::kill(-pgid, libc::SIGKILL) };
                    }
                },
                || wait_process_group_gone_at_exit(pgid, Duration::from_millis(25)),
            );
            let _ = child.wait();
            assert_no_member_was_missed(attempt, pgid);
        }
    }

    #[cfg(unix)]
    static TERMINATION_STATICS: Mutex<()> = Mutex::new(());

    #[cfg(unix)]
    #[test]
    fn termination_handler_never_blocks_and_preserves_errno() {
        use std::os::fd::AsRawFd;
        let _statics = TERMINATION_STATICS.lock().unwrap();
        let (_reader, writer) = termination_pipe().unwrap();
        TERMINATION_WRITE_FD.store(writer.as_raw_fd(), Ordering::SeqCst);
        // SAFETY: this thread's errno.
        unsafe { *errno_location() = libc::EDOM };
        // More than any pipe buffer holds, so later writes fail with EAGAIN.
        for _ in 0..200_000 {
            note_termination_signal(libc::SIGTERM);
        }
        // SAFETY: as above.
        let errno = unsafe { *errno_location() };
        TERMINATION_WRITE_FD.store(-1, Ordering::SeqCst);
        assert_eq!(errno, libc::EDOM);
    }

    #[cfg(unix)]
    #[test]
    fn termination_router_rolls_back_a_partial_installation() {
        let _statics = TERMINATION_STATICS.lock().unwrap();
        let held_by_watcher = Arc::new(());
        let captured = held_by_watcher.clone();
        // SIGKILL cannot be caught, so the second installation step fails.
        let error = install_termination_signal_router(
            &[libc::SIGUSR2, libc::SIGKILL],
            String::new(),
            move || drop(captured),
            || false,
        )
        .unwrap_err();
        assert!(error.contains("signal 9"), "{error}");
        assert_eq!(TERMINATION_WRITE_FD.load(Ordering::SeqCst), -1);
        // SAFETY: a null new action only queries the current one.
        let current = unsafe {
            let mut current: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGUSR2, std::ptr::null(), &mut current);
            current.sa_sigaction
        };
        assert_eq!(current, libc::SIG_DFL);
        let start = Instant::now();
        while Arc::strong_count(&held_by_watcher) > 1 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "the watcher must see the closed pipe and end"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    #[test]
    fn termination_pipe_is_not_inherited_by_the_sidecar() {
        use std::os::fd::AsRawFd;
        let (reader, writer) = termination_pipe().unwrap();
        let fds = [reader.as_raw_fd(), writer.as_raw_fd()];
        let inherited = |label: &str| {
            let dir = tempfile::tempdir().unwrap();
            let bin = write_fake_zfb(
                dir.path(),
                &format!(
                    "#!/bin/sh
for fd in {} {}; do [ -p /dev/fd/$fd ] && echo $fd >> seen; done
echo done >> seen
",
                    fds[0], fds[1]
                ),
            );
            let log = dir.path().join("host.log").to_string_lossy().into_owned();
            let mut sidecar = spawn_zfb_dev(&bin, dir.path(), 1, &log).expect(label);
            let start = Instant::now();
            let seen = loop {
                let seen = std::fs::read_to_string(dir.path().join("seen")).unwrap_or_default();
                if seen.ends_with("done\n") {
                    break seen;
                }
                assert!(start.elapsed() < Duration::from_secs(20), "{label}");
                thread::sleep(Duration::from_millis(10));
            };
            kill_sidecar(&mut sidecar, &log);
            seen
        };
        assert_eq!(inherited("close-on-exec"), "done\n");

        for fd in fds {
            // SAFETY: both descriptors are open and owned by this test.
            assert_eq!(unsafe { libc::fcntl(fd, libc::F_SETFD, 0) }, 0);
        }
        assert_eq!(
            inherited("control"),
            format!("{}\n{}\ndone\n", fds[0], fds[1]),
            "the probe must detect descriptors that are inherited"
        );
    }

    /// `Option::take()` on the shared sidecar state yields the value exactly
    /// once; a second take is `None`. This is the take-once idempotency that
    /// makes `teardown` safe to call from whichever exit event fires first
    /// (Destroyed / ExitRequested / Exit) — the first wins, later calls no-op.
    #[test]
    fn shared_sidecar_take_is_once() {
        let slot: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(Some(7)));
        let first = slot.lock().unwrap().take();
        let second = slot.lock().unwrap().take();
        assert_eq!(first, Some(7), "first take yields the value");
        assert_eq!(second, None, "second take is a no-op");
    }

    #[cfg(unix)]
    #[test]
    fn owned_process_group_teardown_reaps_the_group() {
        use std::os::unix::process::CommandExt;

        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 30 & wait"]).process_group(0);
        let child = command.spawn().expect("spawn owned process group");
        let pgid = i32::try_from(child.id()).unwrap();
        let mut sidecar = Sidecar {
            child,
            process_group_id: pgid,
        };
        kill_sidecar(&mut sidecar, "");
        // SAFETY: signal 0 only checks existence; the negative id addresses
        // precisely the process group created above.
        let rc = unsafe { libc::kill(-pgid, 0) };
        assert_eq!(rc, -1, "the app-owned process group must be gone");
        assert_eq!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::ESRCH)
        );
    }

    #[cfg(unix)]
    #[test]
    fn owned_process_group_teardown_escalates_and_waits_for_stubborn_members() {
        use std::os::unix::process::CommandExt;

        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", "trap '' TERM HUP; while :; do sleep 1; done"])
            .process_group(0);
        let child = command.spawn().expect("spawn stubborn owned process group");
        let pgid = i32::try_from(child.id()).unwrap();
        let mut sidecar = Sidecar {
            child,
            process_group_id: pgid,
        };
        thread::sleep(Duration::from_millis(100));
        assert!(process_group_exists(pgid));
        kill_sidecar(&mut sidecar, "");
        assert!(
            !process_group_exists(pgid),
            "the exact app-owned process group must be absent before teardown returns"
        );
    }

    #[cfg(unix)]
    #[test]
    fn process_exit_hook_reaps_owned_group_without_a_run_event() {
        use std::os::unix::process::CommandExt;

        const HELPER_ENV: &str = "CCRESDOC_TEST_PROCESS_EXIT_HELPER";
        const PGID_FILE_ENV: &str = "CCRESDOC_TEST_PROCESS_EXIT_PGID_FILE";
        if std::env::var_os(HELPER_ENV).is_some() {
            register_sidecar_process_exit_hook().unwrap();
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "sleep 30 & wait"]).process_group(0);
            let child = command.spawn().expect("spawn exit-hook sidecar group");
            let pgid = i32::try_from(child.id()).unwrap();
            claim_owned_process_group(pgid).unwrap();
            std::fs::write(std::env::var_os(PGID_FILE_ENV).unwrap(), pgid.to_string()).unwrap();
            std::process::exit(0);
        }

        let pgid_file =
            std::env::temp_dir().join(format!("ccresdoc-process-exit-pgid-{}", std::process::id()));
        let _ = std::fs::remove_file(&pgid_file);
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::process_exit_hook_reaps_owned_group_without_a_run_event",
                "--nocapture",
            ])
            .env(HELPER_ENV, "1")
            .env(PGID_FILE_ENV, &pgid_file)
            .output()
            .expect("run process-exit hook helper");
        assert!(
            output.status.success(),
            "helper failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let pgid = std::fs::read_to_string(&pgid_file)
            .unwrap()
            .parse::<i32>()
            .unwrap();
        let _ = std::fs::remove_file(&pgid_file);
        assert!(
            !process_group_exists(pgid),
            "the process-exit hook must remove the exact owned group"
        );
    }

    #[test]
    fn loading_page_wires_launch_error_and_retry_launch() {
        let html_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("frontend")
            .join("index.html");
        let html = std::fs::read_to_string(&html_path).expect("Failed to read frontend/index.html");
        let adapter = std::fs::read_to_string(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("frontend")
                .join("settings-backend.mjs"),
        )
        .expect("Failed to read settings backend adapter");
        assert!(
            html.contains("\"launch-error\""),
            "frontend/index.html should listen for the launch-error event"
        );
        assert!(
            adapter.contains("\"retry_launch\""),
            "the centralized adapter should invoke retry_launch"
        );
        assert!(
            html.contains("openSettings") && html.matches("Settings…").count() >= 2,
            "loading and error states should expose the Settings recovery action"
        );
        assert!(
            html.contains("settings-backend.mjs"),
            "bundled pages must use the centralized backend adapter"
        );
    }

    #[test]
    fn settings_menu_contract_is_native_and_stable() {
        assert_eq!(settings_window::SETTINGS_MENU_ID, "open_settings");
        assert_eq!(settings_window::SETTINGS_ACCELERATOR, "CmdOrCtrl+,");
    }

    #[test]
    fn every_custom_command_has_generated_acl_and_per_window_grants() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let build = std::fs::read_to_string(root.join("build.rs")).unwrap();
        let main: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("capabilities/default.json")).unwrap(),
        )
        .unwrap();
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("capabilities/settings.json")).unwrap(),
        )
        .unwrap();
        let commands = [
            "get_browser_bootstrap",
            "update_browser_navigation_state",
            "set_shortcut_capture_active",
            "open_current_page_in_default_browser",
            "reload_documentation",
            "retry_launch",
            "open_settings_window",
            "get_settings_snapshot",
            "update_appearance",
            "preview_appearance",
            "clear_appearance_preview",
            "validate_settings_draft",
            "save_and_apply_settings",
            "rebase_stale_settings",
            "replace_malformed_settings",
            "pick_source_directory",
            "open_config_file",
            "reveal_config_file",
        ];
        for command in commands {
            assert!(
                build.contains(&format!("\"{command}\"")),
                "missing {command}"
            );
            let permission = std::fs::read_to_string(
                root.join("permissions")
                    .join("autogenerated")
                    .join(format!("{command}.toml")),
            )
            .unwrap_or_else(|_| panic!("generated permission missing for {command}"));
            let dashed = command.replace('_', "-");
            assert!(permission.contains(&format!("allow-{dashed}")));
            assert!(permission.contains(&format!("deny-{dashed}")));
            assert!(permission.contains(&format!("commands.allow = [\"{command}\"]")));
        }
        assert!(build.contains("AppManifest::new().commands(COMMANDS)"));

        assert_eq!(main["windows"], serde_json::json!(["main"]));
        assert_eq!(settings["windows"], serde_json::json!(["settings"]));
        let main_permissions = main["permissions"].as_array().unwrap();
        let settings_permissions = settings["permissions"].as_array().unwrap();
        assert!(main_permissions.contains(&serde_json::json!("allow-open-settings-window")));
        assert!(main_permissions.contains(&serde_json::json!("allow-retry-launch")));
        assert!(main_permissions.contains(&serde_json::json!("allow-update-appearance")));
        for browser_permission in [
            "allow-get-browser-bootstrap",
            "allow-update-browser-navigation-state",
            "allow-open-current-page-in-default-browser",
            "allow-reload-documentation",
        ] {
            assert!(main_permissions.contains(&serde_json::json!(browser_permission)));
            assert!(!settings_permissions.contains(&serde_json::json!(browser_permission)));
        }
        assert!(!main_permissions.contains(&serde_json::json!("allow-set-shortcut-capture-active")));
        assert!(
            settings_permissions.contains(&serde_json::json!("allow-set-shortcut-capture-active"))
        );
        for privileged in [
            "allow-get-settings-snapshot",
            "allow-preview-appearance",
            "allow-clear-appearance-preview",
            "allow-save-and-apply-settings",
            "allow-rebase-stale-settings",
            "allow-replace-malformed-settings",
            "allow-pick-source-directory",
            "allow-open-config-file",
            "allow-reveal-config-file",
        ] {
            assert!(!main_permissions.contains(&serde_json::json!(privileged)));
            assert!(settings_permissions.contains(&serde_json::json!(privileged)));
        }
        assert!(!settings_permissions.contains(&serde_json::json!("allow-update-appearance")));
        assert!(settings_permissions.contains(&serde_json::json!("core:event:allow-listen")));
        assert!(settings_permissions.contains(&serde_json::json!("core:event:allow-unlisten")));
        assert!(main_permissions.contains(&serde_json::json!("core:event:allow-listen")));
        assert!(main_permissions.contains(&serde_json::json!("core:event:allow-unlisten")));
        assert!(!main_permissions.contains(&serde_json::json!("core:default")));
        assert!(!settings_permissions.contains(&serde_json::json!("core:event:default")));
        assert!(!settings_permissions.contains(&serde_json::json!("core:event:allow-emit")));
        assert!(!main_permissions.contains(&serde_json::json!("core:event:default")));
        assert!(!main_permissions.contains(&serde_json::json!("core:event:allow-emit")));
        assert!(!settings.to_string().contains('*'));
        assert!(!settings.to_string().to_ascii_lowercase().contains("test"));
    }

    #[test]
    fn production_manifests_exclude_settings_test_identity_drivers_and_fixtures() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let mut files = vec![
            root.join("tauri.conf.json"),
            root.join("capabilities/default.json"),
            root.join("capabilities/settings.json"),
            root.join("build.rs"),
        ];
        files.extend(
            std::fs::read_dir(root.join("permissions/autogenerated"))
                .unwrap()
                .map(|entry| entry.unwrap().path()),
        );
        for file in files {
            let source = std::fs::read_to_string(&file).unwrap();
            for forbidden in [
                "test-bundle",
                "ccresdoc.settings-test",
                "CCRESDOC_TEST",
                "settings-test",
                "test-macos-settings",
                "test-driver",
                "native-driver",
                "computer-use",
                "fixture-claude",
                "/tmp/ccresdoc-settings-smoke",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "test-only marker {forbidden:?} leaked into {}",
                    file.display()
                );
            }
        }
        let conf = read_tauri_conf();
        assert_eq!(conf["identifier"], "com.takazudo.ccresdoc");
        assert_eq!(conf["app"]["windows"], serde_json::json!([]));
    }

    #[test]
    fn csp_and_remote_capability_are_dynamic_loopback_only() {
        let conf = read_tauri_conf();
        let csp = conf["app"]["security"]["csp"]
            .as_str()
            .expect("CSP must be non-null");
        assert!(csp.contains("http://localhost:*"));
        assert!(csp.contains("http://127.0.0.1:*"));
        assert!(csp.contains("ws://localhost:*"));
        assert!(!csp.contains("0.0.0.0") && !csp.contains("*://"));

        let capability: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("capabilities/default.json"),
            )
            .unwrap(),
        )
        .unwrap();
        for pattern in capability["remote"]["urls"].as_array().unwrap() {
            let pattern = pattern.as_str().unwrap();
            assert!(
                pattern.starts_with("http://localhost:")
                    || pattern.starts_with("http://127.0.0.1:")
            );
        }
    }

    #[test]
    fn bundled_settings_shell_has_loading_and_fatal_states() {
        let frontend = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("frontend");
        let html = std::fs::read_to_string(frontend.join("settings.html")).unwrap();
        let css = std::fs::read_to_string(frontend.join("settings.css")).unwrap();
        assert!(html.contains("settings-loading") && html.contains("settings-fatal"));
        assert!(html.contains("role=\"alert\"") && html.contains("aria-live=\"polite\""));
        assert!(css.contains("button:focus-visible"));
        assert!(css.contains("@media (hover: hover)"));

        let index = std::fs::read_to_string(frontend.join("index.html")).unwrap();
        let shell = std::fs::read_to_string(frontend.join("settings-shell.mjs")).unwrap();
        let adapter = std::fs::read_to_string(frontend.join("settings-backend.mjs")).unwrap();
        assert!(!index.contains("core.invoke") && !shell.contains("core.invoke"));
        assert_eq!(adapter.matches("invoke(command, args)").count(), 1);
    }
}
