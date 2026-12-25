// Times one packaged launch for scripts/measure-macos-launch.sh. It only
// observes: it never signals a process.
//   sample <options.json>   poll until the launch is usable, write the result
//   report <meta.json> <result.json...>   print the table and the JSON
import { execFile } from "node:child_process";
import { closeSync, fstatSync, openSync, readFileSync, readSync, writeFileSync } from "node:fs";
import { connect } from "node:net";

export const INTERVAL_MS = 50;
const PHASES = [
  ["host_detected", "host process detected"],
  ["workspace", "workspace ready"],
  ["sidecar_spawned", "sidecar spawned"],
  ["port_listening", "port listening"],
  ["page_served", "pages served"],
];
// zfb 10.1.0 prints `dev startup: <name>` when a stage starts, with the time
// since its own start, so a stage lasts until the next line's time.
const ZFB_ISLANDS = "building and staging the islands bundle";
const ZFB_RENDERER = "bundling the renderer and registering routes";
const ZFB_SCAN = "scanning the startup file manifest";
const ZFB_COMMIT = "committing startup document state";
const ZFB_PARTS = [
  ["before_islands", "zfb: before the islands bundle"],
  ["islands_bundle", "zfb: islands bundle"],
  ["renderer_bundle", "zfb: renderer bundle and route registration"],
  ["startup_state", "zfb: file manifest and dependency graph"],
  ["until_served", "after zfb's last stage, until both pages answer"],
];

// Splits spawn -> pages served; null when zfb logged other stage names.
function zfbBreakdown(stages, spawnToServedMs) {
  const [islands, renderer, scan, commit] = [ZFB_ISLANDS, ZFB_RENDERER, ZFB_SCAN, ZFB_COMMIT].map((name) => {
    const found = stages.find((entry) => entry.stage === name);
    return found && Math.round(found.elapsed_s * 1000);
  });
  if ([islands, renderer, scan, commit].includes(undefined)) return null;
  return {
    before_islands: islands,
    islands_bundle: renderer - islands,
    renderer_bundle: scan - renderer,
    startup_state: commit - scan,
    until_served: spawnToServedMs - commit,
  };
}

