#!/usr/bin/env node
// Portable runtime-content acceptance.
//
// One native `zfb dev` (Rust/V8, plugins: [], Node-free) serves a copy of the
// staged runtime workspace for the whole run. Each source revision is
// published through the host's production Rust path by the
// `runtime-content-driver` example: schema-v3 settings → candidate
// generation → owned-tree promotion (file-level for kept mounts) → search
// index publication → commit.
//
// Ownership and revision contract:
// - The host (Rust) owns generation, the private ownership manifest and
//   `public/docs/search-index.json`. A revision is identified by its
//   candidate marker and is *committed* when the driver exits 0.
// - zfb owns serving. A committed revision is *published* when the first
//   SSE `page` event after the commit arrives (zfb emits it at the end of the
//   tick that wrote or staled pages). For a body-only edit the same tick must
//   also log `content-fast-path: rebundle=skipped documents=N` with N equal
//   to the driver's in-place rewrites, proving one tick covered the commit
//   without an SSR rebundle.
// - The same tick prepares each rewritten document. zfb's `content-prepare`
//   line names the representation it chose: the edited ordinary page and the
//   generated landing whose body is a trusted `<CategoryNav>` both take the
//   shared static one, and the landing's first GET must still carry the links
//   CategoryNav renders (see scripts/lib/content-prepare.mjs).
// - After that signal each URL is fetched exactly once. No sleep and no
//   retry-until-success GET is used as publication evidence.
//
// Requires the staged workspace (`pnpm run check:runtime-package`) and cargo.

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { delimiter, dirname, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { assertRepresentations, categoryNavMarkup, parseContentPrepareLines } from "./lib/content-prepare.mjs";
import { waitForEmptyGroup } from "./lib/process-group.mjs";
import { createSseParser } from "./lib/sse-parser.mjs";

const repoRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const stagedRoot = join(repoRoot, "src-tauri", "runtime-workspace");
const manifest = JSON.parse(readFileSync(join(stagedRoot, "runtime-manifest.json"), "utf8"));
const probeRoot = realpathSync(mkdtempSync(join(tmpdir(), "ccresdoc-runtime-content-")));
const workspace = join(probeRoot, "app-workspace");
const home = join(probeRoot, "home");
const sourcesRoot = join(probeRoot, "sources");
const alphaRoot = join(sourcesRoot, "alpha");
const betaRoot = join(sourcesRoot, "beta");
const configPath = join(probeRoot, "config.toml");
const sentinelDir = join(probeRoot, "sentinel-bin");
const sentinelLog = join(probeRoot, "node-invocations.log");
const evidence = { scenarios: [], zfbPid: null, port: null };
const token = probeRoot.split("-").pop().toLowerCase().replace(/[^a-z0-9]/g, "");
const term = (name) => `ccrt${name}${token}`;

let child;
let cleaned = false;
function cleanup() {
  if (cleaned) return;
  cleaned = true;
  if (process.env.CCRESDOC_RUNTIME_CONTENT_LOG) {
    writeFileSync(process.env.CCRESDOC_RUNTIME_CONTENT_LOG, stderrLines.map(({ at, line }) => `${Math.round(at)} ${line}`).join("\n") + "\n");
  }
  try { chmodSync(join(alphaRoot, "skills", "locked", "SKILL.md"), 0o644); } catch {}
  rmSync(probeRoot, { recursive: true, force: true });
}
process.once("exit", cleanup);

// ── setup ───────────────────────────────────────────────────────────────────
function driverBinary() {
  const build = spawnSync("cargo", ["build", "-q", "-p", "ccresdoc-host-domain", "--example", "runtime-content-driver"], {
    cwd: repoRoot,
    stdio: "inherit",
  });
  assert.equal(build.status, 0, "driver build failed");
  const metadata = JSON.parse(spawnSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], {
    cwd: repoRoot,
    encoding: "utf8",
  }).stdout);
  return join(metadata.target_directory, "debug", "examples", "runtime-content-driver");
}

async function freePort() {
  const server = createServer();
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address();
  await new Promise((done) => server.close(done));
  return port;
}

