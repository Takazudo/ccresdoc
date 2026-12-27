---
name: l-release
disable-model-invocation: true
description: "Prepare and publish a CCResDoc macOS release through the checked-in release contract, local producer, and publication workflow."
user-invocable: true
---

# Make a CCResDoc release

This is the complete project-local release procedure. It is autonomous by
default: `/l-release` prepares and publishes the next stable release after
all gates pass. It never builds or publishes a release while this skill is being
implemented or tested.

Invoke /l-release explicitly. The legacy alias accepts the same arguments.
--dry-run performs read-only planning and audit only, even with cancel or
--confirm. No checkout changes, draft, dispatch, install or publication.

Supported invocations are:

```text
/l-make-release
/l-make-release major
/l-make-release minor
/l-make-release patch
/l-make-release --confirm [major|minor|patch]
/l-make-release cancel
```

The optional component forces that stable semver component. With no component,
the level is inferred from commits. `--confirm` is a human gate and a
draft-only mode: show the proposed version and body before any mutation,
continue only after an explicit confirmation, then prepare and verify the
unpublished draft and stop without dispatching the publication workflow. A
declined confirmation makes no repository or GitHub mutation. A later normal
invocation recognizes the exact matching draft and resumes from it; it does not
try to infer a new release from the now-empty tag range.

`cancel` is the only invocation that removes state. It can remove only a
verified unpublished matching draft. It never guesses that an existing tag was
created by that draft, never deletes a tag automatically, never deletes a
published Release, and never rewrites shared history.

## Authorities and invariants

Use the repository helpers as the authorities. Do not duplicate the build,
asset, checksum, or publication logic in ad-hoc commands:

- `scripts/release-contract.mjs` is the version and artifact-name contract.
  Its synchronized application-version sources are exactly
  `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml`, and `Cargo.lock`.
- `scripts/build-macos-release.sh --upload <tag>` is the local macOS arm64
  producer and the only supported upload path. It creates the exact pair under
  `release-artifacts/`, verifies the mounted DMG and nested signatures, and
  updates an existing draft only. It never creates or publishes a Release.
- `.github/workflows/ci.yml` is the ordinary push CI gate.
- `.github/workflows/release.yml` is the fail-closed validator/publisher. Its
  dispatch inputs are `tag`, `target_sha`, `request_id`, `receipt`, and
  `validation_only`; its only dispatch ref is `main`. GitHub hides draft Releases
  from tokens without push access, so the validation job needs
  `contents: write` even though it performs no Release mutation; the
  publication job owns the workflow's only Release `PATCH`.
- `scripts/release-publication.mjs` is the publication snapshot validator used
  by the workflow. Do not weaken its exact tag, target, CI, draft, asset, or
  checksum requirements.

Every mutation below has a checked precondition. Stop on a conflict, an
ambiguous API response, a changed SHA, an unexpected asset, or a failed gate.
Never use `git reset`, `git push --force`, `git push --force-with-lease`,
`git commit --amend`, or an unbounded delete. Do not use `gh release delete` on
an object that has not first been proved to be the exact draft being canceled.

## 1. Preflight the release machine and `main`

Run from the repository root in a trusted shell with `set -euo pipefail`.
The producer itself enforces the first two checks, but the skill must fail
before doing any other release work when they are not true:

```bash
test "$(uname -s)" = "Darwin"
test "$(uname -m)" = "arm64"
for tool in cargo pnpm node git gh hdiutil codesign lipo shasum find readlink stat open curl lsof osascript; do
  command -v "$tool" >/dev/null || exit 1
done
test -x /usr/libexec/PlistBuddy
gh auth status
repo="$(gh repo view --json nameWithOwner --jq .nameWithOwner)"
```

Inspect clean checkout, origin, authority, rules, outstanding Mac blockers,
active branches, PRs, drafts, tags and runs before any writes. Capture exact
remote main and develop SHAs and last verified delivery per destination.
For --confirm use read-only remote comparisons through confirmation.
Find the existing round first, including merged PRs awaiting delivery or
sync. Resume through l-release-recover if incomplete. A prior completed
release is a baseline for new work, a no-op for a retry. Stop on ambiguity.

