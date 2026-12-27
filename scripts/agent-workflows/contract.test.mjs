import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  writeFileSync,
  readFileSync,
  rmSync,
  symlinkSync,
  readdirSync,
  cpSync,
} from "node:fs";
import { join, dirname } from "node:path";
import { tmpdir } from "node:os";
import { inventory, plan, apply } from "./resolve-bumps.mjs";
import { composite } from "./composite.mjs";
import { required, deliver } from "./delivery.mjs";
import { parseWorkspace } from "../lib/dependency-contract.mjs";
import {
  RUNTIME_APP_FILES,
  RUNTIME_DIST_ROUTE_FILES,
} from "../runtime-workspace-files.mjs";

const read = (path) => readFileSync(path, "utf8");
function temp(t) {
  const dir = mkdtempSync(join(tmpdir(), "agent-contract-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  return dir;
}
function put(dir, file, body = "") {
  const path = join(dir, file);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, typeof body === "string" ? body : JSON.stringify(body));
}
function tree(dir) {
  return readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter((e) => e.isFile())
    .map((e) => [e.name, read(join(e.parentPath, e.name))]);
}

test("clean ordinary files, HOME-independent adapters and negative fixtures", (t) => {
  const dir = temp(t);
  for (const scope of [".", "app", "crates", "src-tauri"]) {
    for (const name of ["AGENTS.md", "CLAUDE.md"])
      put(dir, join(scope, name), read(join(scope, name)));
  }
  for (const path of ["pnpm-workspace.yaml", "app/pnpm-workspace.yaml"])
    put(dir, path, read(path));
  cpSync(".agents/skills", join(dir, ".agents/skills"), { recursive: true });
  const check = (...flags) =>
    spawnSync(
      process.execPath,
      [join(import.meta.dirname, "check.mjs"), ...flags],
      { cwd: dir, env: { HOME: dir }, encoding: "utf8" },
    );
  assert.notEqual(check().status, 0);
  assert.equal(check("--write").status, 0);
  const original = tree(dir);
  assert.equal(check("--write").status, 0);
  assert.deepEqual(tree(dir), original);
  assert.equal(check().status, 0);
  const args = '--confirm "minor" --dry-run';
  for (const client of [".claude", ".grok"]) {
    for (const name of readdirSync(join(dir, client, "skills"))) {
      const path = join(client, "skills", name, "SKILL.md");
      const body = read(join(dir, path));
      assert.equal(body, read(path));
      assert(
        body
          .replace("$ARGUMENTS", () => args)
          .trim()
          .endsWith(args),
      );
      assert(
        body.includes(
          name === "l-make-release"
            ? ".agents/skills/l-release/"
            : ".agents/skills/" + name + "/",
        ),
      );
    }
  }
  for (const [path, value] of [
    ["app/CLAUDE.md", read("app/AGENTS.md")],
    ["AGENTS.md", "# root\n@CLAUDE.md"],
    ["crates/CLAUDE.md", "@missing.md"],
    [".grok/skills/l-release/SKILL.md", "stale"],
  ]) {
    const before = read(join(dir, path));
    put(dir, path, value);
    assert.notEqual(check().status, 0);
    put(dir, path, before);
  }
  put(dir, ".codex/skills/l-release/SKILL.md", "duplicate");
  assert.notEqual(check().status, 0);
  rmSync(join(dir, ".codex"), { recursive: true });
  rmSync(join(dir, ".agents/skills/l-release/SKILL.md"));
  assert.notEqual(check("--write").status, 0);
});

test("no auto mounts, internal documents or unintended package routes", () => {
  assert.match(read("app/src/config/settings.ts"), /docSources: \[\]/);
  assert(
    ![...RUNTIME_APP_FILES, ...RUNTIME_DIST_ROUTE_FILES].some((f) =>
      /AGENTS|CLAUDE|skills|agent-workflows/.test(f),
    ),
  );
  assert.deepEqual(
    inventory().roots.map((r) => r.dir),
    [".", "app"],
  );
});

test("age policy on both independent roots", () => {
  for (const root of [".", "app"]) {
    const policy = parseWorkspace(read(join(root, "pnpm-workspace.yaml")));
    const admitted = (name, h) =>
      h * 60 >= policy.minimumReleaseAge ||
      policy.exclude.some(
        (rule) => rule.endsWith("/*") && name.startsWith(rule.slice(0, -1)),
      );
    assert(admitted("@takazudo/new", 1));
    assert(!admitted("@other/new", 1));
    assert(!admitted("create-test", 1));
    assert(admitted("ordinary", 25));
  }
});

const pkg = "@takazudo/test";
const metadata = (latest = "1.2.0") => ({
  "dist-tags": { latest, next: "2.0.0-next.9" },
  versions: {
    [latest]: {},
    "2.0.0-next.9": {},
    "2.0.0-next.10": {},
    "2.1.0-next.11": {},
  },
});
function fixture(t) {
  const root = temp(t);
  put(root, "pnpm-lock.yaml");
  put(root, "package.json", {
    dependencies: { [pkg]: "^1.0.0" },
    peerDependencies: { [pkg]: "^1" },
    overrides: { a: "1" },
  });
  put(root, "docs/package-lock.json");
  put(root, "docs/package.json", {
    dependencies: { [pkg]: "~2.0.0-next.9" },
    devDependencies: {
      "@takazudo/ws": "workspace:*",
      "@takazudo/alias": "npm:foo",
      "@takazudo/c": "catalog:",
    },
  });
  put(root, "docs/pnpm-workspace.yaml", "catalog:\n  foo: 1");
  put(root, "fixtures/package.json", "invalid");
  put(root, "child/.git");
  put(root, "child/package.json", "invalid");
  put(root, "template/package.json", {});
  put(root, "ZUDO_DEPS_PINS.md", "keep");
  symlinkSync(root, join(root, "loop"), "dir");
  return root;
}

test("nested roots, stale prerelease channel, filters, review and dry-run", async (t) => {
  const root = fixture(t),
    before = tree(root),
    snapshot = inventory(root);
  assert.equal(snapshot.roots.length, 2);
  assert.equal(snapshot.manifests.length, 2);
  const report = await plan(snapshot, { lookup: () => metadata() });
  assert.equal(report.rows[0].to, "^1.2.0");
  assert.equal(report.rows[1].to, "~2.0.0-next.10");
  assert(report.rows[1].staleTag);
  assert(report.rows.slice(2).every((r) => !r.to));
  assert.equal(report.review.length, 5);
  apply(snapshot, report, report.fingerprint, true);
  const graduated = await plan(snapshot, {
    lookup: () => metadata("2.0.0"),
    names: [pkg],
  });
  assert.equal(graduated.rows.length, 2);
  assert.match(graduated.rows[1].hold, /graduation/);
  assert.throws(() => apply(snapshot, graduated, graduated.fingerprint));
  await assert.rejects(
    plan(snapshot, {
      lookup: () => {
        throw Error("offline");
      },
    }),
  );
  assert.deepEqual(tree(root), before);
  apply(snapshot, report, report.fingerprint);
  assert.equal(
    JSON.parse(read(join(root, "package.json"))).dependencies[pkg],
    "^1.2.0",
  );
  put(root, "docs/package.json", "invalid");
  assert.throws(() => inventory(root));
});

test("native advisory comparison, one resolution, network errors and dry-run", async (t) => {
  const root = fixture(t),
    before = tree(root);
  let resolved = 0,
    writes = 0;
  const options = {
    root,
    authorized: true,
    lookup: () => {
      resolved++;
      return metadata();
    },
    audit: () => ({
      advisories: writes ? {} : { 123: { patched_versions: ">=1.2.0" } },
    }),
    review: () => new Map([[root, ["reviewed"]]]),
    applyBatch: () => {
      writes++;
    },
  };
  await composite({ ...options, dryRun: true });
  assert.deepEqual(tree(root), before);
  assert.equal(writes, 0);
  assert.equal(resolved, 1);
  const result = await composite(options);
  assert(result.before[0].report.advisories[123]);
  assert.deepEqual(result.after[0].report.advisories, {});
  assert.equal(resolved, 2);
  await assert.rejects(
    composite({ ...options, audit: () => ({ error: "registry" }) }),
  );
  assert.equal(writes, 1);
});

test("actual PR gates and main-only dispatch", () => {
  const ci = read(".github/workflows/ci.yml"),
    release = read(".github/workflows/release.yml");
  assert.match(
    ci,
    /branches: \[main, develop, "base\/\*\*"\]\n  push:\n    branches: \[main\]/,
  );
  assert.doesNotMatch(ci, /\bif:|paths:|labels|contents: write|release\.yml/);
  assert.deepEqual(
    [...ci.matchAll(/^    name: (.+)$/gm)].map((m) => m[1]),
    required,
  );
  assert.match(release, /on:\n  workflow_dispatch:/);
  assert.match(release, /test "\$DISPATCH_REF" = refs\/heads\/main/);
  assert.equal(
    release.match(/node scripts\/agent-workflows\/delivery.mjs/g).length,
    3,
  );
});

test("destination claim, stale evidence, interrupted pair and sync-only retry", async () => {
  const round = {
    repo: "demo",
    destination: "target",
    base: "main",
    kind: "release",
    main: "m",
    head: "h",
    accepted: "a",
    reviewed: true,
    authorized: true,
    frozen: "d1",
    jobs: required.map((name) => ({
      name,
      status: "completed",
      conclusion: "success",
    })),
    items: [{ identity: "first" }, { identity: "second" }],
  };
  const remote = new Map(),
    sent = [];
  let busy = false,
    fail = true,
    syncs = 0;
  const writer = {
    claim() {
      if (busy) return false;
      busy = true;
      return true;
    },
    unlock() {
      busy = false;
    },
    refs: () => ({ main: "m", head: "h", develop: "d2" }),
    inspect: (item) => remote.get(item.identity) ?? { status: "absent" },
    send(item, sha, frozen) {
      assert.equal(frozen, "d1");
      if (fail && item.identity === "second") {
        fail = false;
        throw Error("interrupted");
      }
      sent.push(item.identity);
      const state = { ...item, status: "verified", sha };
      remote.set(item.identity, state);
      return state;
    },
    sync() {
      syncs++;
    },
  };
  for (const kind of ["feature", "sync"])
    await deliver({ ...round, base: "develop", kind }, writer);
  await deliver({ ...round, dryRun: true }, writer);
  for (const change of [
    { head: "bot" },
    { main: "new" },
    { jobs: round.jobs.map((j) => ({ ...j, conclusion: "skipped" })) },
  ])
    await assert.rejects(deliver({ ...round, ...change }, writer));
  await assert.rejects(
    deliver(round, { ...writer, inspect: () => ({ status: "unknown" }) }),
  );
  assert.deepEqual(sent, []);
  await assert.rejects(deliver(round, writer), /interrupted/);
  await Promise.all([deliver(round, writer), deliver(round, writer)]);
  assert.equal(syncs, 1);
  await deliver(round, writer);
  assert.deepEqual(sent, ["first", "second"]);
  assert.equal(syncs, 2);
});

test("downloaded pair binds both bytes and all three remote IDs to producer evidence", async (t) => {
  const { verifyReceipt } = await import("./receipt.mjs");
  const { createHash } = await import("node:crypto");
  const dir = temp(t);
  const hash = (s) => createHash("sha256").update(s).digest("hex");
  const receipt = ["1", "2", "3", hash("original"), hash("checksum")].join(":");
  put(dir, "dmg", "original");
  put(dir, "sum", "checksum");
  const check = (id = "2") =>
    verifyReceipt(receipt, "1", id, "3", join(dir, "dmg"), join(dir, "sum"));
  await check();
  await assert.rejects(check("4"));
  put(dir, "sum", "changed");
  await assert.rejects(check());
  put(dir, "sum", "checksum");
  put(dir, "dmg", "replacement");
  await assert.rejects(check());
});