async function sample(options) {
  const { log, offset, executable, mode, port: expectedPort, pages, deadlineMs, out } = options;
  const at = {};
  const zfbStages = [];
  const gaps = [];
  let hostPid = null;
  let sidecarPid = null;
  let port = null;
  let position = offset;
  let partial = "";
  let failure = null;
  let psCalls = 0;
  let psBusy = false;
  let connectBusy = false;
  let pageBusy = false;
  const started = Date.now();
  const cpuStart = process.cpuUsage();
  const mark = (name) => { at[name] ??= Date.now(); };

  const readLog = () => {
    let fd;
    try {
      fd = openSync(log, "r");
    } catch (error) {
      if (error.code === "ENOENT") return;
      throw error;
    }
    try {
      const size = fstatSync(fd).size;
      if (size <= position) return;
      const buffer = Buffer.alloc(size - position);
      const read = readSync(fd, buffer, 0, buffer.length, position);
      position += read;
      const lines = (partial + buffer.toString("utf8", 0, read)).split("\n");
      partial = lines.pop();
      lines.forEach(readLine);
    } finally {
      closeSync(fd);
    }
  };

  const readLine = (line) => {
    const copied = /resolve_workspace: (\(re\)copying|workspace ready)/.test(line);
    const reused = /resolve_workspace: reusing workspace/.test(line);
    if (mode === "cold" ? reused : copied) failure ??= `${mode} launch logged the wrong workspace line`;
    if (mode === "cold" ? /resolve_workspace: workspace ready/.test(line) : reused) mark("workspace");
    if (/\] launch\[\d+\]: start$/.test(line)) mark("launch_start");
    if (/\] launch\[\d+\]: source .* pages=\d+$/.test(line)) mark("content_generated");
    if (/\] (emit_launch_error|launch: )/.test(line)) failure ??= "the host logged a launch error";
    const spawning = line.match(/spawn_zfb_dev: bin=.* port=(\d+)$/);
    if (spawning) port = Number(spawning[1]);
    const spawned = line.match(/spawn_zfb_dev: pid=(\d+)$/);
    if (spawned) {
      if (sidecarPid !== null) failure ??= "the host spawned a second sidecar";
      sidecarPid = Number(spawned[1]);
      mark("sidecar_spawned");
    }
    const stage = line.match(/^info dev startup: (.+) \(([\d.]+)s elapsed\)$/);
    if (stage) zfbStages.push({ stage: stage[1], elapsed_s: Number(stage[2]) });
  };

  const findHost = () => {
    psBusy = true;
    psCalls += 1;
    execFile("ps", ["-axww", "-o", "pid=,command="], { maxBuffer: 1 << 24 }, (error, stdout) => {
      psBusy = false;
      if (error) return;
      for (const line of stdout.split("\n")) {
        const match = line.match(/^\s*(\d+) (.*)$/);
        if (match && match[2] === executable) {
          hostPid = Number(match[1]);
          mark("host_detected");
        }
      }
    });
  };

  const tryPort = () => {
    connectBusy = true;
    const socket = connect({ host: "127.0.0.1", port });
    socket.once("connect", () => { mark("port_listening"); socket.destroy(); });
    socket.once("error", () => socket.destroy());
    socket.once("close", () => { connectBusy = false; });
  };

  // zfb may hold a request until its routes are ready, so one request stays
  // in flight while the log keeps being sampled.
  const tryPages = async () => {
    pageBusy = true;
    try {
      for (const { name, path, contains } of pages) {
        if (at[name]) continue;
        const response = await fetch(`http://127.0.0.1:${port}${path}`, {
          signal: AbortSignal.timeout(Math.max(1, started + deadlineMs - Date.now())),
        });
        const body = await response.text();
        if (response.status !== 200 || !contains.every((text) => body.includes(text))) return;
        mark(name);
      }
      mark("page_served");
    } catch {
      // Refused or reset while zfb is still starting; the next tick retries.
    } finally {
      pageBusy = false;
    }
  };

  writeFileSync(`${out}.armed`, "");
  let previous = null;
  while (!failure && !PHASES.every(([name]) => at[name])) {
    const tick = Date.now();
    if (previous !== null) gaps.push(tick - previous);
    previous = tick;
    if (tick - started > deadlineMs) {
      const missing = PHASES.filter(([name]) => !at[name]).map(([, label]) => label);
      failure = `not reached within ${deadlineMs / 1000}s: ${missing.join(", ")}`;
      break;
    }
    readLog();
    if (port !== null && port !== expectedPort) failure ??= `the host chose port ${port}, not ${expectedPort}`;
    if (hostPid === null && !psBusy) findHost();
    if (port !== null && !at.port_listening && !connectBusy) tryPort();
    if (at.port_listening && !at.page_served && !pageBusy) void tryPages();
    await new Promise((done) => setTimeout(done, Math.max(0, INTERVAL_MS - (Date.now() - tick))));
  }
  // The pages can answer between ticks, after zfb logged its last stage.
  readLog();
  const cpu = process.cpuUsage(cpuStart);
  gaps.sort((a, b) => a - b);
  writeFileSync(out, `${JSON.stringify({
    mode,
    at,
    hostPid,
    sidecarPid,
    port,
    zfbStages,
    sampler: {
      interval_ms: INTERVAL_MS,
      median_gap_ms: gaps[Math.floor(gaps.length / 2)] ?? 0,
      max_gap_ms: gaps.at(-1) ?? 0,
      cpu_ms: Math.round((cpu.user + cpu.system) / 1000),
      ps_calls: psCalls,
    },
  })}\n`);
  if (failure) {
    console.error(`error: ${failure}`);
    process.exit(1);
  }
  process.exit(0);
}

export function statistics(values) {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  const median = sorted.length % 2 ? sorted[middle] : Math.round((sorted[middle - 1] + sorted[middle]) / 2);
  return { median, min: sorted[0], max: sorted.at(-1) };
}

