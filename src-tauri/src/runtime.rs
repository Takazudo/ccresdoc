//! Runtime policy for the generated-docs source and app-owned local server.
//!
//! This module is deliberately independent of Tauri.  It owns the small,
//! security-sensitive decisions (port allocation, origin checks, readiness,
//! supersession and authored-vs-active state) while `main` supplies the actual
//! generator, watcher and child process.

use crate::settings::{
    ApplyImpact, ContentRevision, EffectiveSettings, SaveError, SettingsDraft, SettingsSnapshot,
    SettingsStore,
};
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, TagToken, Token, TokenSink, TokenSinkResult, Tokenizer,
    TokenizerOpts,
};
use html5ever::{local_name, ns};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use thiserror::Error;

pub const DOCS_PATH: &str = "/docs/";
pub const SHELL_MARKER: &str = "CCResDoc";
pub const CLAUDE_PATH: &str = "/docs/claude/";
pub const CODEX_PATH: &str = "/docs/codex/";
pub const MAX_BIND_ATTEMPTS: usize = 4;
/// A generated docs shell normally has one islands entry. Keep readiness
/// bounded even if a broken response contains a pathological number of
/// module scripts; an over-cap response remains stale until the next poll.
pub const MAX_MODULE_SCRIPT_PROBES: usize = 16;
const MAX_STATUS_LINE_BYTES: usize = 8 * 1024;

pub const CLAUDE_NAMESPACES: &[&str] = &[
    "claude",
    "claude-md",
    "claude-commands",
    "claude-skills",
    "claude-agents",
];
pub const CODEX_NAMESPACES: &[&str] = &[
    "codex",
    "codex-agents-md",
    "codex-config",
    "codex-agents",
    "codex-hooks",
    "codex-rules",
    "codex-skills",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceSelection {
    pub claude: bool,
    pub codex: bool,
}

impl ResourceSelection {
    pub fn from_effective(settings: &EffectiveSettings) -> Self {
        Self {
            claude: settings.claude_resources,
            codex: settings.codex_resources,
        }
    }

    pub fn detail_namespaces(self) -> impl Iterator<Item = &'static str> {
        CLAUDE_NAMESPACES[1..]
            .iter()
            .copied()
            .filter(move |_| self.claude)
            .chain(
                CODEX_NAMESPACES[1..]
                    .iter()
                    .copied()
                    .filter(move |_| self.codex),
            )
    }

    pub fn watcher_count(self) -> usize {
        usize::from(self.claude) + usize::from(self.codex)
    }
}

/// Sentinel written last into a copied writable workspace.
pub const WORKSPACE_READY_FILE: &str = ".ccresdoc-workspace-ready";

pub fn transition_marker(generation: u64) -> std::io::Result<String> {
    let mut random = [0_u8; 24];
    fill_random(&mut random)?;
    let random = random
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!("ccresdoc-generation-{generation}-{random}"))
}

#[cfg(unix)]
fn fill_random(bytes: &mut [u8]) -> std::io::Result<()> {
    std::fs::File::open("/dev/urandom")?.read_exact(bytes)
}

#[cfg(windows)]
fn fill_random(bytes: &mut [u8]) -> std::io::Result<()> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(
            algorithm: *mut std::ffi::c_void,
            buffer: *mut u8,
            length: u32,
            flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let length = u32::try_from(bytes.len())
        .map_err(|_| std::io::Error::other("random marker buffer is too large"))?;
    // SAFETY: a valid writable buffer and its exact length are passed to the
    // Windows system-preferred CSPRNG; a null algorithm handle is required by
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            length,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "BCryptGenRandom failed with NTSTATUS {status:#x}"
        )))
    }
}

pub fn overview_mdx(kind: &str, enabled: bool, categories: &[&str], marker: &str) -> String {
    let title = if kind == "claude" {
        "Claude Resources"
    } else {
        "Codex Resources"
    };
    let position = if kind == "claude" { 899 } else { 904 };
    let state = if enabled { "enabled" } else { "disabled" };
    let cards = if enabled && !categories.is_empty() {
        format!(
            "\n<CategoryNav categories={{{}}} />\n",
            serde_json::to_string(categories).expect("static category names serialize")
        )
    } else {
        String::new()
    };
    format!(
        "---\ntitle: {title}\ndescription: {title} are {state}.\nsidebar_position: {position}\n---\n\n<div data-ccresdoc-resource=\"{kind}\" data-ccresdoc-state=\"{state}\" data-ccresdoc-generation=\"{marker}\">\n\n{title} are **{state}** in CCResDoc settings.\n{cards}\n</div>\n"
    )
}

#[derive(Debug)]
pub struct ManagedTreeJournal {
    docs_dir: PathBuf,
    backup_dir: PathBuf,
    promoted: Vec<&'static str>,
    backed_up: Vec<&'static str>,
}

impl ManagedTreeJournal {
    pub fn promote(
        docs_dir: &Path,
        candidate_dir: &Path,
        backup_dir: &Path,
    ) -> std::io::Result<Self> {
        std::fs::create_dir_all(docs_dir)?;
        remove_exact(backup_dir)?;
        std::fs::create_dir_all(backup_dir)?;
        let mut journal = Self {
            docs_dir: docs_dir.to_path_buf(),
            backup_dir: backup_dir.to_path_buf(),
            promoted: Vec::new(),
            backed_up: Vec::new(),
        };
        let result = (|| {
            for name in CLAUDE_NAMESPACES.iter().chain(CODEX_NAMESPACES) {
                let live = docs_dir.join(name);
                if live.exists() {
                    std::fs::rename(&live, backup_dir.join(name))?;
                    journal.backed_up.push(name);
                }
                let candidate = candidate_dir.join(name);
                if candidate.exists() {
                    std::fs::rename(&candidate, &live)?;
                    journal.promoted.push(name);
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            let rollback = journal.rollback();
            return Err(rollback.err().unwrap_or(error));
        }
        Ok(journal)
    }

    pub fn rollback(mut self) -> std::io::Result<()> {
        let mut first_error = None;
        for name in self.promoted.drain(..).rev() {
            if let Err(error) = remove_exact(&self.docs_dir.join(name)) {
                first_error.get_or_insert(error);
            }
        }
        for name in self.backed_up.drain(..).rev() {
            if let Err(error) =
                std::fs::rename(self.backup_dir.join(name), self.docs_dir.join(name))
            {
                first_error.get_or_insert(error);
            }
        }
        if first_error.is_none() {
            if let Err(error) = remove_exact(&self.backup_dir) {
                first_error.get_or_insert(error);
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    pub fn commit(self) -> std::io::Result<()> {
        remove_exact(&self.backup_dir)
    }
}

pub fn remove_exact(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            std::fs::remove_dir_all(path)
        }
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Persisted ownership for generated source mounts in the writable workspace.
/// It is never copied into a document route or search payload.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SourceOwnershipManifest {
    version: u32,
    mounts: BTreeMap<String, OwnedMount>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OwnedMount {
    source_id: String,
    files: BTreeMap<String, String>,
}

#[derive(Debug)]
pub struct ManagedSourceJournal {
    docs_dir: PathBuf,
    backup_dir: PathBuf,
    manifest_path: PathBuf,
    manifest_before: Option<Vec<u8>>,
    promoted: Vec<String>,
    backed_up: Vec<String>,
    file_changes: Vec<FileChange>,
}

/// One reversible file-level step inside a mount that keeps its source ID.
#[derive(Debug)]
enum FileChange {
    /// A new file; rollback deletes it.
    Created(PathBuf),
    /// Rewritten in place; rollback writes the backed-up bytes back in place.
    Rewritten { live: PathBuf, backup: PathBuf },
    /// Moved to the backup; rollback moves it back.
    Removed { live: PathBuf, backup: PathBuf },
    /// A new directory renamed in with all its files; rollback deletes it.
    InstalledDir { live: PathBuf, files: Vec<PathBuf> },
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct PromotionSummary {
    pub created_files: Vec<String>,
    pub rewritten_files: Vec<String>,
    pub removed_files: Vec<String>,
    pub replaced_mounts: Vec<String>,
    pub retired_mounts: Vec<String>,
}

/// Kept-mount changes, applied by path so the dev server observes in-place
/// edits of known documents (eligible for its content-only refresh) rather
/// than a whole-directory replacement.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MountDelta {
    pub created: Vec<String>,
    pub rewritten: Vec<String>,
    pub removed: Vec<String>,
}

impl MountDelta {
    fn between(previous: &BTreeMap<String, String>, next: &BTreeMap<String, String>) -> Self {
        let mut delta = Self::default();
        for (path, hash) in next {
            match previous.get(path) {
                None => delta.created.push(path.clone()),
                Some(old) if old != hash => delta.rewritten.push(path.clone()),
                Some(_) => {}
            }
        }
        for path in previous.keys() {
            if !next.contains_key(path) {
                delta.removed.push(path.clone());
            }
        }
        delta
    }
}

fn owned_relative_path(base: &Path, relative: &str) -> std::io::Result<PathBuf> {
    let mut path = base.to_path_buf();
    for part in relative.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsafe owned file path",
            ));
        }
        path.push(part);
    }
    Ok(path)
}

fn rewrite_in_place(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // Truncate the existing inode instead of replacing it: watchers report a
    // modification of a known document, not a delete plus create.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn topmost_missing_dir(root: &Path, file: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut topmost = None;
    let mut at = file.parent();
    while let Some(dir) = at.filter(|dir| *dir != root) {
        match std::fs::symlink_metadata(dir) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                topmost = Some(dir.to_path_buf());
            }
            Err(error) => return Err(error),
        }
        at = dir.parent();
    }
    Ok(topmost)
}

fn write_new_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn rename_to_absent(from: &Path, to: &Path) -> std::io::Result<()> {
    // rename(2) silently replaces an empty directory.
    match std::fs::symlink_metadata(to) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => std::fs::rename(from, to),
        Err(error) => Err(error),
        Ok(_) => Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "new document directory already exists",
        )),
    }
}

fn prune_empty_parents(root: &Path, file: &Path) {
    let mut at = file.parent();
    while let Some(dir) = at {
        if dir == root || std::fs::remove_dir(dir).is_err() {
            break;
        }
        at = dir.parent();
    }
}

/// Inside the backup directory; the leading dot keeps it apart from mount names.
const STAGED_DIRS: &str = ".staged";

const LEGACY_GENERATED_NAMESPACES: &[&str] = &[
    "claude",
    "claude-md",
    "claude-commands",
    "claude-skills",
    "claude-agents",
    "codex",
    "codex-agents-md",
    "codex-config",
    "codex-agents",
    "codex-hooks",
    "codex-rules",
    "codex-skills",
];

