import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

export const required = [
  "Frontend published-toolchain gates",
  "Rust checks",
  "Host crate (macOS arm64)",
];

function successfulJobs(jobs) {
  return required.map((name) => {
    const matches = jobs.filter((job) => job.name === name);
    assert.equal(matches.length, 1, name);
    assert.equal(matches[0].status, "completed", name);
    assert.equal(matches[0].conclusion, "success", name);
    return matches[0];
  });
}

// Main push runs have a single target, distinct from the pre-merge PR pair.
export function gates(jobs, target) {
  assert.match(target, /^[a-f0-9]{40}$/);
  for (const job of successfulJobs(jobs))
    assert.equal(job.head_sha, target, job.name);
}

if (import.meta.main)
  gates(JSON.parse(readFileSync(0, "utf8")).jobs, process.env.TARGET_SHA);

// The ledger's original merge must agree with the remote PR and live main.
// baseSha is the PR base before merge, not today's main tip.
export function verifyRound(round, live) {
  const { head, baseSha, accepted, frozen } = round;
  for (const sha of [head, baseSha, accepted, frozen])
    assert.match(sha, /^[a-f0-9]{40}$/);
  assert.equal(live.head, head);
  assert.equal(live.baseSha, baseSha);
  assert.equal(live.main, accepted);
  assert.equal(live.merge.sha, accepted);
  assert.deepEqual(live.merge.parents, [baseSha, head]);
  assert.equal(live.merge.frozen, frozen);
  assert.equal(round.approval.approved, true);
  assert.equal(round.authorization.allowed, true);
  for (const evidence of [
    round.approval,
    round.authorization,
    ...successfulJobs(round.jobs),
  ]) {
    assert.equal(evidence.head, head);
    assert.equal(evidence.baseSha, baseSha);
  }
  gates(live.pushJobs, accepted);
}

// The writer must also enforce these preconditions inside each mutation.
export async function deliver(round, writer) {
  if (round.base !== "main" || round.kind !== "release" || round.dryRun) return;
  const ledger = structuredClone(round);
  if (!(await writer.claim(ledger.repo, ledger.destination))) return;
  const recheck = async () => verifyRound(ledger, await writer.refs());
  try {
    await recheck();
    for (const item of ledger.items) {
      let state = await writer.inspect(item);
      if (state.status === "unknown") state = await writer.inspect(item);
      if (state.status === "absent") {
        await recheck();
        state = await writer.send(item, ledger.accepted, ledger.frozen);
      }
      assert.equal(state.status, "verified");
      assert.deepEqual(state.identity, item.identity);
      assert.equal(state.sha, ledger.accepted);
    }
    await recheck();
    await writer.sync(ledger.accepted);
  } finally {
    await writer.unlock();
  }
}
