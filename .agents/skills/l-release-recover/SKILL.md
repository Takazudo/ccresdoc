---
name: l-release-recover
description: Resume incomplete verified release steps by PR, run or version.
disable-model-invocation: true
---

Require explicit invocation with PR, run or version. Read
`.agents/skills/l-release/SKILL.md` and restore its single destination ledger
from remote branch/PR history, run attempts, latest checks, approvals,
Release ID, target, peeled tag and downloaded asset evidence. Match original
authorization, confirm mode, frozen SHAs, channel, version, producer receipt
and both digests. If evidence disagrees or permission is missing, stop.
Re-query unknown publication status once then park. Never infer absence.

For interrupted bumps recover the original accepted merge SHA from the
ledger. Verify the PR merge and ordered parents against the approved base
and head. Before delivery require exact main equality. Park on divergence,
including unrelated newer commits, even if the version is unchanged.
An unmerged round returns to PR review only.

Resume only the first incomplete authorized step and revalidate thereafter.
Retry transient failed checks at most twice at unchanged head and base.
Re-audit bot commits. Source repairs need fresh tests and reviewed PR
(corrective PR after merge). Never move tags, rebuild a recorded pair,
republish or overwrite assets. For a complete published Release verify only.
If sync alone failed retry just the sync PR against current develop.
