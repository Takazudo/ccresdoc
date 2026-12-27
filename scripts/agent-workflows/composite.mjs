import { spawnSync } from "node:child_process";
import { inventory, plan } from "./resolve-bumps.mjs";

export function nativeReport({ manager, dir }) {
  if (!["npm", "pnpm"].includes(manager))
    throw Error("provide supported native audit for " + manager);
  const result = spawnSync(manager, ["audit", "--json"], {
    cwd: dir,
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error || ![0, 1].includes(result.status))
    throw Error("audit unavailable: " + dir);
  return JSON.parse(result.stdout);
}

export async function composite({
  root = ".",
  audit = nativeReport,
  lookup,
  review,
  applyBatch,
  dryRun = false,
  authorized = false,
}) {
  const snapshot = inventory(root);
  async function capture() {
    const reports = [];
    for (const lock of snapshot.roots) {
      const report = await audit(lock);
      if (
        report.error ||
        report.message ||
        !(
          report.advisories ||
          report.vulnerabilities ||
          report.metadata?.vulnerabilities
        )
      )
        throw Error("audit unavailable: " + lock.dir);
      reports.push({ lock, report });
    }
    return reports;
  }
  const before = await capture();
  const firstParty = await plan(snapshot, { lookup });
  const proposal = { before, firstParty };
  if (dryRun || !authorized) return proposal;
  const batches = await review(proposal, snapshot);
  if (!(batches instanceof Map) || firstParty.rows.some((row) => row.hold))
    throw Error("review unresolved");
  for (const dir of batches.keys()) {
    if (snapshot.roots.filter((r) => r.dir === dir).length !== 1)
      throw Error("ambiguous lock root");
  }
  for (const lock of snapshot.roots) {
    if (batches.has(lock.dir)) await applyBatch(lock, batches.get(lock.dir));
  }
  return { ...proposal, after: await capture() };
}