export function summarize(results) {
  const summary = {};
  for (const mode of ["cold", "warm"]) {
    const runs = results.filter((run) => run.mode === mode).map((run) => {
      let before = run.launchedAt;
      const phases = {};
      const since = {};
      for (const [name] of PHASES) {
        phases[name] = run.at[name] - before;
        since[name] = run.at[name] - run.launchedAt;
        before = run.at[name];
      }
      const extra = {};
      for (const name of ["launch_start", "content_generated", "docs_served", "source_served"]) {
        if (run.at[name]) extra[name] = run.at[name] - run.launchedAt;
      }
      return {
        pair: run.pair,
        copy: mode === "cold" ? "copied" : "copy skipped",
        since_launch_ms: { ...since, ...extra },
        phase_ms: phases,
        zfb_breakdown_ms: zfbBreakdown(run.zfbStages ?? [], run.at.page_served - run.at.sidecar_spawned),
        zfb_stages: run.zfbStages,
        sampler: run.sampler,
      };
    });
    if (!runs.length) continue;
    const phases = {};
    const since = {};
    for (const [name] of PHASES) {
      phases[name] = statistics(runs.map((run) => run.phase_ms[name]));
      since[name] = statistics(runs.map((run) => run.since_launch_ms[name]));
    }
    const slowest = PHASES.map(([name]) => name).reduce((a, b) => (phases[b].median > phases[a].median ? b : a));
    let breakdown = null;
    if (runs.every((run) => run.zfb_breakdown_ms)) {
      breakdown = {};
      for (const [name] of ZFB_PARTS) breakdown[name] = statistics(runs.map((run) => run.zfb_breakdown_ms[name]));
    }
    summary[mode] = {
      runs,
      phase_ms: phases,
      since_launch_ms: since,
      zfb_breakdown_ms: breakdown,
      slowest_phase: slowest,
    };
  }
  return summary;
}

const seconds = (ms) => (ms / 1000).toFixed(2);

function align(rows) {
  const widths = rows[0].map((_, column) => Math.max(...rows.map((row) => row[column].length)));
  return rows.map((row) => row.map((cell, column) => cell.padEnd(widths[column])).join("  ").trimEnd());
}

const range = ({ min, max }) => `${seconds(min)}-${seconds(max)}`;

export function table(summary) {
  const lines = [];
  for (const [mode, data] of Object.entries(summary)) {
    const head = ["phase", ...data.runs.map((run) => `run ${run.pair}`), "median", "range"];
    const row = (label, key, field) => [
      label,
      ...data.runs.map((run) => seconds(run[field][key])),
      seconds(data[field][key].median),
      range(data[field][key]),
    ];
    lines.push(`${mode.toUpperCase()} (seconds; each phase is measured from the previous row, the first from the launch request)`);
    lines.push(...align([
      head,
      ...PHASES.map(([name, label]) =>
        row(name === "workspace" && mode === "warm" ? "workspace (copy skipped)" : label, name, "phase_ms")),
      row("total since launch request", "page_served", "since_launch_ms"),
    ]));
    lines.push(`slowest phase: ${PHASES.find(([name]) => name === data.slowest_phase)[1]}`);
    if (data.zfb_breakdown_ms) {
      lines.push("sidecar spawned -> pages served, split by zfb's own stage times:");
      lines.push(...align([head, ...ZFB_PARTS.map(([name, label]) => row(label, name, "zfb_breakdown_ms"))]));
    }
    lines.push("");
  }
  return lines.join("\n");
}

const [, , command, ...args] = process.argv;
if (command === "sample") {
  await sample(JSON.parse(args[0]));
} else if (command === "report") {
  const [meta, ...files] = args;
  const summary = summarize(files.map((file) => JSON.parse(readFileSync(file, "utf8"))));
  const report = {
    ...JSON.parse(meta),
    sampling_interval_ms: INTERVAL_MS,
    not_covered: [
      "the macOS disk cache is not cleared, so cold means a fresh HOME (workspace copy), not a cold disk",
      "Gatekeeper's first-open check is not included",
      "WebView navigation and rendering after the pages are served are not timed; the WebView is nonpersistent",
    ],
    ...summary,
  };
  console.log(table(summary));
  console.log(`Sampling interval: ${INTERVAL_MS} ms. Not covered: ${report.not_covered.join("; ")}.`);
  console.log(`JSON:\n${JSON.stringify(report, null, 2)}`);
}