For a requested new round inspect main...develop and the prospective merged
tree against last delivered contents. List included work and stop on extras
for narrow requests. Run .agents/skills/l-release-audit/SKILL.md now and
again after edits. Record ship or skip per target with reasons. Only macOS
arm64 GitHub Release ships here. Skip publication and version edits for
internal-only changes. Respect existing human checks, approval and merge
authority and docs/architecture/verification-matrix.md. Never infer consent
to release from a normal PR, sync, label or marker.

After sections 2 and 3 and authorization (including --confirm if requested), serialize
by repository and destination. Atomically create the single remote branch
release/macos-arm64 at frozen main via GitHub create-ref, without updating
an existing ref. On conflict locate its ledger and coalesce, never compete
or take over. Retain the claim through sync. Keep a durable ledger in the
release PR and private producer records with owner, scope, frozen refs,
previous delivery, version, decision, approvals, PR/check/dispatch IDs,
accepted SHA, draft ID, asset IDs, sizes and digests, publication and sync
results. Recheck remote ownership before each write. If automatic branch
deletion occurs, the incomplete PR ledger still blocks a new round.

Fetch and verify main unchanged. Switch to the claimed branch from that
main and run `git merge --no-ff "$frozen_develop_sha"`. Never merge a moving
tip. Keep later work on develop. Stop on conflicts. Reconcile the candidate
with the audited proposal. Repair affected docs and notes, regenerate
derived files and commit separately before section 4. Choose semver by
combined compatibility including behavior and migrations. Resolve conflicts
with explicit component or commit inference before proceeding.

Read the synchronized contract from verified main before determining a target and re-read it on the candidate. The JSON output
is authoritative; do not read a second version source to override it.

```bash
contract_json="$(node scripts/release-contract.mjs check --root . --json)"
version="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).version)' "$contract_json")"
tag="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).tag)' "$contract_json")"
artifact_name="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).artifactName)' "$contract_json")"
checksum_name="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).checksumName)' "$contract_json")"
artifact_path="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).artifactPath)' "$contract_json")"
checksum_path="$(node -e 'process.stdout.write(JSON.parse(process.argv[1]).checksumPath)' "$contract_json")"
```

The helper must succeed and report one strict `MAJOR.MINOR.PATCH` version. The
artifact contract must remain exactly:

```text
CCResDoc_<semver>_aarch64.dmg
CCResDoc_<semver>_aarch64.dmg.sha256
release-artifacts/<those exact names>
```

Keep the original verified local pair and receipt through delivery.
Never delete or rebuild it on resume. Stop for stale or unknown files.

Before a bump, run all deterministic release-flow tests while the repository
is still at its current version:

```bash
node --test scripts/release-contract.test.mjs scripts/release-publication.test.mjs scripts/release-flow-integration.test.mjs
```

After any version change, run the contract check and the same complete test set
again. The real-repository assertion derives the synchronized stable version,
so a valid release bump must keep every release-flow test green.

## 2. Enumerate only stable tags and Releases

Fetch tags before this step. Treat a tag as stable only when its complete name
matches this exact regular expression:

```text
^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$
```

Enumerate remote tag refs with `git ls-remote --tags origin`, strip the
`refs/tags/` prefix and an optional `^{}` peel suffix, deduplicate, and apply
that expression. For each retained tag, preserve the object and peeled SHA
information. Enumerate Releases through the paginated API, filter
`.tag_name` with the same expression, and retain their draft/published state,
target, prerelease flag, latest flag, URL, database ID, and asset names. Do not
use an unfiltered `gh release list` result to choose a version. `_attachments`
and every other non-semver tag or Release are ignored completely, including
when deciding whether this is the first release.

A useful inspection shape is:

```bash
git ls-remote --tags origin "refs/tags/*" "refs/tags/*^{}"
gh api --paginate --slurp "repos/$repo/releases?per_page=100"
```

The first command can return two lines for an annotated tag. Classify the
remote tag as `absent`, `lightweight`, or `annotated`:

- zero matching ref lines: `absent`, with both object and peeled SHA null;
- one line: `lightweight`, where object SHA equals peeled SHA; and
- two lines: `annotated`, with distinct object and peeled SHAs.

Any other shape is ambiguous and stops the release. If a tag exists, its peeled
SHA must equal the intended commit SHA. A tag conflict is never repaired by
deleting or moving the tag.

