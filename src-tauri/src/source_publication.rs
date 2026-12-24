//! Tauri-free source publication: candidate generation, owned-tree promotion
//! and search-index publication. The host's launch and watcher paths and the
//! portable runtime-content acceptance driver share this exact code.
//!
//! Publication contract: a source revision is *committed* when
//! [`promote_and_publish`] returns `Ok`. At that point the owned mounts,
//! private ownership manifest and `public/docs/search-index.json` all describe
//! the same candidate, identified by its generation marker. The host is the
//! sole owner of the search index; the dev server only reads it per request.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use ccresdoc_claude_md::{generate_source, SourceFormat, SourceRule, SourceSpec};

use crate::runtime::{self, ManagedSourceJournal};
use crate::search_index_publication::publish_search_index;
use crate::settings::{EffectiveSettings, EffectiveSource, PublicFormat, RuleSnapshot};

pub const OWNED_SOURCES_MANIFEST: &str = ".ccresdoc-owned-sources.json";
const TRANSITIONS_DIR: &str = ".ccresdoc-resource-transitions";

#[derive(Debug)]
pub struct CandidateTree {
    pub root: PathBuf,
    pub marker: String,
    pub source_mounts: BTreeMap<String, String>,
    pub counts: runtime::ResourceCounts,
}

impl Drop for CandidateTree {
    fn drop(&mut self) {
        let _ = runtime::remove_exact(&self.root);
        if let Some(parent) = self.root.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

pub fn docs_dir(workspace: &Path) -> PathBuf {
    workspace.join("src").join("content").join("docs")
}

/// Generate a complete selected-resource candidate away from the served docs
/// tree. Disabled paths are never dereferenced or passed to a generator.
pub fn source_spec(source: &EffectiveSource) -> SourceSpec {
    let rule = match &source.rules {
        RuleSnapshot::ClaudeCode { .. } => SourceRule::ClaudeCode,
        RuleSnapshot::Codex { .. } => SourceRule::Codex,
        RuleSnapshot::Custom {
            format,
            include,
            exclude,
            ..
        } => SourceRule::Custom {
            format: match format {
                PublicFormat::Markdown => SourceFormat::Markdown,
                PublicFormat::Code => SourceFormat::Code,
                PublicFormat::Skill => SourceFormat::Skill,
            },
            include: include.clone(),
            exclude: exclude.clone(),
        },
    };
    SourceSpec {
        id: source.id.clone(),
        label: source.label.clone(),
        root: source.root.clone(),
        scan_root: source.scan_root.clone(),
        mount: source.mount.clone(),
        rule,
    }
}

/// Build every enabled source into an isolated candidate. The app-owned
/// management article is checked in and never part of this generated tree.
pub fn build_candidate(
    workspace: &Path,
    desired: &EffectiveSettings,
    generation: u64,
    log: &dyn Fn(&str),
) -> Result<CandidateTree, String> {
    let marker = runtime::transition_marker(generation)
        .map_err(|error| format!("create transition marker: {error}"))?;
    let root = workspace
        .join(TRANSITIONS_DIR)
        .join(format!("candidate-{marker}"));
    runtime::remove_exact(&root).map_err(|error| format!("clear candidate: {error}"))?;
    fs::create_dir_all(&root).map_err(|error| format!("create candidate: {error}"))?;
    let mut candidate = CandidateTree {
        root,
        marker,
        source_mounts: BTreeMap::new(),
        counts: runtime::ResourceCounts::default(),
    };
    for source in &desired.sources {
        let spec = source_spec(source);
        let report =
            generate_source(&spec, &candidate.root, &candidate.marker).map_err(|error| {
                format!(
                    "source '{}' candidate generation failed: {error}",
                    source.id
                )
            })?;
        candidate
            .counts
            .source_pages
            .insert(report.source_id.clone(), report.pages);
        candidate
            .source_mounts
            .insert(report.source_id.clone(), report.mount.clone());
        log(&format!(
            "launch[{generation}]: source {} mount={} pages={}",
            report.source_id, report.mount, report.pages
        ));
    }
    Ok(candidate)
}

/// Restore the previous owned source tree and refresh search from the
/// restored private manifest even when rollback itself reports an error.
pub fn rollback_source_and_republish(
    journal: ManagedSourceJournal,
    workspace: &Path,
    docs_dir: &Path,
) -> Result<(), String> {
    let rollback = journal
        .rollback()
        .map_err(|error| format!("source-tree restore failed: {error}"));
    let publication = publish_search_index(workspace, docs_dir)
        .map_err(|error| format!("restored search-index publication failed: {error}"));
    match (rollback, publication) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(restore), Err(publication)) => Err(format!("{restore}; {publication}")),
    }
}

/// Promote `candidate` over the owned mounts and publish the matching search
/// index. On search failure the previous tree and index are restored. The
/// returned journal keeps the backup until the caller commits or rolls back.
pub fn promote_and_publish(
    workspace: &Path,
    candidate: &CandidateTree,
    backup_prefix: &str,
) -> Result<ManagedSourceJournal, String> {
    let docs_dir = docs_dir(workspace);
    let backup = workspace
        .join(TRANSITIONS_DIR)
        .join(format!("{backup_prefix}-{}", candidate.marker));
    let journal = ManagedSourceJournal::promote(
        &docs_dir,
        &candidate.root,
        &backup,
        &workspace.join(OWNED_SOURCES_MANIFEST),
        &candidate.source_mounts,
    )
    .map_err(|error| format!("publication failed: {error}"))?;
    if let Err(error) = publish_search_index(workspace, &docs_dir) {
        return Err(format!(
            "search publication failed: {error}; {}",
            rollback_source_and_republish(journal, workspace, &docs_dir)
                .err()
                .unwrap_or_default()
        ));
    }
    Ok(journal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(workspace: &Path, marker: &str, files: &[(&str, &str)]) -> CandidateTree {
        let root = workspace.join(TRANSITIONS_DIR).join(marker);
        for (relative, body) in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        }
        CandidateTree {
            root,
            marker: marker.into(),
            source_mounts: BTreeMap::from([("source-a".into(), "notes".into())]),
            counts: runtime::ResourceCounts::default(),
        }
    }

    #[test]
    fn search_failure_after_a_directory_install_restores_documents_manifest_and_index() {
        let temp = tempfile::tempdir().unwrap();
        let workspace = temp.path();
        let landing = "---\ntitle: Notes\n---\n\nfirst\n";
        let first = candidate(workspace, "first", &[("notes/index.mdx", landing)]);
        promote_and_publish(workspace, &first, "backup")
            .unwrap()
            .commit()
            .unwrap();
        let manifest = workspace.join(OWNED_SOURCES_MANIFEST);
        let index = workspace.join("public/docs/search-index.json");
        let manifest_before = fs::read(&manifest).unwrap();
        let index_before = fs::read(&index).unwrap();

        let second = candidate(
            workspace,
            "second",
            &[
                ("notes/index.mdx", "---\ntitle: Notes\n---\n\nsecond\n"),
                ("notes/fresh/page.mdx", "no frontmatter"),
            ],
        );
        let error = promote_and_publish(workspace, &second, "backup").unwrap_err();
        assert!(error.contains("search publication failed"), "{error}");
        let notes = docs_dir(workspace).join("notes");
        assert_eq!(
            fs::read_to_string(notes.join("index.mdx")).unwrap(),
            landing
        );
        assert!(!notes.join("fresh").exists());
        assert_eq!(fs::read(&manifest).unwrap(), manifest_before);
        assert_eq!(fs::read(&index).unwrap(), index_before);
    }
}