function skill(root, slug, name, body) {
  mkdirSync(join(root, "skills", slug), { recursive: true });
  writeFileSync(join(root, "skills", slug, "SKILL.md"), `---\nname: ${name}\ndescription: Synthetic runtime-content probe page.\n---\n\n${body}\n`);
}

function note(root, relative, title, body) {
  const path = join(root, relative);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, `---\ntitle: ${title}\n---\n\n${body}\n`);
}

function writeConfig({ alpha = true, beta = true } = {}) {
  const source = (id, label, root, mount, enabled, rules) => `
[[document_sources]]
id = "${id}"
label = "${label}"
enabled = ${enabled}
root = ${JSON.stringify(root)}
mount = "${mount}"

[document_sources.scan_root]
kind = "same"

[document_sources.rules]
${rules}
`;
  writeFileSync(configPath, `schema_version = 3

[server]
preferred_port = 4892
fallback_to_free_port = true
${source("alpha-notes", "Alpha Notes", alphaRoot, "alpha-notes", alpha, 'kind = "claude_code"\ndefinition_version = 1')}
${source("beta-docs", "Beta Docs", betaRoot, "beta-docs", beta, 'kind = "custom"\ndefinition_version = 1\nformat = "markdown"\ninclude = ["**/*.md"]\nexclude = []')}
`);
}

// ── server and signals ──────────────────────────────────────────────────────
const stderrLines = [];
const pageEvents = [];
const sseEvents = [];
let streamClosing = false;
let waiters = [];
function notify() {
  for (const waiter of waiters) waiter();
}

function startZfb(port) {
  const binary = join(workspace, manifest.nativeBinary.replace(/^app\//, ""));
  const proc = spawn(binary, ["dev", "--host", "127.0.0.1", "--port", String(port)], {
    cwd: workspace,
    detached: true,
    env: { ...process.env, ZFB_DEV_TIMING: "1", PATH: `${sentinelDir}${delimiter}${process.env.PATH ?? ""}` },
    stdio: ["ignore", "pipe", "pipe"],
  });
  proc.exited = new Promise((done) => proc.once("exit", done));
  let buffered = "";
  const onText = (chunk) => {
    buffered += chunk;
    const lines = buffered.split("\n");
    buffered = lines.pop();
    for (const line of lines) stderrLines.push({ at: performance.now(), line });
    notify();
  };
  proc.stdout.setEncoding("utf8").on("data", onText);
  proc.stderr.setEncoding("utf8").on("data", onText);
  return proc;
}

async function subscribe(base) {
  const response = await fetch(`${base}/__zfb/reload`);
  assert.equal(response.ok, true, "SSE reload stream must open");
  const parser = createSseParser(({ event, data }) => {
    sseEvents.push({ at: performance.now(), event, data });
    if (event === "page") {
      pageEvents.push(performance.now());
      notify();
    }
  });
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  (async () => {
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        parser(decoder.decode(value, { stream: true }));
      }
    } catch (error) {
      if (!streamClosing) sseEvents.push({ at: performance.now(), event: "stream-error", data: String(error) });
    }
  })();
  return () => {
    streamClosing = true;
    return reader.cancel().catch(() => {});
  };
}

function until(predicate, label, timeoutMs = 120_000) {
  return new Promise((done, fail) => {
    const check = () => {
      if (predicate()) {
        clearTimeout(timer);
        waiters = waiters.filter((waiter) => waiter !== check);
        done();
      }
    };
    const timer = setTimeout(() => {
      waiters = waiters.filter((waiter) => waiter !== check);
      const tail = stderrLines.slice(-40).map(({ line }) => line).join("\n");
      fail(new Error(`timed out waiting for ${label}\nSSE: ${JSON.stringify(sseEvents.slice(-10))}\nzfb tail:\n${tail}`));
    }, timeoutMs);
    waiters.push(check);
    check();
  });
}

