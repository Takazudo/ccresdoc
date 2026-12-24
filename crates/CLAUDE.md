# crates/ — CCResDoc Rust workspace

- `ccresdoc-claude-md` — built-in (Claude Code, Codex) and custom source
  generators plus watchers that emit zudo-doc MDX. `src-tauri` uses it in-process.
- `ccresdoc-host-domain` — compiles the Tauri-free host modules from
  `src-tauri/src/` through `#[path]` so their tests run on any Linux host
  (CI, b4push). Never packaged. Its `examples/runtime-content-driver.rs` backs
  `scripts/probe-runtime-content.mjs`.

## ccresdoc-claude-md rules

- Generation and watching live in Rust, not a zfb prebuild step, because zfb's
  `extraWatchPaths` does not re-run `preBuild`.
- The CLAUDE.md walk is scoped to the configured Claude root; `project_root = $HOME`
  is rejected (`GenerateError::ProjectRootTooBroad`).
- Symlinks are not followed (skills contain symlinks), except the direct entry
  under a Codex `skills/` directory.
- Regenerations are serialized so two never write the same MDX concurrently.
- The content contract the output must satisfy is in `app/CLAUDE.md`.
- Tauri owns the source manifest, promotion, rollback and readiness; this crate
  owns per-source generation and watchers.

## ccresdoc-host-domain rules

- The compiled host modules must stay free of Tauri imports. Keep `html5ever`
  at the same version as `src-tauri`.
- This is runtime-policy coverage only; WKWebView, FSEvents, native command
  delivery and packaged processes stay with the macOS acceptance gates.

## Source publication contract

- A revision is *committed* when `promote_and_publish` returns `Ok`: owned
  mounts, `.ccresdoc-owned-sources.json` and `public/docs/search-index.json`
  then describe the same candidate marker. The host is the only writer of the
  search index; zfb only reads it.
- A kept mount is promoted file by file (changed documents rewritten in place,
  same inode) so `zfb dev` can take its content fast path without an SSR
  rebundle. Swapping the whole directory held requests and once served `/docs/`
  as a transient 404. New, retired or re-owned mounts still swap directories.
- Within a kept mount, removals apply first so case-only renames and
  file/directory swaps never collide on a case-insensitive volume; then
  creations, then rewrites. Each change is journaled before its destructive
  write, and the marker and search index advance only after the documents.
- A new directory inside a kept mount is built with all its files in the
  transaction's staging area and renamed in once, never over an existing path;
  it is journaled right after the rename. Creating it in place let zfb on Linux
  tick on the directory before its file existed, so the first `page` event after
  the commit still answered 404 for the new page. The rename does not put the
  directory, the rewrites and the search index in one zfb tick.
- A committed revision is *published* at zfb's first SSE `page` event after the
  commit. Probes fetch each URL once after that event, never with sleeps or
  retry loops.