## 3. Determine the version, range, and notes

For a retry first recover the original accepted merge SHA from the destination
ledger and verify it against the merged PR, both ordered parents (approved
base and head), frozen develop ancestry and approved tree. Inspect the
Release for the original ledger tag using the contract at that merge. An exact draft whose
tag, target, and synchronized source version all agree is a resumable release;
reuse it and skip inference. An exact published Release is handled as an
idempotent completed release only after the final-state checks in section 9.
Any conflicting draft, published Release, duplicate API match, prerelease, or
target mismatch stops.

For a new round or if no resumable Release exists, use the following cases.

### Interrupted release-bump recovery

Before inferring another version, compare the synchronized current version with
the highest retained stable tag. If the current version is numerically greater,
resume it only when all of these facts prove an interrupted release run:

- there is no published or draft Release for the current contract tag;
- the ledger tag is absent or peels exactly to the original accepted merge SHA;
- exactly one commit after the latest stable tag has subject
  `chore: release v<current-version>` and changes exactly `Cargo.lock`,
  `src-tauri/Cargo.toml`, and `src-tauri/tauri.conf.json`;
- reading each of those three files at that commit yields the current version;
  and
- no later commit changes any application-version authority.

Require the original ledger and merged PR evidence above, including
the bump commit in the approved head. Bind target_sha only to that accepted
merge SHA and the notes range to `<latest-stable-tag>..<accepted-merge-sha>`.
Verify remote main and clean checkout still equal target_sha before any
delivery write. Park on divergence, even for a later CI fix or unchanged
version. Never retarget the interrupted round to a newer main. If the bump
is still in an unmerged PR, resume only its review with fresh evidence.
Missing or ambiguous evidence stops recovery. Preserve the original version,
tag, scope and permissions. Skip set-version and continue at exact push CI.
Never guess a new version and never infer another component and bump twice.

Stop if the synchronized version is lower than the highest stable tag. If it equals it
for a new round, use the normal new-release rules below.

### Initial release

When there is no retained stable tag and no retained stable Release, the
synchronized version must be exactly `0.1.0`. The target is `v0.1.0`, with the
current clean `main` SHA, and **do not call `set-version` or fabricate a bump
commit**. An existing `v0.1.0` tag is allowed only when it peels to that exact
SHA; an absent tag is allowed until draft creation. The first-release notes are
independent of `_attachments`: use the repository's own history from the root
through the target commit, not a prior tag, generated notes, or a Release-list
ordering.

### Later stable release

Choose the highest retained stable semver tag by numeric semver ordering. If a
stable Release exists without its corresponding remote tag, stop as an
inconsistent state. Outside the proven interrupted-bump recovery above, the
synchronized current version must equal the latest tag version before a new
bump; otherwise stop rather than guessing which version is authoritative.
Define the non-empty range explicitly as:

```text
<latest-stable-tag>..<frozen-candidate-sha>
```

Reject an empty range (`git rev-list --count <range>` must be greater than
zero). Inspect every commit in that range, including its subject and body:

- breaking change: a conventional header with `!` before `:`, or a footer
  containing `BREAKING CHANGE:` or `BREAKING-CHANGE:`;
- feature: a subject beginning `feat:` or `feat(<scope>):`; and
- other: every remaining commit.

Without an explicit component, breaking changes infer `major`; otherwise any
feature infers `minor`; otherwise infer `patch`. An explicit `major`, `minor`,
or `patch` overrides that inference but never bypasses the non-empty-range,
clean-main, CI, or state checks. Calculate the next stable version with
integer semver arithmetic: major is `(M+1).0.0`, minor is `M.(m+1).0`, and
patch is `M.m.(p+1)`.

Print the proposed current version, target version/tag, target SHA, selected
level and reason, range, and categorized commit list. Build the body in a
temporary file before any version mutation. Use a real file, not escaped inline
newlines; for example, the file should contain headings such as:

```text
## Changes

### Breaking changes
...

### Features
...

### Fixes and other changes
...
```

Create that file in a narrowly scoped temporary location and require it to be
non-empty before continuing:

```bash
body_file="$(mktemp "${TMPDIR:-/tmp}/ccresdoc-release-notes.XXXXXX")"
trap 'rm -f "$body_file"' EXIT
test -s "$body_file"
```