// ── publication ─────────────────────────────────────────────────────────────
let driver;
let generation = 0;
// Async, so zfb's stderr and SSE events keep their arrival time while the
// driver promotes; the commit instant is the driver's exit.
async function publish() {
  generation += 1;
  const startedAt = performance.now();
  const child = spawn(driver, [workspace, configPath, home, String(generation)], { stdio: ["ignore", "pipe", "pipe"] });
  let stdout = "";
  let stderr = "";
  child.stdout.setEncoding("utf8").on("data", (chunk) => (stdout += chunk));
  child.stderr.setEncoding("utf8").on("data", (chunk) => (stderr += chunk));
  const status = await new Promise((done, fail) => {
    child.once("error", fail);
    child.once("close", (code) => done(code));
  });
  const committedAt = performance.now();
  let result;
  try {
    result = JSON.parse(stdout.trim());
  } catch {
    throw new Error(`runtime-content driver exited ${status} without a result\nstdout: ${stdout}\nstderr: ${stderr}`);
  }
  assert.equal(status === 0 ? "committed" : "failed", result.status, `driver exited ${status}\nstderr: ${stderr}`);
  commitTimeline.push({ generation, startedAt, committedAt });
  return { ...result, startedAt, committedAt };
}

/** Wait for zfb's first page event after `commit`, then return tick facts. */
async function published(commit) {
  await until(() => pageEvents.some((at) => at > commit.committedAt), `page event for generation ${commit.generation}`);
  const event = pageEvents.find((at) => at > commit.committedAt);
  // zfb's watcher can react to promoted files before the driver exits, so the
  // tick's lines are collected from the publication start; the publishing
  // page event itself must still follow the commit.
  const tick = stderrLines.filter(({ at }) => at > commit.startedAt && at <= event).map(({ line }) => line);
  const fast = tick.map((line) => line.match(/content-fast-path: rebundle=(skipped) documents=(\d+)|content-fast-path: rebundle=(required) reason=(.*)$/)).filter(Boolean);
  return {
    publishMs: Math.round(event - commit.committedAt),
    tick,
    fastPath: fast.map((match) => (match[1] ? { rebundle: "skipped", documents: Number(match[2]) } : { rebundle: "required", reason: match[4] })),
    preparations: parseContentPrepareLines(tick),
  };
}

/**
 * A structural change costs zfb a full SSR rebundle. While it runs, a request
 * must get either the previous revision (a created document: zfb keeps
 * serving) or be held and answered after publication (a removed document: zfb
 * holds requests until the rebundle ends). It must
 * never get an error or a 404 for a page that exists in both revisions.
 * zfb starts that rebundle when its watcher sees the promoted files, which can
 * be before the driver exits, so the start is looked for from the publication
 * start rather than from the commit instant.
 */
const STRUCTURAL_TICK_ANSWER_MS = 3_000;
async function duringStructuralTick(commit, { removal }) {
  await until(() => stderrLines.some(({ at, line }) => at > commit.startedAt && /ssr-bundle: start/.test(line)), "structural tick start");
  const timed = async (path) => {
    const started = performance.now();
    const response = await fetch(`${base}${path}`);
    const body = await response.text();
    const answeredAt = performance.now();
    return {
      path,
      status: response.status,
      ms: Math.round(answeredAt - started),
      answeredAfterPublication: pageEvents.some((at) => at > commit.committedAt && at <= answeredAt),
      servedNewRevision: body.includes(commit.marker),
    };
  };
  const answers = await Promise.all([timed("/docs/ccresdoc/document-sources/"), timed("/docs/"), timed("/docs/beta-docs/")]);
  for (const answer of answers) {
    assert.equal(answer.status, 200, `${answer.path} must answer during the structural rebundle`);
    const servedPrevious = !answer.answeredAfterPublication && answer.ms <= STRUCTURAL_TICK_ANSWER_MS;
    if (removal) {
      assert.ok(servedPrevious || answer.answeredAfterPublication, `${answer.path} was neither served from the previous revision nor held until publication`);
    } else {
      assert.ok(
        !answer.answeredAfterPublication && answer.ms <= STRUCTURAL_TICK_ANSWER_MS,
        `${answer.path} was held ${answer.ms} ms instead of serving the previous revision`,
      );
    }
  }
  return answers;
}

