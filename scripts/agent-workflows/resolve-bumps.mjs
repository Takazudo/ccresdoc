import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const excluded =
  /^(?:node_modules|build|dist|target|out|coverage|fixtures?|__fixtures__|vendor|worktrees|release-artifacts|runtime-workspace|cache|generated)$/;
const locks = new Map([
  ["pnpm-lock.yaml", "pnpm"],
  ["package-lock.json", "npm"],
  ["yarn.lock", "yarn"],
  ["bun.lock", "bun"],
]);
const read = (path) => readFileSync(path, "utf8");

export function inventory(root = ".") {
  const roots = [],
    manifests = [],
    review = [];
  function visit(dir, owner, template = false) {
    const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) =>
      a.name.localeCompare(b.name),
    );
    const files = entries.filter((e) => e.isFile()).map((e) => e.name);
    if (template) {
      if (files.includes("package.json")) review.push({ template: dir });
    } else {
      for (const file of files) {
        if (locks.has(file)) {
          owner = { dir, manager: locks.get(file) };
          roots.push(owner);
        }
        if (
          [
            "ZUDO_DEPS_PINS.md",
            "Cargo.lock",
            "toolchain-contract.mjs",
            "package-facts.json",
          ].includes(file)
        )
          review.push({ pins: join(dir, file) });
        if (file === "pnpm-workspace.yaml") {
          const yaml = read(join(dir, file));
          if (/^(catalogs?|overrides):/m.test(yaml))
            review.push({ policy: join(dir, file), yaml });
        }
      }
      if (files.includes("package.json")) {
        const path = join(dir, "package.json");
        const original = read(path);
        const data = JSON.parse(original);
        if (!data || typeof data !== "object" || Array.isArray(data))
          throw Error(path);
        manifests.push({ path, original, data, owner });
        for (const [key, value] of Object.entries({ ...data.pnpm, ...data }))
          if (
            /^(overrides|resolutions|catalogs?|peerDependencies|packageManager)$/.test(
              key,
            )
          )
            review.push({ path, key, value });
      }
    }
    for (const entry of entries) {
      if (
        !entry.isDirectory() ||
        [
          ".git",
          ".cache",
          ".pnpm",
          ".pnpm-store",
          ".zfb",
          ".zfb-build",
          ".next",
          ".turbo",
        ].includes(entry.name) ||
        excluded.test(entry.name)
      )
        continue;
      const child = join(dir, entry.name);
      if (!existsSync(join(child, ".git")))
        visit(
          child,
          owner,
          template || /^(templates?|examples?|scaffolds?)$/.test(entry.name),
        );
    }
  }
  visit(root);
  return { roots, manifests, review };
}