impl ManagedSourceJournal {
    /// Atomically replace only source-ID-owned mounts. Existing owned bytes
    /// must match their recorded hashes, including absence of extra files.
    /// A new mount colliding with any unrelated path is rejected.
    pub fn promote(
        docs_dir: &Path,
        candidate_dir: &Path,
        backup_dir: &Path,
        manifest_path: &Path,
        sources: &BTreeMap<String, String>, // source ID -> mount
    ) -> std::io::Result<Self> {
        if std::fs::symlink_metadata(manifest_path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "source manifest symlink is forbidden",
            ));
        }
        let manifest_before = match std::fs::read(manifest_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        let previous = match &manifest_before {
            Some(bytes) => serde_json::from_slice::<SourceOwnershipManifest>(bytes)
                .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?,
            None => SourceOwnershipManifest::default(),
        };
        if previous.version != 0 && previous.version != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unsupported source ownership manifest",
            ));
        }
        let mut legacy = Vec::new();
        if manifest_before.is_none() {
            for name in LEGACY_GENERATED_NAMESPACES {
                let path = docs_dir.join(name);
                if path.exists() {
                    if !is_legacy_generated_tree(&path, name)? {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::AlreadyExists,
                            format!(
                                "legacy namespace '{name}' contains unrecognized or edited files"
                            ),
                        ));
                    }
                    legacy.push((*name).to_owned());
                }
            }
        }
        let mut next = SourceOwnershipManifest {
            version: 1,
            mounts: BTreeMap::new(),
        };
        let mut names = BTreeSet::new();
        for (source_id, mount) in sources {
            if !safe_mount_name(mount) || !names.insert(mount.clone()) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "invalid or duplicate source mount",
                ));
            }
            let path = candidate_dir.join(mount);
            let files = digest_tree(&path)?;
            next.mounts.insert(
                mount.clone(),
                OwnedMount {
                    source_id: source_id.clone(),
                    files,
                },
            );
        }
        for (mount, owned) in &previous.mounts {
            if !safe_mount_name(mount) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "unsafe recorded mount",
                ));
            }
            let live = docs_dir.join(mount);
            let current = digest_tree(&live)?;
            if current != owned.files {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("generated mount '{mount}' was edited outside CCResDoc"),
                ));
            }
        }
        for mount in next.mounts.keys() {
            if !previous.mounts.contains_key(mount)
                && !legacy.contains(mount)
                && docs_dir.join(mount).exists()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("mount '{mount}' collides with an unrelated document"),
                ));
            }
        }
        std::fs::create_dir_all(docs_dir)?;
        remove_exact(backup_dir)?;
        std::fs::create_dir_all(backup_dir)?;
        let mut journal = Self {
            docs_dir: docs_dir.to_path_buf(),
            backup_dir: backup_dir.to_path_buf(),
            manifest_path: manifest_path.to_path_buf(),
            manifest_before,
            promoted: Vec::new(),
            backed_up: Vec::new(),
            file_changes: Vec::new(),
        };
        // A mount that keeps its source ID is updated file by file; a new,
        // dropped or re-owned mount is replaced as a whole directory.
        let kept = |mount: &String| {
            matches!(
                (previous.mounts.get(mount), next.mounts.get(mount)),
                (Some(old), Some(new)) if old.source_id == new.source_id
            )
        };
        let transition = (|| {
            for name in &legacy {
                std::fs::rename(docs_dir.join(name), backup_dir.join(name))?;
                journal.backed_up.push(name.clone());
            }
            for mount in previous.mounts.keys().filter(|mount| !kept(mount)) {
                std::fs::rename(docs_dir.join(mount), backup_dir.join(mount))?;
                journal.backed_up.push(mount.clone());
            }
            for (mount, owned) in next.mounts.iter().filter(|(mount, _)| kept(mount)) {
                let delta = MountDelta::between(&previous.mounts[mount].files, &owned.files);
                journal.apply_delta(mount, &candidate_dir.join(mount), &delta)?;
            }
            for mount in next.mounts.keys().filter(|mount| !kept(mount)) {
                std::fs::rename(candidate_dir.join(mount), docs_dir.join(mount))?;
                journal.promoted.push(mount.clone());
            }
            write_ownership_manifest(manifest_path, &next)?;
            Ok(())
        })();
        if let Err(error) = transition {
            let rollback = journal.rollback();
            return Err(rollback.err().unwrap_or(error));
        }
        Ok(journal)
    }

    fn apply_delta(
        &mut self,
        mount: &str,
        candidate: &Path,
        delta: &MountDelta,
    ) -> std::io::Result<()> {
        let live_root = self.docs_dir.join(mount);
        let backup_root = self.backup_dir.join(mount);
        // Removals first, so a case-only rename on a case-insensitive volume
        // or a file that becomes a directory (and the reverse) never collides
        // with its own old path. Rewrites last: they carry the landing's
        // generation marker, which then advances only once the rest is in place.
        for relative in &delta.removed {
            let live = owned_relative_path(&live_root, relative)?;
            let backup = owned_relative_path(&backup_root, relative)?;
            std::fs::create_dir_all(backup.parent().expect("backup file has a parent"))?;
            std::fs::rename(&live, &backup)?;
            self.file_changes.push(FileChange::Removed {
                live: live.clone(),
                backup,
            });
            prune_empty_parents(&live_root, &live);
        }
        let mut new_dirs: BTreeMap<PathBuf, Vec<(PathBuf, PathBuf)>> = BTreeMap::new();
        for relative in &delta.created {
            let live = owned_relative_path(&live_root, relative)?;
            let source = owned_relative_path(candidate, relative)?;
            if let Some(dir) = topmost_missing_dir(&live_root, &live)? {
                new_dirs.entry(dir).or_default().push((source, live));
                continue;
            }
            let bytes = std::fs::read(source)?;
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&live)?;
            self.file_changes.push(FileChange::Created(live));
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        for (dir, files) in new_dirs {
            self.install_new_dir(dir, files)?;
        }
        for relative in &delta.rewritten {
            let live = owned_relative_path(&live_root, relative)?;
            let backup = owned_relative_path(&backup_root, relative)?;
            let bytes = std::fs::read(owned_relative_path(candidate, relative)?)?;
            std::fs::create_dir_all(backup.parent().expect("backup file has a parent"))?;
            std::fs::copy(&live, &backup)?;
            self.file_changes.push(FileChange::Rewritten {
                live: live.clone(),
                backup,
            });
            rewrite_in_place(&live, &bytes)?;
        }
        Ok(())
    }

    /// Publish a new directory and its `(candidate, live)` files in one rename.
    // Linux inotify reports a new directory before its files, so zfb can tick on it alone and miss the page.
    fn install_new_dir(
        &mut self,
        dir: PathBuf,
        files: Vec<(PathBuf, PathBuf)>,
    ) -> std::io::Result<()> {
        let staged = self
            .backup_dir
            .join(STAGED_DIRS)
            .join(self.file_changes.len().to_string());
        let mut installed = Vec::with_capacity(files.len());
        for (source, live) in files {
            let target = staged.join(live.strip_prefix(&dir).map_err(std::io::Error::other)?);
            std::fs::create_dir_all(target.parent().expect("staged file has a parent"))?;
            write_new_file(&target, &std::fs::read(source)?)?;
            installed.push(live);
        }
        rename_to_absent(&staged, &dir)?;
        self.file_changes.push(FileChange::InstalledDir {
            live: dir,
            files: installed,
        });
        Ok(())
    }

    pub fn rollback(mut self) -> std::io::Result<()> {
        let mut first = None;
        for change in self.file_changes.drain(..).rev() {
            let result = match change {
                FileChange::Created(live) => remove_exact(&live),
                FileChange::Rewritten { live, backup } => {
                    std::fs::read(&backup).and_then(|bytes| rewrite_in_place(&live, &bytes))
                }
                FileChange::Removed { live, backup } => {
                    let parent = live.parent().expect("owned file has a parent");
                    std::fs::create_dir_all(parent).and_then(|()| std::fs::rename(&backup, &live))
                }
                FileChange::InstalledDir { live, .. } => remove_exact(&live),
            };
            if let Err(error) = result {
                first.get_or_insert(error);
            }
        }
        for mount in self.promoted.drain(..).rev() {
            if let Err(error) = remove_exact(&self.docs_dir.join(mount)) {
                first.get_or_insert(error);
            }
        }
        for mount in self.backed_up.drain(..).rev() {
            if let Err(error) =
                std::fs::rename(self.backup_dir.join(&mount), self.docs_dir.join(&mount))
            {
                first.get_or_insert(error);
            }
        }
        let manifest = match &self.manifest_before {
            Some(bytes) => write_manifest_bytes(&self.manifest_path, bytes),
            None => remove_exact(&self.manifest_path),
        };
        if let Err(error) = manifest {
            first.get_or_insert(error);
        }
        if let Err(error) = remove_exact(&self.backup_dir) {
            first.get_or_insert(error);
        }
        first.map_or(Ok(()), Err)
    }

    pub fn commit(self) -> std::io::Result<()> {
        remove_exact(&self.backup_dir)
    }

    /// What this promotion changed, for publication evidence.
    pub fn summary(&self) -> PromotionSummary {
        let mut summary = PromotionSummary {
            replaced_mounts: self.promoted.clone(),
            retired_mounts: self.backed_up.clone(),
            ..PromotionSummary::default()
        };
        let relative = |path: &Path| {
            path.strip_prefix(&self.docs_dir)
                .unwrap_or(path)
                .to_string_lossy()
                .replace('\\', "/")
        };
        for change in &self.file_changes {
            match change {
                FileChange::Created(live) => summary.created_files.push(relative(live)),
                FileChange::Rewritten { live, .. } => summary.rewritten_files.push(relative(live)),
                FileChange::Removed { live, .. } => summary.removed_files.push(relative(live)),
                FileChange::InstalledDir { files, .. } => {
                    let files = files.iter().map(|live| relative(live));
                    summary.created_files.extend(files);
                }
            }
        }
        summary
    }
}

fn is_legacy_generated_tree(root: &Path, name: &str) -> std::io::Result<bool> {
    let metadata = std::fs::symlink_metadata(root)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(false);
    }
    fn visit(at: &Path, name: &str) -> std::io::Result<bool> {
        for entry in std::fs::read_dir(at)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Ok(false);
            }
            if metadata.is_dir() {
                if !visit(&path, name)? {
                    return Ok(false);
                }
                continue;
            }
            if !metadata.is_file() || path.extension().is_none_or(|ext| ext != "mdx") {
                return Ok(false);
            }
            let text = std::fs::read_to_string(&path)?;
            let is_generated = text
                .lines()
                .take(12)
                .any(|line| line.trim() == "generated: true");
            let is_old_overview = matches!(name, "claude" | "codex")
                && path.file_name().is_some_and(|file| file == "index.mdx")
                && (text.contains("data-ccresdoc-resource=")
                    || text.contains("<CategoryNav categories="));
            if !is_generated && !is_old_overview {
                return Ok(false);
            }
        }
        Ok(true)
    }
    visit(root, name)
}

fn safe_mount_name(mount: &str) -> bool {
    !mount.is_empty()
        && mount != "ccresdoc"
        && mount != "index"
        && mount != "welcome"
        && mount.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && mount
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

fn digest_tree(root: &Path) -> std::io::Result<BTreeMap<String, String>> {
    let mut files = BTreeMap::new();
    let root_metadata = std::fs::symlink_metadata(root)?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "owned mount is not a real directory",
        ));
    }
    fn visit(root: &Path, at: &Path, files: &mut BTreeMap<String, String>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(at)? {
            let entry = entry?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path)?;
            if metadata.file_type().is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "symlink inside owned mount",
                ));
            }
            if metadata.is_dir() {
                visit(root, &path, files)?;
                continue;
            }
            if !metadata.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "non-file inside owned mount",
                ));
            }
            let relative = path
                .strip_prefix(root)
                .expect("visited path under mount")
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path)?;
            files.insert(relative, format!("{:x}", Sha256::digest(bytes)));
        }
        Ok(())
    }
    visit(root, root, &mut files)?;
    Ok(files)
}