let base;
const fetched = new Set();
/** One GET per URL per scenario; the scenario key keeps this explicit. */
async function once(scenario, path) {
  const key = `${scenario} ${path}`;
  assert.ok(!fetched.has(key), `${key} must be fetched only once`);
  fetched.add(key);
  const response = await fetch(`${base}${path}`);
  return { status: response.status, body: await response.text() };
}

function assertPrivate(label, body) {
  for (const forbidden of [probeRoot, sourcesRoot, alphaRoot, betaRoot, home]) {
    assert.ok(!body.includes(forbidden), `${label} leaked an absolute source path`);
  }
}

function searchEntries(body) {
  const index = JSON.parse(body);
  assert.ok(Array.isArray(index), "search index must be an array");
  return index;
}

function entriesFor(index, sourceId) {
  return index.filter((entry) => String(entry.id).startsWith(`${sourceId}:`));
}

function record(name, facts) {
  evidence.scenarios.push({ name, generation, ...facts });
  console.log(`PASS ${name}`);
}

// ── scenarios ───────────────────────────────────────────────────────────────
async function main() {
  cpSync(join(stagedRoot, "app"), workspace, { recursive: true, dereference: true });
  mkdirSync(home, { recursive: true });
  mkdirSync(sentinelDir);
  writeFileSync(sentinelLog, "");
  writeFileSync(join(sentinelDir, "node"), `#!/bin/sh\nprintf '%s\\n' "$*" >> '${sentinelLog}'\nexit 97\n`, { mode: 0o755 });
  driver = driverBinary();
  const port = await freePort();
  base = `http://127.0.0.1:${port}`;
  evidence.port = port;

  skill(alphaRoot, "edited", "Edited Probe", `Initial alpha body ${term("initial")}.`);
  skill(alphaRoot, "steady", "Steady Probe", `Steady alpha body ${term("steady")}.`);
  // zfb 10 writes decoded UTF-8 output paths but serves the percent-encoded URL.
  skill(alphaRoot, "日本語-probe", "日本語 Probe", `Unicode alpha body ${term("unicode")}.`);
  note(betaRoot, "guide/intro.md", "Beta Intro", `Beta body ${term("beta")}.`);
  const locked = join(betaRoot, "guide", "locked.md");
  note(betaRoot, "guide/locked.md", "Beta Locked", "Unreadable during the failing first launch.");
  writeConfig();

  // A failing source at first launch: nothing is promoted, yet the server and
  // management article come up and recovery is possible.
  const asRoot = process.getuid?.() === 0;
  chmodSync(locked, 0o000);
  const firstFailure = await publish();
  if (!asRoot) assert.equal(firstFailure.status, "failed", "an unreadable source file must fail generation");
  chmodSync(locked, 0o644);

  child = startZfb(port);
  evidence.zfbPid = child.pid;
  await until(() => stderrLines.some(({ line }) => /ready on/.test(line)), "zfb ready banner");
  // Boot rendering is not the measured transition; poll only for boot.
  for (let attempt = 0; ; attempt += 1) {
    const response = await fetch(`${base}/docs/ccresdoc/document-sources/`).catch(() => null);
    if (response?.status === 200) break;
    assert.ok(attempt < 600, "boot never served the management article");
    await delay(200);
  }
  const unsubscribe = await subscribe(base);
  {
    const manager = await once("failing-first", "/docs/ccresdoc/document-sources/");
    assert.equal(manager.status, 200);
    assert.match(manager.body, /data-ccresdoc-source-manager/);
    assertPrivate("failing-first manager", manager.body);
    if (!asRoot) {
      const missing = await once("failing-first", "/docs/alpha-notes/");
      assert.equal(missing.status, 404, "a failed first publication must not expose a partial mount");
    }
    record("failing source at first launch keeps management reachable", { skippedAsRoot: asRoot });
  }

  // Recovery: both sources publish together.
  {
    const commit = await publish();
    assert.equal(commit.status, "committed");
    const tick = await published(commit);
    const alpha = await once("recovery", "/docs/alpha-notes/");
    const page = await once("recovery", "/docs/alpha-notes/skills/edited/");
    const search = await once("recovery", "/docs/search-index.json");
    assert.equal(alpha.status, 200);
    assert.match(alpha.body, new RegExp(`data-ccresdoc-generation="${commit.marker}"`));
    assert.match(alpha.body, /href="\/docs\/alpha-notes\/skills\/edited\/"/, "CategoryNav must list alpha documents");
    assert.equal(page.status, 200);
    assert.match(page.body, new RegExp(term("initial")));
    assert.ok(!page.body.includes(term("beta")), "alpha page must not include beta content");
    const index = searchEntries(search.body);
    assert.ok(entriesFor(index, "alpha-notes").some((entry) => entry.body?.includes(term("initial"))));
    assert.ok(entriesFor(index, "beta-docs").some((entry) => entry.body?.includes(term("beta"))));
    const unicodeUrl = "/docs/alpha-notes/skills/%E6%97%A5%E6%9C%AC%E8%AA%9E-probe/";
    const unicodePage = await once("recovery", unicodeUrl);
    assert.equal(unicodePage.status, 200, "a non-ASCII skill must be served at its percent-encoded URL");
    assert.match(unicodePage.body, new RegExp(term("unicode")));
    // zudo-doc's CategoryNav spells the href with raw UTF-8 (browsers encode it
    // on navigation); accept either spelling of the same route.
    assert.ok(
      [unicodeUrl, decodeURI(unicodeUrl)].some((href) => alpha.body.includes(`href="${href}"`)),
      "CategoryNav must link the non-ASCII skill",
    );
    assert.ok(entriesFor(index, "alpha-notes").some((entry) => entry.url === unicodeUrl), "search must publish the same encoded URL");
    for (const [label, body] of [["landing", alpha.body], ["page", page.body], ["search", search.body]]) assertPrivate(`recovery ${label}`, body);
    record("recovery publishes every enabled source coherently", { marker: commit.marker, summary: commit.summary, fastPath: tick.fastPath, publishMs: tick.publishMs });
  }

  // Single committed file update: same server, no SSR rebundle, first GET.
  {
    skill(alphaRoot, "edited", "Edited Probe", `Updated alpha body ${term("updated")}.`);
    const commit = await publish();
    assert.equal(commit.status, "committed");
    assert.deepEqual(commit.summary.created_files, []);
    assert.deepEqual(commit.summary.removed_files, []);
    // The edited page plus each enabled mount's landing, which carries the
    // shared generation marker so every source names the same revision.
    assert.deepEqual(
      [...commit.summary.rewritten_files].sort(),
      ["alpha-notes/index.mdx", "alpha-notes/skills/edited/index.mdx", "beta-docs/index.mdx"],
      "a body edit rewrites only the edited page and the generation-marked landings, in place",
    );
    const tick = await published(commit);
    assert.deepEqual(
      tick.fastPath,
      [{ rebundle: "skipped", documents: commit.summary.rewritten_files.length }],
      "one publishing tick must take the content-only fast path for exactly the rewritten documents",
    );
    const page = await once("single-update", "/docs/alpha-notes/skills/edited/");
    const landing = await once("single-update", "/docs/alpha-notes/");
    const search = await once("single-update", "/docs/search-index.json");
    assert.equal(page.status, 200);
    assert.match(page.body, new RegExp(term("updated")), "first GET after publication must contain the new term");
    assert.ok(!page.body.includes(term("initial")), "first GET must not contain the replaced term");
    assert.match(landing.body, new RegExp(`data-ccresdoc-generation="${commit.marker}"`), "landing must show the same generation");
    const alphaEntries = entriesFor(searchEntries(search.body), "alpha-notes");
    assert.ok(alphaEntries.some((entry) => entry.body?.includes(term("updated"))), "search must contain the new term");
    assert.ok(!alphaEntries.some((entry) => entry.body?.includes(term("initial"))), "search must drop the replaced term");
    assert.equal(child.exitCode, null, "the same zfb process keeps serving");
    assert.deepEqual(
      [...new Set(tick.preparations.map(({ entry }) => entry))].sort(),
      commit.summary.rewritten_files.map((file) => `docs/${file.replace(/\.mdx?$/, "")}`).sort(),
      "the tick must prepare exactly the rewritten documents and nothing else",
    );
    // The rewrite invalidated each entry's prepared cache, so this tick, not an
    // earlier one or a later request, is where both are genuinely prepared.
    const representations = assertRepresentations(tick.preparations);
    assert.match(
      categoryNavMarkup(landing.body, "alpha-notes"),
      /^<nav[^>]*>.*href="\/docs\/alpha-notes\/skills\/".*<\/nav>$/s,
      "the landing's CategoryNav must render the skills category link",
    );
    record("single file update visible on first GET without rebuild", {
      marker: commit.marker,
      summary: commit.summary,
      fastPath: tick.fastPath,
      publishMs: tick.publishMs,
      prepared: tick.preparations,
      representations,
    });
  }

  // Addition.
  {
    note(betaRoot, "guide/added.md", "Beta Added", `Added beta body ${term("added")}.`);
    const commit = await publish();
    assert.equal(commit.status, "committed");
    const duringTick = await duringStructuralTick(commit, { removal: false });
    const tick = await published(commit);
    tick.duringTick = duringTick;
    const page = await once("addition", "/docs/beta-docs/guide/added/");
    const landing = await once("addition", "/docs/beta-docs/");
    const search = await once("addition", "/docs/search-index.json");
    assert.equal(page.status, 200);
    assert.match(page.body, new RegExp(term("added")));
    assert.match(page.body, /href="\/docs\/beta-docs\/guide\/added\/"/, "navigation must list the added page");
    assert.match(landing.body, new RegExp(`data-ccresdoc-generation="${commit.marker}"`));
    assert.ok(entriesFor(searchEntries(search.body), "beta-docs").some((entry) => entry.body?.includes(term("added"))));
    record("addition is coherent across page, nav, category and search", { marker: commit.marker, summary: commit.summary, fastPath: tick.fastPath, publishMs: tick.publishMs, answersDuringStructuralTick: tick.duringTick });
  }

  // Deletion.
  {
    rmSync(join(betaRoot, "guide", "added.md"));
    const commit = await publish();
    assert.equal(commit.status, "committed");
    const duringTick = await duringStructuralTick(commit, { removal: true });
    const tick = await published(commit);
    tick.duringTick = duringTick;
    const page = await once("deletion", "/docs/beta-docs/guide/added/");
    const landing = await once("deletion", "/docs/beta-docs/");
    const search = await once("deletion", "/docs/search-index.json");
    assert.equal(page.status, 404, "a deleted page must not be served");
    assert.match(landing.body, new RegExp(`data-ccresdoc-generation="${commit.marker}"`));
    assert.ok(!landing.body.includes("/docs/beta-docs/guide/added/"), "category and nav must drop the deleted page");
    assert.ok(!search.body.includes(term("added")), "search must drop the deleted page");
    record("deletion is coherent across page, nav, category and search", { marker: commit.marker, summary: commit.summary, fastPath: tick.fastPath, publishMs: tick.publishMs, answersDuringStructuralTick: tick.duringTick });
  }

  // Generation failure keeps the previous successful revision.
  let lastMarker;
  {
    const before = await once("failure-before", "/docs/search-index.json");
    const beforeLanding = await once("failure-before", "/docs/alpha-notes/");
    lastMarker = beforeLanding.body.match(/data-ccresdoc-generation="([^"]+)"/)[1];
    skill(alphaRoot, "locked", "Locked Probe", `Must never publish ${term("locked")}.`);
    chmodSync(join(alphaRoot, "skills", "locked", "SKILL.md"), 0o000);
    const failure = await publish();
    if (asRoot) {
      record("generation failure keeps previous revision", { skippedAsRoot: true });
    } else {
      assert.equal(failure.status, "failed");
      // No commit happened, so there is no publication event to wait for: the
      // served state must simply still be the previous revision.
      const search = await once("failure-after", "/docs/search-index.json");
      const landing = await once("failure-after", "/docs/alpha-notes/");
      const page = await once("failure-after", "/docs/alpha-notes/skills/edited/");
      assert.equal(search.body, before.body, "search index must be byte-identical after a failed generation");
      assert.match(landing.body, new RegExp(`data-ccresdoc-generation="${lastMarker}"`));
      assert.match(page.body, new RegExp(term("updated")));
      assert.ok(!search.body.includes(term("locked")));
      record("generation failure keeps previous revision", { error: failure.error.replace(probeRoot, "<probe>") });
    }
    chmodSync(join(alphaRoot, "skills", "locked", "SKILL.md"), 0o644);
  }

  // Recovery after failure.
  {
    const commit = await publish();
    assert.equal(commit.status, "committed");
    const tick = await published(commit);
    const page = await once("failure-recovery", "/docs/alpha-notes/skills/locked/");
    const search = await once("failure-recovery", "/docs/search-index.json");
    assert.equal(page.status, 200);
    assert.match(page.body, new RegExp(term("locked")));
    assert.ok(search.body.includes(term("locked")));
    assert.notEqual(commit.marker, lastMarker);
    record("recovery after failure publishes the fixed revision", { marker: commit.marker, summary: commit.summary, fastPath: tick.fastPath, publishMs: tick.publishMs });
  }

  // Zero enabled sources.
  {
    writeConfig({ alpha: false, beta: false });
    const commit = await publish();
    assert.equal(commit.status, "committed");
    assert.deepEqual(Object.keys(commit.mounts), []);
    const tick = await published(commit);
    const manager = await once("zero", "/docs/ccresdoc/document-sources/");
    const docs = await once("zero", "/docs/");
    const alpha = await once("zero", "/docs/alpha-notes/");
    const search = await once("zero", "/docs/search-index.json");
    assert.equal(manager.status, 200);
    assert.match(manager.body, /data-ccresdoc-source-manager/);
    assert.equal(docs.status, 200);
    assert.equal(alpha.status, 404);
    assert.deepEqual(searchEntries(search.body).filter((entry) => /^(alpha-notes|beta-docs):/.test(entry.id)), []);
    record("zero enabled sources keep management and docs available", { marker: commit.marker, summary: commit.summary, fastPath: tick.fastPath, publishMs: tick.publishMs });
  }

  unsubscribe();
  assert.equal(readFileSync(sentinelLog, "utf8"), "", "zfb dev must not invoke Node");
  const tree = spawnSync("ps", ["-eo", "pid=,pgid=,args="], { encoding: "utf8" }).stdout;
  assert.ok(!tree.split("\n").some((line) => line.includes(String(child.pid)) && /plugin-host|node /.test(line)), "no Node plugin host in the zfb process group");
}