Include each commit once. For the initial release use the root-to-target commit
list. For later releases use only `git log --reverse <latest-stable-tag>..<target
SHA> ...`; the explicit latest stable tag is the range boundary. Preserve the
body file until a draft is created or the run is canceled, and clean up only
that temporary file on exit.

With `--confirm`, show the complete proposal and body now and ask for an
explicit confirmation. Do not mutate version files, Git, Releases, tags, or
assets before that confirmation. If confirmed, continue through draft creation,
local build/upload, and exact draft verification, then stop with the draft
unpublished. Do not dispatch `.github/workflows/release.yml` in this mode.

## 4. Bump only through the shared contract

For a later release, after the proposal is accepted, update all three version
authorities atomically through the helper:

```bash
node scripts/release-contract.mjs set-version "$target_version" --root . --json
node scripts/release-contract.mjs check --root . --json
```

The check must report the proposed version, tag, and exact artifact names. With
the repository initially clean, the only changed paths must be:

```text
Cargo.lock
src-tauri/Cargo.toml
src-tauri/tauri.conf.json
```

Before staging, assert that the clean-start diff contains exactly those three
paths and no untracked release input:

```bash
changed_paths="$(git diff --name-only | sort | awk 'BEGIN { first=1 } { if (!first) printf " "; printf "%s", $0; first=0 }')"
test "$changed_paths" = "Cargo.lock src-tauri/Cargo.toml src-tauri/tauri.conf.json"
test -z "$(git ls-files --others --exclude-standard)"
```

Run `git diff --check` and all three release-flow test files. Commit those three
version files together with a clear release-bump message, then record the full
SHA:

```bash
git add Cargo.lock src-tauri/Cargo.toml src-tauri/tauri.conf.json
git commit -m "chore: release v<target-version>"
target_sha="$(git rev-parse HEAD)"
test -z "$(git status --porcelain=v1)"
test "$target_sha" = "$(printf '%s' "$target_sha" | tr '[:upper:]' '[:lower:]')"
test "$(git diff-tree --no-commit-id --name-only -r HEAD | sort | awk 'BEGIN { first=1 } { if (!first) printf " "; printf "%s", $0; first=0 }')" = "Cargo.lock src-tauri/Cargo.toml src-tauri/tauri.conf.json"
```

Do not include notes, artifacts or unrelated changes in the version commit.
For every new round push only the claimed branch normally. Open a PR to
main. On every head or base change including bot edits discard evidence,
reconcile scope and re-audit the entire final diff, regenerate notes and
rerun tests. Require current independent review, pnpm b4push and all required
checks including Frontend published-toolchain gates, Rust checks and
Host crate (macOS arm64) from CI on that exact pair. No skipped, stale or
pending jobs. Recheck refs immediately before authorized normal merge
(no squash or rebase). If authority is missing hand off and stop.
Verify merged PR and both parents, tree and frozen ancestry. Switch to
clean main, fast-forward only to the verified merge SHA and bind target_sha
to it. Re-read section 1 contract and actual final notes before proceeding.

## 5. Require exact push CI

Before creating or preparing a draft, prove that the ordinary `CI` workflow ran
from a `push` of `main` at `target_sha` and completed successfully. Recheck
that `git rev-parse HEAD` and `git ls-remote origin refs/heads/main` still equal
that SHA. Find a run only through the workflow endpoint, filter to
`event=push`, `head_branch=main`, `head_sha=target_sha`, and `name=CI`, and
choose the newest `(run_attempt, id)` pair. If it has not appeared yet, park and resume by ID; do not watch a run selected only by branch or by recency.

The essential API query is:

```bash
gh api --method GET "repos/$repo/actions/workflows/ci.yml/runs" \
  -f branch=main -f event=push -f head_sha="$target_sha" -f per_page=100
```

Once the exact numeric run ID is found, inspect that ID and require success, parking until complete:

```bash
gh api "repos/$repo/actions/runs/$ci_run_id"
```

The final object must say `name=CI`, `event=push`, `head_branch=main`,
`head_sha=target_sha`, `status=completed`, and `conclusion=success`. A failed,
canceled, missing, or SHA-mismatched run stops before any draft is created.
Verify the individual jobs too before creating a draft:

```bash
gh api "repos/$repo/actions/runs/$ci_run_id/jobs?per_page=100" |
  TARGET_SHA="$target_sha" node scripts/agent-workflows/delivery.mjs
```

## 6. Resolve the draft and tag state

Re-read both the exact tag refs and the exact Release object after CI. Query the
Release by tag through the API and distinguish a genuine 404 (absent) from
authentication or API errors. Never treat an error as absence. Require at most
one Release object for the exact tag.

Use this state matrix; every non-matching state is a conflict that stops:

| Tag | Release | Action |
| --- | --- | --- |
| absent | absent | Create a draft with `--target "$target_sha"`; do not require the tag to exist first. |
| absent | exact draft | Reuse only if its target resolves to `target_sha`; re-read after any API race. |
| exact lightweight/annotated | absent | Create the draft only if its peeled SHA is `target_sha`. |
| exact lightweight/annotated | exact draft | Reuse it; never recreate or move the tag. |
| conflict/ambiguous | any | Stop; do not delete, move, or overwrite the tag or Release. |
| exact tag | published | Verify the complete final state; never delete or edit it. |

An exact draft must have `tagName="$tag"`, `targetCommitish` resolving to the
full `target_sha`, `draft=true`, and `prerelease=false`. On creation use the
notes file and an explicit target; do not use generated notes or inline
escaped-newline arguments:

```bash
gh release create "$tag" \
  --draft \
  --title "$tag" \
  --target "$target_sha" \
  --notes-file "$body_file"
```

Do not pass `--verify-tag` in the absent-tag branch: the publisher explicitly
allows an absent tag and validates the post-creation tag state. After create,
re-fetch the tag refs and Release object and require the exact draft identity.
Capture its database ID for later retry checks.

## 7. Produce and verify the exact asset pair

On clean accepted main on the same arm64 Mac, produce locally once:

```bash
bash scripts/build-macos-release.sh
```

Record producer success, accepted SHA, tag, exact draft ID, sizes and
SHA-256 of each file independently. Keep that receipt outside the checkout.
Only for an empty matching draft, upload that verified pair without rebuilding:

```bash
bash scripts/build-macos-release.sh --upload "$tag" --reuse "$target_sha" "$release_id" "$dmg_sha" "$checksum_sha"
```

On recovery compare both files with the original receipt. If already
uploaded, compare both downloaded digests, IDs and sizes with recorded
evidence and skip upload. Never use --clobber on recovery. Stop for a
partial pair, missing evidence, extra assets or changed identity. The
workflow requires the entire Release asset inventory to be exactly these two
names:

```text
CCResDoc_<version>_aarch64.dmg
CCResDoc_<version>_aarch64.dmg.sha256
```

Re-read the Release and verify the two assets are `uploaded`, have their
expected byte sizes and SHA-256 digests, and are the only assets. Download the
checksum and DMG to a fresh narrowly scoped temporary directory and run:

```bash
gh release view "$tag" --json url,databaseId,isDraft,isPrerelease,tagName,targetCommitish,assets
(cd "$verify_dir" && shasum -a 256 -c "$checksum_name")
```

The checksum must be one lowercase GNU-compatible line naming the exact DMG.
For normal publication first dispatch validation_only=true with its own
unique ID as in section 8. Require successful exact validation, compare
the same draft and asset IDs and digests again before publication. Never
dispatch either mode with --confirm.

## 8. Publish only the exact watched run

After the draft and pair pass all checks, a normal invocation dispatches the
checked-in publication workflow. Generate a fresh, unique request ID for every
dispatch; never reuse one from a previous attempt:

```bash
request_id="l-make-release-${tag#v}-$(node -e 'process.stdout.write(require("node:crypto").randomUUID())')"
```

Recheck `main` is still `target_sha`, then dispatch with the exact tag and SHA,
an explicit production ref, and the required boolean value:

```bash
receipt="$release_id:$artifact_id:$checksum_id:$dmg_sha:$checksum_sha"
gh workflow run release.yml \
  -f receipt="$receipt" \
  --ref main \
  -f tag="$tag" \
  -f target_sha="$target_sha" \
  -f request_id="$request_id" \
  -f validation_only=false
```

The workflow's run name is the stable correlation key:

```text
Release <tag> @ <target_sha> [<request_id>]
```