fn write_ownership_manifest(
    path: &Path,
    manifest: &SourceOwnershipManifest,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(manifest).map_err(std::io::Error::other)?;
    write_manifest_bytes(path, &bytes)
}

fn write_manifest_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "manifest has no parent")
    })?;
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(
        ".ccresdoc-source-manifest-{}.tmp",
        std::process::id()
    ));
    std::fs::write(&temporary, bytes)?;
    std::fs::rename(&temporary, path)
}

pub fn owned_source_mounts(manifest_path: &Path) -> std::io::Result<BTreeMap<String, String>> {
    let metadata = match std::fs::symlink_metadata(manifest_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error),
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "source manifest must be a regular file",
        ));
    }
    let bytes = std::fs::read(manifest_path)?;
    let manifest: SourceOwnershipManifest = serde_json::from_slice(&bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if manifest.version != 1 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "unsupported source manifest version",
        ));
    }
    let mut sources = BTreeMap::new();
    for (mount, owned) in manifest.mounts {
        if !safe_mount_name(&mount)
            || owned.source_id.is_empty()
            || sources.insert(owned.source_id, mount).is_some()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid source ownership entry",
            ));
        }
    }
    Ok(sources)
}

#[cfg(test)]
mod source_journal_tests {
    use super::*;

    #[cfg(unix)]
    fn inode(path: &Path) -> u64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).unwrap().ino()
    }

    fn write_files(root: &Path, files: &[(&str, &str)]) {
        for (relative, body) in files {
            let path = root.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        }
    }

    #[test]
    fn kept_mount_delta_classifies_created_rewritten_and_removed_files() {
        let previous = BTreeMap::from([
            ("index.mdx".into(), "a".into()),
            ("same.mdx".into(), "s".into()),
            ("gone.mdx".into(), "g".into()),
        ]);
        let next = BTreeMap::from([
            ("index.mdx".into(), "b".into()),
            ("same.mdx".into(), "s".into()),
            ("fresh/page.mdx".into(), "f".into()),
        ]);
        assert_eq!(
            MountDelta::between(&previous, &next),
            MountDelta {
                created: vec!["fresh/page.mdx".into()],
                rewritten: vec!["index.mdx".into()],
                removed: vec!["gone.mdx".into()],
            }
        );
    }

    #[test]
    fn kept_mount_promotes_case_renames_and_file_directory_swaps_then_rolls_back() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        let sources = BTreeMap::from([("source-a".into(), "notes".into())]);
        let first = root.path().join("first");
        let first_files = [
            ("notes/index.mdx", "landing 1"),
            ("notes/Readme.mdx", "old case"),
            ("notes/topic", "a file"),
            ("notes/group/page.mdx", "in a directory"),
        ];
        write_files(&first, &first_files);
        ManagedSourceJournal::promote(&docs, &first, &backup, &manifest, &sources)
            .unwrap()
            .commit()
            .unwrap();
        let before = digest_tree(&docs.join("notes")).unwrap();

        let second = root.path().join("second");
        write_files(
            &second,
            &[
                ("notes/index.mdx", "landing 2"),
                ("notes/README.mdx", "new case"),
                ("notes/topic/page.mdx", "now a directory"),
                ("notes/group", "now a file"),
            ],
        );
        let journal =
            ManagedSourceJournal::promote(&docs, &second, &backup, &manifest, &sources).unwrap();
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/README.mdx")).unwrap(),
            "new case"
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/topic/page.mdx")).unwrap(),
            "now a directory"
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/group")).unwrap(),
            "now a file"
        );
        journal.rollback().unwrap();
        assert_eq!(digest_tree(&docs.join("notes")).unwrap(), before);
        for (relative, body) in first_files {
            assert_eq!(std::fs::read_to_string(docs.join(relative)).unwrap(), body);
        }
    }

    #[cfg(unix)]
    #[test]
    fn kept_mount_updates_in_place_and_rolls_back_exact_bytes_and_inodes() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        let sources = BTreeMap::from([("source-a".into(), "notes".into())]);
        let first = root.path().join("first");
        write_files(
            &first,
            &[
                ("notes/index.mdx", "landing 1"),
                ("notes/edited.mdx", "old body"),
                ("notes/same.mdx", "unchanged"),
                ("notes/old/gone.mdx", "removed"),
            ],
        );
        ManagedSourceJournal::promote(&docs, &first, &backup, &manifest, &sources)
            .unwrap()
            .commit()
            .unwrap();
        let manifest_before = std::fs::read(&manifest).unwrap();
        let edited_inode = inode(&docs.join("notes/edited.mdx"));
        let same_inode = inode(&docs.join("notes/same.mdx"));
        let same_modified = std::fs::metadata(docs.join("notes/same.mdx"))
            .unwrap()
            .modified()
            .unwrap();

        let second = root.path().join("second");
        write_files(
            &second,
            &[
                ("notes/index.mdx", "landing 2"),
                ("notes/edited.mdx", "new body"),
                ("notes/same.mdx", "unchanged"),
                ("notes/fresh/page.mdx", "added"),
            ],
        );
        let journal =
            ManagedSourceJournal::promote(&docs, &second, &backup, &manifest, &sources).unwrap();
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/edited.mdx")).unwrap(),
            "new body"
        );
        assert_eq!(inode(&docs.join("notes/edited.mdx")), edited_inode);
        assert_eq!(inode(&docs.join("notes/same.mdx")), same_inode);
        assert_eq!(
            std::fs::metadata(docs.join("notes/same.mdx"))
                .unwrap()
                .modified()
                .unwrap(),
            same_modified
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/fresh/page.mdx")).unwrap(),
            "added"
        );
        assert!(!docs.join("notes/old").exists());
        assert_eq!(
            owned_source_mounts(&manifest).unwrap(),
            BTreeMap::from([("source-a".into(), "notes".into())])
        );
        assert_eq!(
            digest_tree(&docs.join("notes")).unwrap().len(),
            4,
            "manifest-visible tree matches the candidate"
        );

        journal.rollback().unwrap();
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/edited.mdx")).unwrap(),
            "old body"
        );
        assert_eq!(inode(&docs.join("notes/edited.mdx")), edited_inode);
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/old/gone.mdx")).unwrap(),
            "removed"
        );
        assert!(!docs.join("notes/fresh").exists());
        assert_eq!(std::fs::read(&manifest).unwrap(), manifest_before);
        assert!(!backup.exists());
    }

    struct KeptMount {
        root: tempfile::TempDir,
        docs: PathBuf,
        backup: PathBuf,
        manifest: PathBuf,
        sources: BTreeMap<String, String>,
    }

    impl KeptMount {
        fn published(files: &[(&str, &str)]) -> Self {
            let root = tempfile::tempdir().unwrap();
            let mount = Self {
                docs: root.path().join("docs"),
                backup: root.path().join("backup"),
                manifest: root.path().join(".ccresdoc-owned-sources.json"),
                sources: BTreeMap::from([("source-a".into(), "notes".into())]),
                root,
            };
            mount.promote("first", files).unwrap().commit().unwrap();
            mount
        }

        fn promote(
            &self,
            revision: &str,
            files: &[(&str, &str)],
        ) -> std::io::Result<ManagedSourceJournal> {
            let candidate = self.root.path().join(revision);
            write_files(&candidate, files);
            ManagedSourceJournal::promote(
                &self.docs,
                &candidate,
                &self.backup,
                &self.manifest,
                &self.sources,
            )
        }

        fn digest(&self) -> BTreeMap<String, String> {
            digest_tree(&self.docs.join("notes")).unwrap()
        }

        fn names(&self, relative: &str) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(self.docs.join(relative))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn new_directories_install_once_with_every_nested_file_and_roll_back() {
        let mount =
            KeptMount::published(&[("notes/index.mdx", "1"), ("notes/skills/a/index.mdx", "a")]);
        let before = mount.digest();
        let manifest_before = std::fs::read(&mount.manifest).unwrap();
        let next = [
            ("notes/index.mdx", "2"),
            ("notes/loose.mdx", "existing parent"),
            ("notes/skills/a/index.mdx", "a"),
            ("notes/skills/b/deep/er/page.mdx", "nested"),
            ("notes/skills/b/index.mdx", "b"),
            ("notes/skills/b/other.mdx", "sibling"),
            ("notes/skills/c/index.mdx", "c"),
        ];
        let journal = mount.promote("second", &next).unwrap();

        let installed: Vec<_> = journal
            .file_changes
            .iter()
            .filter_map(|change| match change {
                FileChange::InstalledDir { live, .. } => Some(live.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            installed,
            ["b", "c"].map(|name| mount.docs.join("notes/skills").join(name)),
            "only the topmost missing directory is renamed, once"
        );
        let mut created = journal.summary().created_files;
        created.sort();
        assert_eq!(
            created,
            [
                "notes/loose.mdx",
                "notes/skills/b/deep/er/page.mdx",
                "notes/skills/b/index.mdx",
                "notes/skills/b/other.mdx",
                "notes/skills/c/index.mdx",
            ]
        );
        for (relative, body) in next {
            assert_eq!(
                std::fs::read_to_string(mount.docs.join(relative)).unwrap(),
                body
            );
        }

        journal.rollback().unwrap();
        assert_eq!(mount.digest(), before);
        assert_eq!(mount.names("notes/skills"), ["a"]);
        assert_eq!(std::fs::read(&mount.manifest).unwrap(), manifest_before);
        assert!(!mount.backup.exists());

        mount.promote("second", &next).unwrap().commit().unwrap();
        assert_eq!(mount.digest().len(), next.len());
        assert!(!mount.backup.exists(), "commit leaves no staging behind");
    }

    #[cfg(unix)]
    #[test]
    fn failure_after_a_directory_install_restores_the_previous_tree() {
        let mut mount =
            KeptMount::published(&[("notes/index.mdx", "1"), ("notes/old/page.mdx", "old")]);
        let before = mount.digest();
        let manifest_before = std::fs::read(&mount.manifest).unwrap();
        // A dangling link passes the collision check, so the whole-mount rename
        // that follows the kept mount's delta is what fails.
        std::os::unix::fs::symlink("nowhere", mount.docs.join("zeta")).unwrap();
        mount.sources.insert("source-z".into(), "zeta".into());
        mount
            .promote(
                "second",
                &[
                    ("notes/index.mdx", "2"),
                    ("notes/fresh/page.mdx", "new"),
                    ("zeta/index.mdx", "z"),
                ],
            )
            .unwrap_err();
        assert_eq!(mount.digest(), before);
        assert_eq!(mount.names("notes"), ["index.mdx", "old"]);
        assert_eq!(std::fs::read(&mount.manifest).unwrap(), manifest_before);
        assert!(!mount.backup.exists());
    }

    #[test]
    fn case_only_directory_rename_installs_the_new_spelling_and_rolls_back() {
        let mount = KeptMount::published(&[
            ("notes/index.mdx", "1"),
            ("notes/guide/one.mdx", "one"),
            ("notes/guide/two.mdx", "two"),
        ]);
        let before = mount.digest();
        let journal = mount
            .promote(
                "second",
                &[
                    ("notes/index.mdx", "2"),
                    ("notes/Guide/one.mdx", "one"),
                    ("notes/Guide/two.mdx", "two"),
                ],
            )
            .unwrap();
        assert_eq!(mount.names("notes"), ["Guide", "index.mdx"]);
        assert_eq!(mount.names("notes/Guide"), ["one.mdx", "two.mdx"]);
        journal.rollback().unwrap();
        assert_eq!(mount.names("notes"), ["guide", "index.mdx"]);
        assert_eq!(mount.digest(), before);
    }

    #[test]
    fn directory_install_refuses_an_existing_empty_directory() {
        let mount = KeptMount::published(&[("notes/index.mdx", "1")]);
        let mut journal = mount
            .promote("second", &[("notes/index.mdx", "2")])
            .unwrap();
        let source = mount.root.path().join("page.mdx");
        std::fs::write(&source, "new").unwrap();
        let taken = mount.docs.join("notes/taken");
        std::fs::create_dir(&taken).unwrap();
        let error = journal
            .install_new_dir(taken.clone(), vec![(source, taken.join("page.mdx"))])
            .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        journal.rollback().unwrap();
        assert!(taken.is_dir(), "rollback removes only what was installed");
    }

    #[test]
    fn reowned_mount_is_replaced_as_a_directory() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        let first = root.path().join("first");
        write_files(
            &first,
            &[("notes/index.mdx", "a"), ("notes/only-a.mdx", "a")],
        );
        ManagedSourceJournal::promote(
            &docs,
            &first,
            &backup,
            &manifest,
            &BTreeMap::from([("source-a".into(), "notes".into())]),
        )
        .unwrap()
        .commit()
        .unwrap();
        let second = root.path().join("second");
        write_files(&second, &[("notes/index.mdx", "b")]);
        ManagedSourceJournal::promote(
            &docs,
            &second,
            &backup,
            &manifest,
            &BTreeMap::from([("source-b".into(), "notes".into())]),
        )
        .unwrap()
        .commit()
        .unwrap();
        assert!(!docs.join("notes/only-a.mdx").exists());
        assert_eq!(
            owned_source_mounts(&manifest).unwrap(),
            BTreeMap::from([("source-b".into(), "notes".into())])
        );
    }

    #[test]
    fn source_manifest_rejects_manual_edits_and_unrelated_mounts() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let candidate = root.path().join("candidate");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        std::fs::create_dir_all(candidate.join("notes")).unwrap();
        std::fs::write(candidate.join("notes/index.mdx"), "generated").unwrap();
        let sources = BTreeMap::from([("source-a".into(), "notes".into())]);
        ManagedSourceJournal::promote(&docs, &candidate, &backup, &manifest, &sources)
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/index.mdx")).unwrap(),
            "generated"
        );
        std::fs::write(docs.join("notes/index.mdx"), "manual edit").unwrap();
        let empty = root.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert_eq!(
            ManagedSourceJournal::promote(&docs, &empty, &backup, &manifest, &BTreeMap::new())
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/index.mdx")).unwrap(),
            "manual edit"
        );
        std::fs::create_dir_all(docs.join("ccresdoc")).unwrap();
        std::fs::write(docs.join("ccresdoc/index.mdx"), "manager").unwrap();
        assert_eq!(
            ManagedSourceJournal::promote(
                &docs,
                &empty,
                &backup,
                &manifest,
                &BTreeMap::from([("new".into(), "ccresdoc".into())])
            )
            .unwrap_err()
            .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn source_manifest_rollback_restores_old_mount_and_manifest() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        let sources = BTreeMap::from([("source-a".into(), "notes".into())]);
        let old = root.path().join("old");
        std::fs::create_dir_all(old.join("notes")).unwrap();
        std::fs::write(old.join("notes/index.mdx"), "old").unwrap();
        ManagedSourceJournal::promote(&docs, &old, &backup, &manifest, &sources)
            .unwrap()
            .commit()
            .unwrap();
        let manifest_before = std::fs::read(&manifest).unwrap();
        let new = root.path().join("new");
        std::fs::create_dir_all(new.join("notes")).unwrap();
        std::fs::write(new.join("notes/index.mdx"), "new").unwrap();
        ManagedSourceJournal::promote(&docs, &new, &backup, &manifest, &sources)
            .unwrap()
            .rollback()
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(docs.join("notes/index.mdx")).unwrap(),
            "old"
        );
        assert_eq!(std::fs::read(&manifest).unwrap(), manifest_before);
    }

    #[test]
    fn first_source_publication_prunes_only_verified_legacy_namespaces() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        let candidate = root.path().join("candidate");
        let backup = root.path().join("backup");
        let manifest = root.path().join(".ccresdoc-owned-sources.json");
        std::fs::create_dir_all(docs.join("claude-md")).unwrap();
        std::fs::write(
            docs.join("claude-md/global.mdx"),
            "---\ntitle: Old\ngenerated: true\n---\n",
        )
        .unwrap();
        std::fs::create_dir_all(docs.join("ccresdoc")).unwrap();
        std::fs::write(docs.join("ccresdoc/document-sources.mdx"), "manager").unwrap();
        std::fs::create_dir_all(candidate.join("claude")).unwrap();
        std::fs::write(candidate.join("claude/index.mdx"), "new").unwrap();
        let sources = BTreeMap::from([("legacy-claude".into(), "claude".into())]);
        ManagedSourceJournal::promote(&docs, &candidate, &backup, &manifest, &sources)
            .unwrap()
            .commit()
            .unwrap();
        assert!(!docs.join("claude-md").exists());
        assert_eq!(
            std::fs::read_to_string(docs.join("ccresdoc/document-sources.mdx")).unwrap(),
            "manager"
        );
        assert_eq!(
            std::fs::read_to_string(docs.join("claude/index.mdx")).unwrap(),
            "new"
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimePhase {
    Idle,
    Starting,
    Ready,
    SavedNotActive,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    pub authored: SettingsSnapshot,
    pub active: Option<EffectiveSettings>,
    pub phase: RuntimePhase,
    pub fallback_used: bool,
    pub generation: u64,
    pub diagnostic: Option<RuntimeDiagnostic>,
    pub generated: Option<ResourceCounts>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceCounts {
    #[serde(default)]
    pub source_pages: BTreeMap<String, usize>,
    pub claude_md: usize,
    pub claude_commands: usize,
    pub claude_skills: usize,
    pub claude_agents: usize,
    pub codex_agents_md: usize,
    pub codex_config: usize,
    pub codex_agents: usize,
    pub codex_hooks: usize,
    pub codex_rules: usize,
    pub codex_skills: usize,
    pub codex_warnings: usize,
}

impl RuntimeSnapshot {
    pub fn new(authored: SettingsSnapshot) -> Self {
        Self {
            authored,
            active: None,
            phase: RuntimePhase::Idle,
            fallback_used: false,
            generation: 0,
            diagnostic: None,
            generated: None,
        }
    }

    pub fn effective_port(&self) -> Option<u16> {
        self.active.as_ref().map(|settings| settings.effective_port)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeDiagnosticKind {
    WorkspaceUnavailable,
    ZfbBinaryMissing,
    SourceUnavailable,
    PreferredPortOccupied,
    BindRetryExhausted,
    GenerateFailed,
    PromotionFailed,
    WatchFailed,
    SpawnFailed,
    SidecarExited,
    Timeout,
    Superseded,
    RestoreFailed,
    RelaunchFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeDiagnostic {
    pub kind: RuntimeDiagnosticKind,
    pub preferred_port: u16,
    pub attempted_port: Option<u16>,
    pub message: String,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PortError {
    #[error("preferred loopback port {port} is occupied")]
    PreferredOccupied { port: u16 },
    #[error("could not allocate a loopback fallback port: {message}")]
    Allocation { message: String },
    #[error("the server lost every loopback bind race after {attempts} attempts")]
    RetryExhausted { attempts: usize },
}

pub trait PortBoundary {
    fn is_available(&mut self, port: u16) -> std::io::Result<bool>;
    fn fallback_candidate(&mut self) -> std::io::Result<u16>;
}

pub struct SystemPortBoundary;

impl PortBoundary for SystemPortBoundary {
    fn is_available(&mut self, port: u16) -> std::io::Result<bool> {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(listener) => {
                drop(listener);
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn fallback_candidate(&mut self) -> std::io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        drop(listener);
        Ok(port)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortChoice {
    pub preferred_port: u16,
    pub effective_port: u16,
    pub fallback_used: bool,
}

pub fn choose_port(
    boundary: &mut impl PortBoundary,
    preferred_port: u16,
    fallback: bool,
) -> Result<PortChoice, PortError> {
    if boundary
        .is_available(preferred_port)
        .map_err(|error| PortError::Allocation {
            message: error.to_string(),
        })?
    {
        return Ok(PortChoice {
            preferred_port,
            effective_port: preferred_port,
            fallback_used: false,
        });
    }
    if !fallback {
        return Err(PortError::PreferredOccupied {
            port: preferred_port,
        });
    }
    let effective_port = boundary
        .fallback_candidate()
        .map_err(|error| PortError::Allocation {
            message: error.to_string(),
        })?;
    Ok(PortChoice {
        preferred_port,
        effective_port,
        fallback_used: true,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnAttempt<T> {
    Started(T),
    BindLost,
}

/// Select a preferred/fallback port and retry only explicit preflight-to-spawn
/// bind losses. Other spawn failures must be returned by the caller directly.
pub fn choose_and_spawn<T>(
    boundary: &mut impl PortBoundary,
    preferred_port: u16,
    fallback: bool,
    max_attempts: usize,
    mut spawn: impl FnMut(PortChoice) -> Result<SpawnAttempt<T>, String>,
) -> Result<(PortChoice, T), PortError> {
    let attempts = max_attempts.max(1);
    for attempt in 0..attempts {
        let choice = if attempt == 0 {
            choose_port(boundary, preferred_port, fallback)?
        } else {
            if !fallback {
                return Err(PortError::PreferredOccupied {
                    port: preferred_port,
                });
            }
            PortChoice {
                preferred_port,
                effective_port: boundary.fallback_candidate().map_err(|error| {
                    PortError::Allocation {
                        message: error.to_string(),
                    }
                })?,
                fallback_used: true,
            }
        };
        match spawn(choice).map_err(|message| PortError::Allocation { message })? {
            SpawnAttempt::Started(value) => return Ok((choice, value)),
            SpawnAttempt::BindLost => continue,
        }
    }
    Err(PortError::RetryExhausted { attempts })
}

pub fn docs_url(port: u16) -> String {
    format!("http://localhost:{port}{DOCS_PATH}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationDecision {
    Allow,
    OpenExternal,
    Reject,
}

pub fn navigation_decision(url: &url::Url, effective_port: Option<u16>) -> NavigationDecision {
    match url.scheme() {
        "tauri" | "asset" => NavigationDecision::Allow,
        "about" if url.as_str() == "about:blank" => NavigationDecision::Allow,
        "http" => {
            let loopback = match url.host() {
                Some(url::Host::Domain("localhost")) => true,
                Some(url::Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
                _ => false,
            };
            if loopback && url.port_or_known_default() == effective_port {
                NavigationDecision::Allow
            } else {
                NavigationDecision::OpenExternal
            }
        }
        "https" => NavigationDecision::OpenExternal,
        _ => NavigationDecision::Reject,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadinessState {
    HttpUnavailable,
    StaleContent,
    Ready,
}

pub fn classify_readiness(status: u16, body: &str, marker: &str) -> ReadinessState {
    if status != 200 {
        ReadinessState::HttpUnavailable
    } else if !body.contains(marker) {
        ReadinessState::StaleContent
    } else {
        ReadinessState::Ready
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ModuleScriptScan {
    paths: Vec<String>,
    has_island_markers: bool,
    over_probe_cap: bool,
}

struct ModuleScriptSink {
    scan: RefCell<ModuleScriptScan>,
    port: u16,
}

fn html_attribute<'a>(tag: &'a Tag, wanted: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attribute| {
            attribute.name.ns == *ns!()
                && attribute
                    .name
                    .local
                    .to_string()
                    .eq_ignore_ascii_case(wanted)
        })
        .map(|attribute| attribute.value.as_ref())
}

impl TokenSink for ModuleScriptSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        let TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        if tag.kind != TagKind::StartTag {
            return TokenSinkResult::Continue;
        }

        let mut scan = self.scan.borrow_mut();
        if tag.attrs.iter().any(|attribute| {
            attribute.name.ns == *ns!()
                && (attribute
                    .name
                    .local
                    .to_string()
                    .eq_ignore_ascii_case("data-zfb-island")
                    || attribute
                        .name
                        .local
                        .to_string()
                        .eq_ignore_ascii_case("data-zfb-island-skip-ssr"))
        }) {
            scan.has_island_markers = true;
        }

        if tag.name != local_name!("script") {
            return TokenSinkResult::Continue;
        }
        let is_module = html_attribute(&tag, "type").is_some_and(|value| {
            value
                .trim_matches(|character: char| character.is_ascii_whitespace())
                .eq_ignore_ascii_case("module")
        });
        let Some(src) = html_attribute(&tag, "src") else {
            return TokenSinkResult::Continue;
        };
        if !is_module {
            return TokenSinkResult::Continue;
        }
        let Some(path) = resolve_module_script_path(src, self.port) else {
            return TokenSinkResult::Continue;
        };
        if !scan.paths.contains(&path) {
            if scan.paths.len() >= MAX_MODULE_SCRIPT_PROBES {
                scan.over_probe_cap = true;
            } else {
                scan.paths.push(path);
            }
        }
        TokenSinkResult::Continue
    }
}

fn resolve_module_script_path(src: &str, port: u16) -> Option<String> {
    if src.is_empty() || src.contains(['\r', '\n']) {
        return None;
    }
    let src = src.trim_matches(|character: char| character.is_ascii_whitespace());
    if src.is_empty() {
        return None;
    }
    let base = url::Url::parse(&format!("http://localhost:{port}{DOCS_PATH}")).ok()?;
    let url = base.join(src).ok()?;
    if url.origin() != base.origin() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    let path = url.path();
    if path.is_empty() || path.contains(['\r', '\n']) {
        return None;
    }
    let mut request_path = path.to_owned();
    if let Some(query) = url.query() {
        request_path.push('?');
        request_path.push_str(query);
    }
    Some(request_path)
}

fn scan_module_scripts(body: &str, port: u16) -> ModuleScriptScan {
    let sink = ModuleScriptSink {
        scan: RefCell::new(ModuleScriptScan::default()),
        port,
    };
    let tokenizer = Tokenizer::new(sink, TokenizerOpts::default());
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(body));
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.scan.into_inner()
}

/// Minimal in-process HTTP/1.0 probe.  The server is mandatory-loopback and
/// the response is bounded, so this avoids a shell/curl dependency without
/// introducing a general-purpose network client into the app.
pub fn probe_path(port: u16, path: &str, io_timeout: Duration) -> std::io::Result<(u16, String)> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream = TcpStream::connect_timeout(&addr, io_timeout)?;
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;
    stream.write_all(
        format!("GET {path} HTTP/1.0\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )?;
    let mut bytes = Vec::new();
    stream.take(2 * 1024 * 1024).read_to_end(&mut bytes)?;
    let response = String::from_utf8_lossy(&bytes);
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Ok((status, body.to_owned()))
}

/// Probe only the HTTP status line for a same-origin module entry. Dropping
/// the stream immediately after the line avoids reading the entry's often
/// hundreds-of-kilobytes JavaScript body on every readiness poll.
pub fn probe_status(port: u16, path: &str, io_timeout: Duration) -> std::io::Result<u16> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let mut stream = TcpStream::connect_timeout(&addr, io_timeout)?;
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;
    stream.write_all(
        format!("GET {path} HTTP/1.0\r\nHost: localhost:{port}\r\nConnection: close\r\n\r\n")
            .as_bytes(),
    )?;

    let mut line = Vec::new();
    let mut byte = [0_u8; 1];
    let deadline = Instant::now()
        .checked_add(io_timeout)
        .unwrap_or_else(Instant::now);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "timed out reading HTTP status line",
            ));
        }
        stream.set_read_timeout(Some(remaining))?;
        stream.read_exact(&mut byte)?;
        if byte[0] == b'\n' {
            break;
        }
        if line.len() >= MAX_STATUS_LINE_BYTES {
            return Ok(0);
        }
        line.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&line)
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0))
}

pub fn probe_resource_readiness(
    port: u16,
    selection: ResourceSelection,
    marker: &str,
    io_timeout: Duration,
) -> ReadinessState {
    let Ok((shell_status, shell)) = probe_path(port, DOCS_PATH, io_timeout) else {
        return ReadinessState::HttpUnavailable;
    };
    if shell_status != 200 || !shell.contains(SHELL_MARKER) {
        return if shell_status == 200 {
            ReadinessState::StaleContent
        } else {
            ReadinessState::HttpUnavailable
        };
    }

    let scripts = scan_module_scripts(&shell, port);
    if scripts.over_probe_cap {
        return ReadinessState::StaleContent;
    }
    if scripts.has_island_markers && scripts.paths.is_empty() {
        return ReadinessState::StaleContent;
    }
    for path in scripts.paths {
        let status = match probe_status(port, &path, io_timeout) {
            Ok(status) => status,
            Err(_) => return ReadinessState::HttpUnavailable,
        };
        if status != 200 {
            return ReadinessState::StaleContent;
        }
    }
    for (path, kind, enabled) in [
        (CLAUDE_PATH, "claude", selection.claude),
        (CODEX_PATH, "codex", selection.codex),
    ] {
        let Ok((status, body)) = probe_path(port, path, io_timeout) else {
            return ReadinessState::HttpUnavailable;
        };
        let state = if enabled { "enabled" } else { "disabled" };
        if status != 200
            || !body.contains(&format!("data-ccresdoc-resource=\"{kind}\""))
            || !body.contains(&format!("data-ccresdoc-state=\"{state}\""))
            || !body.contains(marker)
        {
            return if status == 200 {
                ReadinessState::StaleContent
            } else {
                ReadinessState::HttpUnavailable
            };
        }
    }
    ReadinessState::Ready
}

/// Probe the normal shell and the source-independent manager route, then each
/// active source landing for the candidate marker. A failed source does not
/// make the manager itself dependent on generated user content.
pub fn probe_source_readiness(
    port: u16,
    mounts: &[String],
    marker: &str,
    io_timeout: Duration,
) -> ReadinessState {
    let Ok((status, shell)) = probe_path(port, DOCS_PATH, io_timeout) else {
        return ReadinessState::HttpUnavailable;
    };
    if status != 200 || !shell.contains(SHELL_MARKER) {
        return if status == 200 {
            ReadinessState::StaleContent
        } else {
            ReadinessState::HttpUnavailable
        };
    }
    let scripts = scan_module_scripts(&shell, port);
    if scripts.over_probe_cap || (scripts.has_island_markers && scripts.paths.is_empty()) {
        return ReadinessState::StaleContent;
    }
    for path in scripts.paths {
        match probe_status(port, &path, io_timeout) {
            Ok(200) => {}
            Ok(_) => return ReadinessState::StaleContent,
            Err(_) => return ReadinessState::HttpUnavailable,
        }
    }
    match probe_status(port, "/docs/ccresdoc/document-sources/", io_timeout) {
        Ok(200) => {}
        Ok(_) => return ReadinessState::StaleContent,
        Err(_) => return ReadinessState::HttpUnavailable,
    }
    for mount in mounts {
        if !safe_mount_name(mount) {
            return ReadinessState::StaleContent;
        }
        let path = format!("/docs/{mount}/");
        let Ok((status, body)) = probe_path(port, &path, io_timeout) else {
            return ReadinessState::HttpUnavailable;
        };
        if status != 200 || !body.contains(marker) || !body.contains("data-ccresdoc-source=") {
            return if status == 200 {
                ReadinessState::StaleContent
            } else {
                ReadinessState::HttpUnavailable
            };
        }
    }
    ReadinessState::Ready
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadyResult {
    Ready,
    Timeout,
    Superseded,
    SidecarExited { code: Option<i32> },
}

pub fn wait_for_ready(
    port: u16,
    timeout: Duration,
    generation: (&AtomicU64, u64),
    mut child_status: impl FnMut() -> Option<Option<i32>>,
    mut probe: impl FnMut(u16) -> ReadinessState,
) -> ReadyResult {
    let started = Instant::now();
    while started.elapsed() < timeout {
        if generation.0.load(Ordering::SeqCst) != generation.1 {
            return ReadyResult::Superseded;
        }
        if let Some(code) = child_status() {
            return ReadyResult::SidecarExited { code };
        }
        if probe(port) == ReadinessState::Ready {
            return ReadyResult::Ready;
        }
        thread::sleep(Duration::from_millis(50));
    }
    ReadyResult::Timeout
}

/// Single apply/restart turnstile. The atomic lease serializes slow work; the
/// snapshot mutex is held only for cloning or publishing state, never while
/// persistence, generation, shutdown, spawn or readiness is running.
pub struct ApplyCoordinator {
    applying: AtomicBool,
    generation: AtomicU64,
    state: Mutex<RuntimeSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStatus {
    Active,
    SavedNotActive,
    SavedNoRestart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeApplyResult {
    pub snapshot: RuntimeSnapshot,
    pub impact: ApplyImpact,
    pub status: ApplyStatus,
}

impl ApplyCoordinator {
    pub fn new(snapshot: SettingsSnapshot) -> Self {
        Self {
            applying: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            state: Mutex::new(RuntimeSnapshot::new(snapshot)),
        }
    }

    pub fn generation(&self) -> &AtomicU64 {
        &self.generation
    }

    pub fn claim_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn snapshot(&self) -> RuntimeSnapshot {
        lock_unpoisoned(&self.state).clone()
    }

    pub fn publish_starting(&self, authored: SettingsSnapshot, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        state.authored = authored;
        state.phase = RuntimePhase::Starting;
        state.generation = generation;
        state.diagnostic = None;
    }

    pub fn publish_ready(
        &self,
        mut effective: EffectiveSettings,
        choice: PortChoice,
        generation: u64,
    ) {
        effective.effective_port = choice.effective_port;
        let mut state = lock_unpoisoned(&self.state);
        if state.generation != generation {
            return;
        }
        state.active = Some(effective);
        state.phase = RuntimePhase::Ready;
        state.fallback_used = choice.fallback_used;
        state.diagnostic = None;
    }

    pub fn publish_failed(&self, diagnostic: RuntimeDiagnostic, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        if state.generation != generation {
            return;
        }
        state.phase = RuntimePhase::SavedNotActive;
        state.diagnostic = Some(diagnostic);
    }

    pub fn publish_generated(&self, generated: ResourceCounts, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        if state.generation == generation {
            state.generated = Some(generated);
        }
    }

    pub fn publish_watch_failure(&self, message: String, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        if state.generation != generation {
            return;
        }
        state.diagnostic = Some(RuntimeDiagnostic {
            kind: RuntimeDiagnosticKind::WatchFailed,
            preferred_port: state.authored.effective.preferred_port,
            attempted_port: state.active.as_ref().map(|active| active.effective_port),
            message,
        });
        if state.active.is_none() {
            state.phase = RuntimePhase::SavedNotActive;
        }
    }

    pub fn clear_watch_failure(&self, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        if state.generation == generation
            && state
                .diagnostic
                .as_ref()
                .is_some_and(|diagnostic| diagnostic.kind == RuntimeDiagnosticKind::WatchFailed)
        {
            state.diagnostic = None;
            if state.active.is_some() {
                state.phase = RuntimePhase::Ready;
            }
        }
    }

    pub fn clear_active(&self, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        if state.generation == generation {
            state.active = None;
            state.fallback_used = false;
            state.generated = None;
        }
    }

    pub fn publish_stopped(&self, generation: u64) {
        let mut state = lock_unpoisoned(&self.state);
        state.generation = generation;
        state.active = None;
        state.phase = RuntimePhase::Stopped;
        state.fallback_used = false;
        state.generated = None;
    }

    pub fn with_serialized_apply<T>(&self, operation: impl FnOnce() -> T) -> T {
        while self
            .applying
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            thread::yield_now();
        }
        struct Release<'a>(&'a AtomicBool);
        impl Drop for Release<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _release = Release(&self.applying);
        operation()
    }

    /// Publish freshly reloaded restart-free settings without restarting the
    /// docs server or changing its active source/port contract.
    pub fn publish_authoritative_restart_free_settings(&self, snapshot: SettingsSnapshot) {
        let mut state = lock_unpoisoned(&self.state);
        let mode = snapshot.effective.appearance_mode.clone();
        let pack = snapshot.effective.theme_pack.clone();
        let shortcuts = snapshot.effective.shortcuts.clone();
        state.authored = snapshot;
        if let Some(active) = state.active.as_mut() {
            active.appearance_mode = mode;
            active.theme_pack = pack;
            active.shortcuts = shortcuts;
        }
    }

    /// Validate and persist a draft through the versioned store, then run at
    /// most one runtime transition. Appearance-only saves publish authored
    /// state without invoking `restart`. A failed restart keeps the last
    /// active snapshot and reports explicit saved-vs-active divergence.
    pub fn apply_settings(
        &self,
        store: &SettingsStore,
        draft: &SettingsDraft,
        expected_revision: Option<&ContentRevision>,
        restart: impl FnOnce(u64, &EffectiveSettings) -> Result<PortChoice, RuntimeDiagnostic>,
    ) -> Result<RuntimeApplyResult, SaveError> {
        self.with_serialized_apply(|| {
            let saved = store.save(draft, expected_revision)?;
            if !impact_requires_restart(&saved.impact) {
                let mut state = lock_unpoisoned(&self.state);
                state.authored = saved.snapshot;
                let appearance_mode = state.authored.effective.appearance_mode.clone();
                let theme_pack = state.authored.effective.theme_pack.clone();
                let shortcuts = state.authored.effective.shortcuts.clone();
                if let Some(active) = state.active.as_mut() {
                    active.appearance_mode = appearance_mode;
                    active.theme_pack = theme_pack;
                    active.shortcuts = shortcuts;
                }
                let status = ApplyStatus::SavedNoRestart;
                return Ok(RuntimeApplyResult {
                    snapshot: state.clone(),
                    impact: saved.impact,
                    status,
                });
            }

            let generation = self.claim_generation();
            let effective = saved.snapshot.effective.clone();
            self.publish_starting(saved.snapshot, generation);
            let status = match restart(generation, &effective) {
                Ok(choice) => {
                    self.publish_ready(effective, choice, generation);
                    ApplyStatus::Active
                }
                Err(diagnostic) => {
                    self.publish_failed(diagnostic, generation);
                    ApplyStatus::SavedNotActive
                }
            };
            Ok(RuntimeApplyResult {
                snapshot: self.snapshot(),
                impact: saved.impact,
                status,
            })
        })
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn impact_requires_restart(impact: &ApplyImpact) -> bool {
    matches!(impact, ApplyImpact::RestartRuntime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ActiveState, AppearanceMode, LoadStatus, SettingsDraft};
    use std::collections::VecDeque;
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;
    use std::sync::{Arc, Barrier};
    use tempfile::TempDir;

    struct FakePorts {
        available: bool,
        candidates: VecDeque<u16>,
    }
    impl PortBoundary for FakePorts {
        fn is_available(&mut self, _: u16) -> std::io::Result<bool> {
            Ok(self.available)
        }
        fn fallback_candidate(&mut self) -> std::io::Result<u16> {
            self.candidates
                .pop_front()
                .ok_or_else(|| std::io::Error::other("exhausted"))
        }
    }

    fn settings(source: &str, port: u16) -> SettingsSnapshot {
        let effective = EffectiveSettings {
            claude_resources: true,
            codex_resources: false,
            claude_dir: Some(PathBuf::from(source)),
            codex_dir: None,
            appearance_mode: AppearanceMode::System,
            theme_pack: "default".into(),
            preferred_port: port,
            effective_port: port,
            fallback_to_free_port: true,
            shortcuts: SettingsDraft::defaults().shortcuts,
            sources: Vec::new(),
        };
        SettingsSnapshot {
            config_path: PathBuf::from("/tmp/config.toml"),
            file_exists: false,
            status: LoadStatus::Missing,
            revision: None,
            raw_content: None,
            authored: SettingsDraft::defaults(),
            source_catalog: crate::settings::SourceCatalog::defaults(),
            effective: effective.clone(),
            active: ActiveState {
                uses_authored_settings: true,
                source_is_authored: true,
                preferred_port: port,
                effective_port: port,
            },
            validation: vec![],
        }
    }

    #[test]
    fn preferred_free_and_preferred_busy_fallback() {
        let mut free = FakePorts {
            available: true,
            candidates: vec![].into(),
        };
        assert_eq!(
            choose_port(&mut free, 4892, true).unwrap().effective_port,
            4892
        );
        let mut busy = FakePorts {
            available: false,
            candidates: vec![53001].into(),
        };
        let choice = choose_port(&mut busy, 4892, true).unwrap();
        assert_eq!(choice.effective_port, 53001);
        assert!(choice.fallback_used);
    }

    #[test]
    fn fallback_disabled_is_structured_and_does_not_touch_listener() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let error = choose_port(&mut SystemPortBoundary, port, false).unwrap_err();
        assert_eq!(error, PortError::PreferredOccupied { port });
        assert!(
            listener.local_addr().is_ok(),
            "unrelated listener must remain alive"
        );
        let client = TcpStream::connect((Ipv4Addr::LOCALHOST, port));
        assert!(
            client.is_ok(),
            "unrelated listener must still accept connections"
        );
    }

    #[test]
    fn occupied_foreign_listener_survives_real_fallback_selection() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let preferred = listener.local_addr().unwrap().port();
        let choice = choose_port(&mut SystemPortBoundary, preferred, true).unwrap();
        assert_eq!(choice.preferred_port, preferred);
        assert_ne!(choice.effective_port, preferred);
        assert!(choice.fallback_used);
        assert!(listener.local_addr().is_ok());
        assert!(TcpStream::connect((Ipv4Addr::LOCALHOST, preferred)).is_ok());
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, choice.effective_port)).is_ok());
    }

    #[test]
    fn retries_simulated_preflight_spawn_race_and_bounds_exhaustion() {
        let mut ports = FakePorts {
            available: true,
            candidates: vec![50001].into(),
        };
        let mut calls = 0;
        let (choice, value) = choose_and_spawn(&mut ports, 4892, true, 4, |_| {
            calls += 1;
            Ok(if calls == 1 {
                SpawnAttempt::BindLost
            } else {
                SpawnAttempt::Started("ok")
            })
        })
        .unwrap();
        assert_eq!(choice.effective_port, 50001);
        assert_eq!(value, "ok");

        let mut ports = FakePorts {
            available: false,
            candidates: vec![1, 2, 3].into(),
        };
        let error = choose_and_spawn(&mut ports, 4892, true, 3, |_| {
            Ok::<_, String>(SpawnAttempt::<()>::BindLost)
        })
        .unwrap_err();
        assert_eq!(error, PortError::RetryExhausted { attempts: 3 });
    }

    #[test]
    fn url_and_navigation_are_dynamic_and_structural() {
        assert_eq!(docs_url(53002), "http://localhost:53002/docs/");
        for raw in [
            "http://localhost:53002/docs/",
            "http://127.0.0.1:53002/docs/",
        ] {
            assert_eq!(
                navigation_decision(&url::Url::parse(raw).unwrap(), Some(53002)),
                NavigationDecision::Allow
            );
        }
        for raw in [
            "http://localhost:4892/docs/",
            "http://127.0.0.2:53002/",
            "http://[::1]:53002/docs/",
            "http://192.168.1.2:53002/",
            "https://localhost:53002/",
        ] {
            assert_ne!(
                navigation_decision(&url::Url::parse(raw).unwrap(), Some(53002)),
                NavigationDecision::Allow
            );
        }
        assert_eq!(
            navigation_decision(
                &url::Url::parse("javascript:alert(1)").unwrap(),
                Some(53002)
            ),
            NavigationDecision::Reject
        );
        assert_eq!(
            navigation_decision(&url::Url::parse("about:blank").unwrap(), None),
            NavigationDecision::Allow
        );
        assert_eq!(
            navigation_decision(&url::Url::parse("about:srcdoc").unwrap(), None),
            NavigationDecision::Reject
        );
    }

    #[test]
    fn readiness_rejects_stale_content_and_handles_terminal_states() {
        assert_eq!(
            classify_readiness(200, "old shell", "current"),
            ReadinessState::StaleContent
        );
        assert_eq!(
            classify_readiness(503, "current", "current"),
            ReadinessState::HttpUnavailable
        );
        let generation = AtomicU64::new(1);
        assert_eq!(
            wait_for_ready(
                1,
                Duration::from_millis(20),
                (&generation, 1),
                || None,
                |_| ReadinessState::HttpUnavailable
            ),
            ReadyResult::Timeout
        );
        assert_eq!(
            wait_for_ready(
                1,
                Duration::from_secs(1),
                (&generation, 1),
                || Some(Some(7)),
                |_| ReadinessState::Ready
            ),
            ReadyResult::SidecarExited { code: Some(7) }
        );
        generation.store(2, Ordering::SeqCst);
        assert_eq!(
            wait_for_ready(
                1,
                Duration::from_secs(1),
                (&generation, 1),
                || None,
                |_| ReadinessState::Ready
            ),
            ReadyResult::Superseded
        );
    }

    #[test]
    fn module_script_parser_accepts_all_attribute_quoting_and_orders() {
        let scan = scan_module_scripts(
            r#"
                <script src=/assets/unquoted.js type=module></script>
                <script type='module' src='/assets/single.js'></script>
                <script type="module" src="assets/double.js"></script>
                <script src=/assets/not-module.js type=text/javascript></script>
            "#,
            4892,
        );
        assert_eq!(
            scan.paths,
            vec![
                "/assets/unquoted.js",
                "/assets/single.js",
                "/docs/assets/double.js",
            ]
        );
        assert!(!scan.has_island_markers);
        assert!(!scan.over_probe_cap);
    }

    #[test]
    fn module_script_parser_ignores_cross_origin_and_rejects_crlf_sources() {
        let html = "<script type=module src=https://cdn.example.test/islands.js></script>\n"
            .to_owned()
            + "<script type=module src=\"/assets/bad\r\n.js\"></script>";
        let scan = scan_module_scripts(&html, 4892);
        assert!(scan.paths.is_empty());
    }

    #[test]
    fn module_script_parser_deduplicates_paths_and_tracks_island_markers() {
        let scan = scan_module_scripts(
            r#"
                <div data-zfb-island="true">
                  <script type=module src=/assets/islands.js></script>
                  <script src=/assets/islands.js type=module></script>
                </div>
            "#,
            4892,
        );
        assert_eq!(scan.paths, vec!["/assets/islands.js"]);
        assert!(scan.has_island_markers);
    }

    #[test]
    fn module_script_parser_fails_closed_above_the_probe_cap() {
        let html = (0..=MAX_MODULE_SCRIPT_PROBES)
            .map(|index| format!("<script type=module src=/assets/islands-{index}.js></script>"))
            .collect::<String>();
        let scan = scan_module_scripts(&html, 4892);
        assert_eq!(scan.paths.len(), MAX_MODULE_SCRIPT_PROBES);
        assert!(scan.over_probe_cap);
    }

    #[test]
    fn semantic_readiness_probes_every_module_entry_and_deduplicates_requests() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let script_requests = Arc::new(AtomicUsize::new(0));
        let script_requests_for_server = script_requests.clone();
        let server = thread::spawn(move || {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                if matches!(path, "/assets/islands-a.js" | "/assets/islands-b.js") {
                    script_requests_for_server.fetch_add(1, Ordering::SeqCst);
                    write!(stream, "HTTP/1.0 200 OK\r\nContent-Length: 0\r\n\r\n").unwrap();
                    continue;
                }
                let body = match path {
                    DOCS_PATH => format!(
                        "{SHELL_MARKER}<div data-zfb-island><script src=/assets/islands-a.js type=module><script type='module' src=\"/assets/islands-b.js\"><script type=module src=/assets/islands-a.js>"
                    ),
                    CLAUDE_PATH => {
                        "data-ccresdoc-resource=\"claude\" data-ccresdoc-state=\"disabled\" generation-current"
                            .to_owned()
                    }
                    CODEX_PATH => {
                        "data-ccresdoc-resource=\"codex\" data-ccresdoc-state=\"disabled\" generation-current"
                            .to_owned()
                    }
                    _ => String::new(),
                };
                write!(
                    stream,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        assert_eq!(
            probe_resource_readiness(
                port,
                ResourceSelection {
                    claude: false,
                    codex: false,
                },
                "generation-current",
                Duration::from_secs(1),
            ),
            ReadinessState::Ready
        );
        server.join().unwrap();
        assert_eq!(script_requests.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn semantic_readiness_maps_module_status_failure_to_stale_content() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                if path == "/assets/islands.js" {
                    write!(
                        stream,
                        "HTTP/1.0 404 Not Found\r\nContent-Length: 0\r\n\r\n"
                    )
                    .unwrap();
                } else {
                    let body = format!(
                        "{SHELL_MARKER}<div data-zfb-island><script type=module src=/assets/islands.js>"
                    );
                    write!(
                        stream,
                        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .unwrap();
                }
            }
        });
        assert_eq!(
            probe_resource_readiness(
                port,
                ResourceSelection {
                    claude: false,
                    codex: false,
                },
                "generation-current",
                Duration::from_secs(1),
            ),
            ReadinessState::StaleContent
        );
        server.join().unwrap();
    }

    #[test]
    fn semantic_readiness_maps_module_connection_failure_to_http_unavailable() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            let body = format!(
                "{SHELL_MARKER}<div data-zfb-island><script type=module src=/assets/islands.js>"
            );
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let state = probe_resource_readiness(
            port,
            ResourceSelection {
                claude: false,
                codex: false,
            },
            "generation-current",
            Duration::from_secs(1),
        );
        server.join().unwrap();
        assert_eq!(state, ReadinessState::HttpUnavailable);
    }

    #[test]
    fn semantic_readiness_rejects_island_markers_without_a_local_module_entry() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            let body = format!("{SHELL_MARKER}<div data-zfb-island></div>");
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        assert_eq!(
            probe_resource_readiness(
                port,
                ResourceSelection {
                    claude: false,
                    codex: false,
                },
                "generation-current",
                Duration::from_secs(1),
            ),
            ReadinessState::StaleContent
        );
        server.join().unwrap();
    }

    #[test]
    fn semantic_readiness_ignores_cross_origin_module_entries() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let body = match path {
                    DOCS_PATH => format!(
                        "{SHELL_MARKER}<script type=module src=https://cdn.example.test/islands.js>"
                    ),
                    CLAUDE_PATH => {
                        "data-ccresdoc-resource=\"claude\" data-ccresdoc-state=\"disabled\" generation-current"
                            .to_owned()
                    }
                    CODEX_PATH => {
                        "data-ccresdoc-resource=\"codex\" data-ccresdoc-state=\"disabled\" generation-current"
                            .to_owned()
                    }
                    _ => String::new(),
                };
                write!(
                    stream,
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        assert_eq!(
            probe_resource_readiness(
                port,
                ResourceSelection {
                    claude: false,
                    codex: false,
                },
                "generation-current",
                Duration::from_secs(1),
            ),
            ReadinessState::Ready
        );
        server.join().unwrap();
    }

    #[test]
    fn four_state_selection_prunes_every_disabled_detail_namespace() {
        for (claude, codex) in [(false, false), (true, false), (false, true), (true, true)] {
            let selection = ResourceSelection { claude, codex };
            let names = selection.detail_namespaces().collect::<Vec<_>>();
            assert_eq!(names.iter().any(|name| name.starts_with("claude-")), claude);
            assert_eq!(names.iter().any(|name| name.starts_with("codex-")), codex);
            assert!(!names.contains(&"claude"));
            assert!(!names.contains(&"codex"));
            assert_eq!(
                selection.watcher_count(),
                usize::from(claude) + usize::from(codex)
            );
        }
    }

    #[test]
    fn transition_markers_are_generation_scoped_and_unique() {
        let first = transition_marker(41).unwrap();
        let second = transition_marker(41).unwrap();
        let next = transition_marker(42).unwrap();
        assert!(first.starts_with("ccresdoc-generation-41-"));
        assert!(next.starts_with("ccresdoc-generation-42-"));
        assert_ne!(first, second);
        assert_ne!(first, next);
    }

    #[test]
    fn coordinator_overview_has_selection_and_generation_markers() {
        let enabled = overview_mdx("claude", true, &["claude-skills"], "generation-x");
        assert!(enabled.contains("data-ccresdoc-state=\"enabled\""));
        assert!(enabled.contains("data-ccresdoc-generation=\"generation-x\""));
        assert!(enabled.contains("claude-skills"));
        let disabled = overview_mdx("codex", false, &["codex-skills"], "generation-y");
        assert!(disabled.contains("data-ccresdoc-state=\"disabled\""));
        assert!(!disabled.contains("<CategoryNav"));
    }

    #[test]
    fn managed_tree_journal_rolls_back_only_exact_owned_namespaces() {
        let temp = TempDir::new().unwrap();
        let docs = temp.path().join("docs");
        let candidate = temp.path().join("candidate");
        let backup = temp.path().join("backup");
        std::fs::create_dir_all(docs.join("claude-skills")).unwrap();
        std::fs::write(docs.join("claude-skills/old.mdx"), "old").unwrap();
        std::fs::create_dir_all(docs.join("foreign")).unwrap();
        std::fs::write(docs.join("foreign/keep"), "foreign").unwrap();
        std::fs::create_dir_all(candidate.join("claude-skills")).unwrap();
        std::fs::write(candidate.join("claude-skills/new.mdx"), "new").unwrap();
        std::fs::create_dir_all(candidate.join("claude")).unwrap();
        std::fs::write(candidate.join("claude/index.mdx"), "candidate").unwrap();
        std::fs::create_dir_all(candidate.join("codex")).unwrap();
        std::fs::write(candidate.join("codex/index.mdx"), "disabled").unwrap();

        let journal = ManagedTreeJournal::promote(&docs, &candidate, &backup).unwrap();
        assert!(docs.join("claude-skills/new.mdx").exists());
        assert!(docs.join("foreign/keep").exists());
        journal.rollback().unwrap();
        assert!(docs.join("claude-skills/old.mdx").exists());
        assert!(!docs.join("claude-skills/new.mdx").exists());
        assert!(docs.join("foreign/keep").exists());
        assert!(!backup.exists());
    }

    #[test]
    fn in_process_probe_targets_dynamic_loopback_docs_path() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 1024];
            let count = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..count]);
            assert!(request.starts_with("GET /docs/ HTTP/1.0\r\n"));
            let body = "<nav>current</nav>";
            write!(
                stream,
                "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let (status, body) = probe_path(port, DOCS_PATH, Duration::from_secs(1)).unwrap();
        server.join().unwrap();
        assert_eq!(
            classify_readiness(status, &body, "current"),
            ReadinessState::Ready
        );
    }

    #[test]
    fn semantic_readiness_accepts_all_four_selection_states() {
        for selection in [
            ResourceSelection {
                claude: false,
                codex: false,
            },
            ResourceSelection {
                claude: true,
                codex: false,
            },
            ResourceSelection {
                claude: false,
                codex: true,
            },
            ResourceSelection {
                claude: true,
                codex: true,
            },
        ] {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let server = thread::spawn(move || {
                for _ in 0..3 {
                    let (mut stream, _) = listener.accept().unwrap();
                    let mut request = [0_u8; 1024];
                    let count = stream.read(&mut request).unwrap();
                    let request = String::from_utf8_lossy(&request[..count]);
                    let body = if request.starts_with("GET /docs/ HTTP") {
                        SHELL_MARKER.to_string()
                    } else if request.starts_with("GET /docs/claude/ HTTP") {
                        format!(
                            "data-ccresdoc-resource=\"claude\" data-ccresdoc-state=\"{}\" generation-current",
                            if selection.claude { "enabled" } else { "disabled" }
                        )
                    } else {
                        format!(
                            "data-ccresdoc-resource=\"codex\" data-ccresdoc-state=\"{}\" generation-current",
                            if selection.codex { "enabled" } else { "disabled" }
                        )
                    };
                    write!(
                        stream,
                        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .unwrap();
                }
            });
            assert_eq!(
                probe_resource_readiness(
                    port,
                    selection,
                    "generation-current",
                    Duration::from_secs(1)
                ),
                ReadinessState::Ready
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn source_switch_and_failed_apply_preserve_previous_active_runtime() {
        let coordinator = ApplyCoordinator::new(settings("/old", 4892));
        let first = coordinator.claim_generation();
        coordinator.publish_starting(settings("/old", 4892), first);
        coordinator.publish_ready(
            settings("/old", 4892).effective,
            PortChoice {
                preferred_port: 4892,
                effective_port: 50000,
                fallback_used: true,
            },
            first,
        );
        let second = coordinator.claim_generation();
        coordinator.publish_starting(settings("/new", 6000), second);
        coordinator.publish_failed(
            RuntimeDiagnostic {
                kind: RuntimeDiagnosticKind::GenerateFailed,
                preferred_port: 6000,
                attempted_port: None,
                message: "bad source".into(),
            },
            second,
        );
        let snapshot = coordinator.snapshot();
        assert_eq!(
            snapshot.authored.effective.claude_dir,
            Some(PathBuf::from("/new"))
        );
        assert_eq!(
            snapshot.active.unwrap().claude_dir,
            Some(PathBuf::from("/old"))
        );
        assert_eq!(snapshot.phase, RuntimePhase::SavedNotActive);
    }

    #[test]
    fn appearance_has_zero_restart_and_runtime_diff_has_one() {
        assert!(!impact_requires_restart(&ApplyImpact::None));
        assert!(!impact_requires_restart(&ApplyImpact::AppearanceOnly));
        assert!(impact_requires_restart(&ApplyImpact::RestartRuntime));
    }

    #[test]
    fn external_appearance_reload_updates_display_without_source_or_port_restart() {
        let coordinator = ApplyCoordinator::new(settings("/old", 4892));
        let generation = coordinator.claim_generation();
        coordinator.publish_starting(settings("/old", 4892), generation);
        coordinator.publish_ready(
            settings("/old", 4892).effective,
            PortChoice {
                preferred_port: 4892,
                effective_port: 51000,
                fallback_used: true,
            },
            generation,
        );
        let mut edited = settings("/new-authored-but-not-active", 6000);
        edited.effective.appearance_mode = AppearanceMode::Dark;
        edited.effective.theme_pack = "paper".into();
        coordinator.publish_authoritative_restart_free_settings(edited);
        let current = coordinator.snapshot();
        let active = current.active.unwrap();
        assert_eq!(active.claude_dir, Some(PathBuf::from("/old")));
        assert_eq!(active.effective_port, 51000);
        assert_eq!(active.appearance_mode, AppearanceMode::Dark);
        assert_eq!(active.theme_pack, "paper");
    }

    #[test]
    fn serialized_apply_never_overlaps_and_generation_supersedes() {
        let coordinator = Arc::new(ApplyCoordinator::new(settings("/old", 4892)));
        let barrier = Arc::new(Barrier::new(3));
        let inside = Arc::new(AtomicU64::new(0));
        let overlaps = Arc::new(AtomicU64::new(0));
        let mut joins = Vec::new();
        for _ in 0..2 {
            let (c, b, i, o) = (
                coordinator.clone(),
                barrier.clone(),
                inside.clone(),
                overlaps.clone(),
            );
            joins.push(thread::spawn(move || {
                b.wait();
                c.with_serialized_apply(|| {
                    if i.fetch_add(1, Ordering::SeqCst) != 0 {
                        o.fetch_add(1, Ordering::SeqCst);
                    }
                    thread::sleep(Duration::from_millis(20));
                    i.fetch_sub(1, Ordering::SeqCst);
                });
            }));
        }
        barrier.wait();
        for join in joins {
            join.join().unwrap();
        }
        assert_eq!(overlaps.load(Ordering::SeqCst), 0);
        let old = coordinator.claim_generation();
        let new = coordinator.claim_generation();
        assert_ne!(old, new);
        assert_eq!(coordinator.generation().load(Ordering::SeqCst), new);
    }

    #[test]
    fn persisted_apply_restarts_once_but_appearance_never_restarts() {
        let temp = TempDir::new().unwrap();
        let source_a = temp.path().join("a");
        let source_b = temp.path().join("b");
        std::fs::create_dir_all(&source_a).unwrap();
        std::fs::create_dir_all(&source_b).unwrap();
        let store = SettingsStore::new(temp.path().join("config.toml"), temp.path().into());
        let initial = store.load();
        let coordinator = ApplyCoordinator::new(initial.clone());

        let mut appearance = initial.authored.clone();
        appearance.claude_dir = source_a.to_string_lossy().into_owned();
        appearance.appearance_mode = "dark".into();
        let restarts = AtomicU64::new(0);
        let first = coordinator
            .apply_settings(&store, &appearance, initial.revision.as_ref(), |_, _| {
                restarts.fetch_add(1, Ordering::SeqCst);
                Ok(PortChoice {
                    preferred_port: 4892,
                    effective_port: 4892,
                    fallback_used: false,
                })
            })
            .unwrap();
        // The source changed from the project default, so the first save is a
        // runtime transition.
        assert_eq!(first.status, ApplyStatus::Active);
        assert_eq!(restarts.load(Ordering::SeqCst), 1);

        let mut only_appearance = first.snapshot.authored.authored.clone();
        only_appearance.appearance_mode = "light".into();
        let second = coordinator
            .apply_settings(
                &store,
                &only_appearance,
                first.snapshot.authored.revision.as_ref(),
                |_, _| {
                    restarts.fetch_add(1, Ordering::SeqCst);
                    unreachable!("appearance-only save must not restart")
                },
            )
            .unwrap();
        assert_eq!(second.status, ApplyStatus::SavedNoRestart);
        assert_eq!(restarts.load(Ordering::SeqCst), 1);

        let mut only_shortcuts = second.snapshot.authored.authored.clone();
        only_shortcuts
            .shortcuts
            .iter_mut()
            .find(|entry| entry.command_id == "home")
            .unwrap()
            .bindings = vec!["Alt+Home".into()];
        let third = coordinator
            .apply_settings(
                &store,
                &only_shortcuts,
                second.snapshot.authored.revision.as_ref(),
                |_, _| unreachable!("shortcut-only save must not restart"),
            )
            .unwrap();
        assert_eq!(third.status, ApplyStatus::SavedNoRestart);
        assert_eq!(restarts.load(Ordering::SeqCst), 1);
        assert_eq!(
            third
                .snapshot
                .active
                .as_ref()
                .unwrap()
                .shortcuts
                .iter()
                .find(|entry| entry.command_id == "home")
                .unwrap()
                .bindings,
            ["Alt+Home"]
        );

        let mut source_switch = third.snapshot.authored.authored.clone();
        source_switch.claude_dir = source_b.to_string_lossy().into_owned();
        let fourth = coordinator
            .apply_settings(
                &store,
                &source_switch,
                third.snapshot.authored.revision.as_ref(),
                |_, effective| {
                    restarts.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(
                        effective.claude_dir,
                        Some(std::fs::canonicalize(&source_b).unwrap())
                    );
                    Err(RuntimeDiagnostic {
                        kind: RuntimeDiagnosticKind::GenerateFailed,
                        preferred_port: effective.preferred_port,
                        attempted_port: None,
                        message: "simulated".into(),
                    })
                },
            )
            .unwrap();
        assert_eq!(fourth.status, ApplyStatus::SavedNotActive);
        assert_eq!(restarts.load(Ordering::SeqCst), 2);
        assert_eq!(
            fourth.snapshot.active.unwrap().claude_dir,
            Some(std::fs::canonicalize(&source_a).unwrap())
        );
    }

    #[test]
    fn apply_coordinator_launch_boundary_publishes_ready_only_after_module_probe() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let marker = "generation-apply-boundary";
        let server = thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 4096];
                let count = stream.read(&mut request).unwrap();
                let request = String::from_utf8_lossy(&request[..count]);
                let path = request.split_whitespace().nth(1).unwrap_or_default();
                let (status, body) = match path {
                    DOCS_PATH => (
                        200,
                        format!(
                            "{SHELL_MARKER}<div data-zfb-island><script type=module src=/assets/islands.js>"
                        ),
                    ),
                    "/assets/islands.js" => (200, String::new()),
                    CLAUDE_PATH => (
                        200,
                        format!(
                            "data-ccresdoc-resource=\"claude\" data-ccresdoc-state=\"enabled\" {marker}"
                        ),
                    ),
                    CODEX_PATH => (
                        200,
                        format!(
                            "data-ccresdoc-resource=\"codex\" data-ccresdoc-state=\"disabled\" {marker}"
                        ),
                    ),
                    _ => (404, String::new()),
                };
                let written = stream.write_all(
                    format!(
                        "HTTP/1.0 {status} OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
                // probe_status closes a module entry after its status line, so
                // the rest of that response may be reset, as a real server sees.
                match written {
                    Err(error)
                        if path == "/assets/islands.js"
                            && matches!(
                                error.kind(),
                                std::io::ErrorKind::ConnectionReset
                                    | std::io::ErrorKind::BrokenPipe
                            ) => {}
                    other => other.unwrap(),
                }
            }
        });

        let temp = TempDir::new().unwrap();
        let source = temp.path().join("claude");
        std::fs::create_dir_all(&source).unwrap();
        let store = SettingsStore::new(temp.path().join("config.toml"), temp.path().into());
        let initial = store.load();
        let coordinator = ApplyCoordinator::new(initial.clone());
        let mut draft = initial.authored.clone();
        draft.claude_dir = source.to_string_lossy().into_owned();
        let probes = AtomicUsize::new(0);
        // `main.rs::launch` supplies this restart boundary in production. The
        // injected boundary keeps this test native and deterministic while
        // exercising the same coordinator -> readiness -> Ready transition.
        let result = coordinator
            .apply_settings(
                &store,
                &draft,
                initial.revision.as_ref(),
                |generation, effective| {
                    assert_eq!(generation, 1);
                    probes.fetch_add(1, Ordering::SeqCst);
                    assert_eq!(
                        probe_resource_readiness(
                            port,
                            ResourceSelection::from_effective(effective),
                            marker,
                            Duration::from_secs(1),
                        ),
                        ReadinessState::Ready
                    );
                    Ok(PortChoice {
                        preferred_port: effective.preferred_port,
                        effective_port: port,
                        fallback_used: effective.preferred_port != port,
                    })
                },
            )
            .unwrap();

        assert_eq!(result.status, ApplyStatus::Active);
        assert_eq!(result.snapshot.phase, RuntimePhase::Ready);
        assert_eq!(result.snapshot.effective_port(), Some(port));
        assert_eq!(probes.load(Ordering::SeqCst), 1);
        server.join().unwrap();
    }
}