const commitTimeline = [];

try {
  await main();
  console.log(JSON.stringify({ status: "passed", ...evidence }, null, 2));
} catch (error) {
  // A failed assertion alone cannot tell a probe race from a zfb publication
  // fault (#369), so print the interleaved driver, SSE and zfb timeline.
  const ms = (at) => Math.round(at);
  const timeline = [
    ...commitTimeline.flatMap(({ generation, startedAt, committedAt }) => [
      `${ms(startedAt)} driver start generation=${generation}`,
      `${ms(committedAt)} driver commit generation=${generation}`,
    ]),
    ...sseEvents.map(({ at, event, data }) => `${ms(at)} sse ${event} ${String(data).slice(0, 160)}`),
    ...stderrLines.slice(-200).map(({ at, line }) => `${ms(at)} zfb ${line}`),
  ].sort((a, b) => Number(a.split(" ")[0]) - Number(b.split(" ")[0]));
  console.error(`probe failure timeline (ms since probe start):\n${timeline.slice(-250).join("\n")}`);
  throw error;
} finally {
  if (child && child.exitCode === null) {
    try { process.kill(-child.pid, "SIGTERM"); } catch {}
    const exited = await Promise.race([child.exited.then(() => true), delay(5_000).then(() => false)]);
    if (!exited) {
      try { process.kill(-child.pid, "SIGKILL"); } catch {}
      await child.exited;
    }
    assert.deepEqual(await waitForEmptyGroup(child.pid), [], "every zfb group process must exit");
  }
  cleanup();
}