Capture a returned URL if the CLI provides one. Otherwise inspect Release runs once and park unless one run has exactly that display/run name, exact
`target_sha`, `event=workflow_dispatch`, and `head_branch=main`; extract its
numeric database ID. A run selected by tag alone, branch alone, or latest-run
ordering is not acceptable. Inspect that exact ID and require success, parking until complete:

```bash
gh run view "$release_run_id" --json status,conclusion,headSha,event,headBranch,displayTitle,url
```

If the run fails, inspect the exact run and then inspect the Release state.
The expected recovery is to reuse the exact draft after resolving the reported
failure; do not dispatch a different SHA or delete a published Release. The
workflow itself revalidates `main`, CI, tag peel, draft identity, exact asset
IDs, checksum contents, and the pre/post publication state before making its
single publish mutation.

`--confirm` stops before this section. It reports a verified draft URL and
unpublished state; no publication workflow run is created.

## 9. Verify and report the live Release

After a successful exact workflow run, query the live Release by the exact tag
and require all of the following:

- `draft=false`, `prerelease=false`, and the Release is Latest;
- `tagName="$tag"` and `targetCommitish` is the full `target_sha`;
- the remote tag is present and peels to `target_sha` (report the peeled SHA);
- the complete asset inventory is exactly the DMG and its `.sha256`; and
- the downloaded checksum verifies the downloaded DMG with
  `shasum -a 256 -c`.

Report the live Release URL, tag and peeled SHA, target SHA, both exact asset
names, the checksum digest, and the producer's signing result. The expected
producer result is ad-hoc signing and the explicit
`gatekeeper=not-asserted-ad-hoc-signature` status. This is Apple Silicon-only
distribution. It is not Developer ID signed and is not notarized; explain that
Gatekeeper may require right-click **Open** on first launch or approval in
**System Settings → Privacy & Security**. Do not describe this workflow as
supporting Developer ID, notarization, or additional architectures.

If the exact published state already existed when a retry began, this same
verification is a successful no-op. If any published field, peeled SHA, asset
name, asset count, or checksum conflicts, stop and preserve it; never delete or
rewrite a published Release or tag.

Compare final downloaded bytes against both original digests. Record
changed-path smoke and each target outcome. After verified delivery or
approved skip, open a sync PR merging main into current develop, preserve
concurrent commits, require fresh checks and review and verify ancestry.
Never publish during sync. Record completion before releasing the claim.

## Cancel and safe recovery

`/l-make-release cancel` begins by repeating preflight, reading the current
contract, and resolving the exact current tag and Release. It is not a general
cleanup command.

1. If the Release is absent, report that there is nothing to cancel. Do not
   guess another tag.
2. If it is published, or if its tag/target/prerelease state is not an exact
   match, stop without deletion. A published Release is never cancelable.
3. If it is an exact draft, prove `draft=true`, `prerelease=false`, exact
   `tagName`, exact target SHA, and an unambiguous tag peel (absent or exact
   target as permitted by the state matrix). Record the Release database ID.
4. Delete only that verified draft by its recorded Release ID, then verify the
   Release is gone. Do not delete a remote tag automatically: a separate cancel
   invocation cannot prove whether an existing exact tag predated the draft.
   If a tag remains, report its peeled SHA for explicit manual review:

   ```bash
   gh api --method DELETE "repos/$repo/releases/$release_id"
   git ls-remote --tags origin "refs/tags/$tag" "refs/tags/$tag^{}"
   ```

   Re-query the Release after deletion and stop if it is not absent or if any
   published association appears.
5. Only when the remote release tag is absent, if the release bump commit is
   still `HEAD` and there are no commits above it, prove this from the commit's
   exact three changed version paths and the current contract before reverting.
   Create a new revert commit with
   `git revert --no-edit <bump-sha>`, on a fresh branch and submit a reviewed
   corrective PR with full gates to main. Never reset, amend, or force-push.
6. If the exact tag remains or any later commit exists above the bump, leave
   history and version files intact. Report that only the verified draft was
   canceled; do not delete an ambiguously owned tag or revert later work.

If deletion or the guarded revert push fails, stop and report the exact state
for manual recovery. A local revert commit is not permission to force-push.
After cancel, verify there is no matching draft and no accidentally published
Release; leave and report any exact remaining tag instead of deleting it.
