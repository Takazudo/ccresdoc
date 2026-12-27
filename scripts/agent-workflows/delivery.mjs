import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

export const required = [
  "Frontend published-toolchain gates",
  "Rust checks",
  "Host crate (macOS arm64)",
];

export function gates(jobs) {
  for (const name of required) {
    const matches = jobs.filter((job) => job.name === name);
    assert.equal(matches.length, 1, name);
    assert.equal(matches[0].status, "completed", name);
    assert.equal(matches[0].conclusion, "success", name);
  }
}

if (import.meta.main) gates(JSON.parse(readFileSync(0, "utf8")).jobs);

// The caller holds the remote destination claim. No network writes here.
// The writer must query authoritative state again inside each mutation.
export async function deliver(round, writer) {
  if (round.base !== "main" || round.kind !== "release" || round.dryRun) return;
  if (!(await writer.claim(round.repo, round.destination))) return;
  try {
    const live = await writer.refs();
    assert.equal(live.head, round.head);
    assert.equal(live.main, round.main);
    assert(
      round.authorized && round.reviewed && round.accepted && round.frozen,
    );
    gates(round.jobs);
    for (const item of round.items) {
      let state = await writer.inspect(item);
      if (state.status === "unknown") state = await writer.inspect(item);
      if (state.status === "absent")
        state = await writer.send(item, round.accepted, round.frozen);
      assert.equal(state.status, "verified");
      assert.deepEqual(state.identity, item.identity);
      assert.equal(state.sha, round.accepted);
    }
    await writer.sync(round.accepted);
  } finally {
    writer.unlock();
  }
}