const numeric = /^(0|[1-9]\d*)$/;
function parse(value) {
  const m =
    /^(\d+\.\d+\.\d+)(?:-([\w.-]+))?(?:\+[0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*)?$/.exec(
      value,
    );
  if (
    !m ||
    !m[1]
      .split(".")
      .every((v) => numeric.test(v) && Number.isSafeInteger(Number(v)))
  )
    return;
  const pre = m[2]?.split(".");
  if (
    pre?.some(
      (v) =>
        !/^[a-zA-Z0-9-]+$/.test(v) || (/^\d+$/.test(v) && !numeric.test(v)),
    )
  )
    return;
  return { base: m[1], pre, value };
}

function compare(a, b) {
  for (const [i, n] of a.base.split(".").entries()) {
    const diff = Number(n) - Number(b.base.split(".")[i]);
    if (diff) return diff;
  }
  if (!a.pre || !b.pre) return Number(!a.pre) - Number(!b.pre);
  for (let i = 0; i < Math.min(a.pre.length, b.pre.length); i++) {
    const x = a.pre[i],
      y = b.pre[i];
    if (x === y) continue;
    if (numeric.test(x) && numeric.test(y))
      return BigInt(x) > BigInt(y) ? 1 : -1;
    if (numeric.test(x) !== numeric.test(y)) return numeric.test(x) ? -1 : 1;
    return x > y ? 1 : -1;
  }
  return a.pre.length - b.pre.length;
}

async function registry(name) {
  const response = await fetch(
    "https://registry.npmjs.org/" + encodeURIComponent(name),
    { signal: AbortSignal.timeout(20000) },
  );
  if (!response.ok) throw Error(name + " registry " + response.status);
  return response.json();
}

function choose(previous, metadata) {
  const tags = metadata["dist-tags"] ?? {};
  const latest = parse(tags?.latest);
  if (!previous.pre) {
    if (
      !latest ||
      latest.pre ||
      !Object.hasOwn(metadata.versions, latest.value)
    )
      throw Error("invalid stable latest");
    return compare(latest, previous) < 0
      ? { hold: "stale latest" }
      : { next: latest.value, reason: "stable latest" };
  }
  const channel = previous.pre[0];
  const published = Object.keys(metadata.versions)
    .map(parse)
    .filter(Boolean)
    .sort(compare);
  const stable = published.find((v) => !v.pre && compare(v, previous) > 0);
  if (stable)
    return { hold: "graduation requires review", stable: stable.value };
  const best = published.findLast(
    (v) => v.base === previous.base && v.pre?.[0] === channel,
  );
  if (!best || compare(best, previous) < 0)
    return { hold: "no newer published line" };
  return {
    next: best.value,
    reason: "same prerelease line",
    staleTag: tags[channel] !== best.value,
  };
}

export async function plan(
  snapshot,
  { lookup = registry, names = ["all"] } = {},
) {
  const cache = new Map(),
    rows = [],
    found = new Set();
  for (const { data, path, owner } of snapshot.manifests) {
    for (const section of [
      "dependencies",
      "devDependencies",
      "optionalDependencies",
    ]) {
      const deps = data[section] ?? {};
      if (typeof deps !== "object" || Array.isArray(deps)) throw Error(path);
      for (const [name, from] of Object.entries(deps)) {
        if (
          !name.startsWith("@takazudo/") ||
          !(names.includes("all") || names.includes(name))
        )
          continue;
        found.add(name);
        if (typeof from !== "string") throw Error(path);
        const row = { path, owner, section, name, from };
        const prefix = from.match(/^[~^]/)?.[0] ?? "";
        const previous = parse(from.slice(prefix.length));
        if (!previous) {
          rows.push({ ...row, reason: "preserve non-version spec" });
          continue;
        }
        if (!cache.has(name)) cache.set(name, await lookup(name));
        const choice = choose(previous, cache.get(name));
        rows.push({
          ...row,
          ...choice,
          to: choice.next && prefix + choice.next,
        });
      }
    }
  }
  for (const name of names)
    if (name !== "all" && !found.has(name))
      throw Error("unknown package " + name);
  const report = { roots: snapshot.roots, review: snapshot.review, rows };
  const fingerprint = createHash("sha256")
    .update(JSON.stringify([report, snapshot.manifests.map((m) => m.original)]))
    .digest("hex");
  return { ...report, fingerprint };
}

export function apply(snapshot, report, approved, dryRun = false) {
  if (dryRun) return;
  if (approved !== report.fingerprint || report.rows.some((r) => r.hold))
    throw Error("review required");
  const changes = [];
  for (const { path, original, data } of snapshot.manifests) {
    if (read(path) !== original) throw Error("changed manifest " + path);
    const edits = report.rows.filter(
      (r) => r.path === path && r.to && r.to !== r.from,
    );
    if (!edits.length) continue;
    const next = structuredClone(data);
    for (const row of edits) next[row.section][row.name] = row.to;
    const indent = original.match(/\n([ \t]+)"/)?.[1] ?? 2;
    changes.push([path, JSON.stringify(next, null, indent) + "\n"]);
  }
  for (const [path, content] of changes) writeFileSync(path, content);
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  const names = [];
  let approved;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--apply") {
      if (args.includes("--dry-run") && !/^[a-f0-9]{64}$/.test(args[i + 1]))
        continue;
      if (!/^[a-f0-9]{64}$/.test(args[++i]))
        throw Error("--apply requires plan fingerprint");
      approved = args[i];
    } else if (!["--dry-run", "--json"].includes(args[i])) names.push(args[i]);
  }
  const snapshot = inventory();
  const report = await plan(snapshot, {
    names: names.length ? names : ["all"],
  });
  if (approved) apply(snapshot, report, approved, args.includes("--dry-run"));
  console.log(JSON.stringify(report, null, args.includes("--json") ? 0 : 2));
}
