//! Portable runtime-content acceptance driver.
//!
//! Publishes one source revision into a writable app workspace through the
//! host's production code path (schema-v3 settings → candidate generation →
//! owned-tree promotion → search-index publication), then commits it. It is
//! driven by `scripts/probe-runtime-content.mjs`, which owns the native
//! `zfb dev` process and observes what the server publishes.
//!
//! Usage: runtime-content-driver <workspace> <config.toml> <home> <generation>
//! Prints one JSON object. Exit 0 = committed, 3 = publication failed and the
//! previous revision was kept, 2 = usage error.

use std::path::PathBuf;
use std::process::ExitCode;

use ccresdoc_host_domain::settings::SettingsStore;
use ccresdoc_host_domain::source_publication::{build_candidate, promote_and_publish};
use serde_json::json;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [workspace, config, home, generation] = args.as_slice() else {
        eprintln!("usage: runtime-content-driver <workspace> <config.toml> <home> <generation>");
        return ExitCode::from(2);
    };
    let Ok(generation) = generation.parse::<u64>() else {
        eprintln!("generation must be an unsigned integer");
        return ExitCode::from(2);
    };
    let workspace = PathBuf::from(workspace);
    let snapshot = SettingsStore::new(PathBuf::from(config), PathBuf::from(home)).load();
    let desired = snapshot.effective;

    let outcome =
        build_candidate(&workspace, &desired, generation, &|_| {}).and_then(|candidate| {
            let journal = promote_and_publish(&workspace, &candidate, "driver-backup")?;
            let summary = journal.summary();
            journal
                .commit()
                .map_err(|error| format!("backup cleanup failed: {error}"))?;
            Ok((
                candidate.marker.clone(),
                candidate.source_mounts.clone(),
                summary,
            ))
        });
    match outcome {
        Ok((marker, mounts, summary)) => {
            println!(
                "{}",
                json!({
                    "status": "committed",
                    "generation": generation,
                    "marker": marker,
                    "mounts": mounts,
                    "summary": summary,
                })
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            println!(
                "{}",
                json!({ "status": "failed", "generation": generation, "error": error })
            );
            ExitCode::from(3)
        }
    }
}
