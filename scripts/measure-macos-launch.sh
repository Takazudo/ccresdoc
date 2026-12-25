#!/usr/bin/env bash
set -euo pipefail

# Cold and warm launch timing for a packaged bundle (macOS arm64). Each pair is
# a launch with a fresh temporary HOME (the app copies its workspace), a normal
# quit, then a launch with the same HOME (the copy is skipped).
# CCRESDOC_MEASURE_TIMEOUT_S bounds each launch (default 300);
# CCRESDOC_EVIDENCE_DIR keeps the host and process logs.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd -P)"
source "$SCRIPT_DIR/lib/macos-probe.sh"
source "$SCRIPT_DIR/lib/launch-fixture.sh"
SAMPLER="$SCRIPT_DIR/lib/launch-sampler.mjs"

usage() {
  echo "Usage: bash scripts/measure-macos-launch.sh --bundle /absolute/path/CCResDoc.app [pairs]"
}

if [[ "${1:-}" == --help ]]; then usage; exit 0; fi
if [[ "${1:-}" != --bundle || $# -lt 2 || $# -gt 3 ]]; then usage >&2; exit 2; fi
APP_PATH="$2"
PAIRS="${3:-3}"
DEADLINE_S="${CCRESDOC_MEASURE_TIMEOUT_S:-300}"
if [[ ! "$PAIRS" =~ ^[1-9][0-9]*$ || ! "$DEADLINE_S" =~ ^[1-9][0-9]*$ ]]; then usage >&2; exit 2; fi
if [[ "$APP_PATH" != /* || "$APP_PATH" != *.app || ! -d "$APP_PATH" ]]; then
  echo "error: provide an absolute path to a fresh CCResDoc.app" >&2
  exit 2
fi
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
  echo "SKIP launch measurement: requires macOS arm64" >&2
  exit 77
fi
probe_host_version
probe_bundle "$APP_PATH"
probe_preflight

PORT=4892
port_free() { ! lsof -nP -tiTCP:"$PORT" -sTCP:LISTEN >/dev/null 2>&1; }
if ! port_free; then
  echo "BLOCKED launch measurement: port $PORT already has a listener this probe does not own" >&2
  exit 77
fi

if [[ -n "${CCRESDOC_EVIDENCE_DIR:-}" ]]; then mkdir -p "$CCRESDOC_EVIDENCE_DIR"; fi

SAMPLER_PID=""
PROBE_DIR=""
RESULT_DIR=""
LABEL="setup"

cleanup() {
  local status=$?
  trap - EXIT
  trap '' INT TERM
  if [[ -n "$SAMPLER_PID" ]]; then
    kill "$SAMPLER_PID" 2>/dev/null || true
    wait "$SAMPLER_PID" 2>/dev/null || true
  fi
  probe_quit || status=1
  if [[ -n "$PROBE_DIR" ]]; then
    probe_save_logs "measure-$LABEL" || status=1
    probe_remove_directory || status=1
  fi
  if [[ -n "$RESULT_DIR" ]]; then
    (cd "$RESULT_DIR/.." && rm -rf "./$(basename "$RESULT_DIR")") || status=1
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time()*1000'; }

# probe_launch calls this right before `open`: the sampler must already be
# polling when the launch is requested.
probe_before_open() {
  local offset=0 options attempt
  if [[ -f "$HOST_LOG" ]]; then offset="$(wc -c < "$HOST_LOG" | tr -d ' ')"; fi
  options="$(node -e '
    const [log, offset, executable, mode, port, deadline, out, route, term] = process.argv.slice(1);
    console.log(JSON.stringify({
      log, executable, mode, out, offset: Number(offset), port: Number(port), deadlineMs: deadline * 1000,
      pages: [
        { name: "docs_served", path: "/docs/", contains: ["CCResDoc Resources"] },
        { name: "source_served", path: route, contains: [term] },
      ],
    }));
  ' "$HOST_LOG" "$offset" "$APP_PATH/Contents/MacOS/ccresdoc" "$MODE" "$PORT" "$DEADLINE_S" "$SAMPLE" \
    "$(launch_fixture_route "$INITIAL_SLUG")" "$INITIAL_TERM")" || return 1
  node "$SAMPLER" sample "$options" &
  SAMPLER_PID=$!
  for attempt in $(seq 1 100); do
    [[ -e "$SAMPLE.armed" ]] && break
    sleep 0.05
  done
  [[ -e "$SAMPLE.armed" ]] || return 1
  LAUNCHED_AT="$(now_ms)"
}

# The timings are only kept when the observed host, sidecar and listener turn
# out to be the ones this probe owns.
verify_owned() {
  local observed_host observed_sidecar
  read -r observed_host observed_sidecar < <(node -p \
    'const r=JSON.parse(require("fs").readFileSync(process.argv[1]));`${r.hostPid} ${r.sidecarPid}`' "$SAMPLE")
  probe_find_host && [[ "$APP_PID" == "$observed_host" ]] && probe_host_isolated &&
    probe_capture_sidecar && [[ "$SIDECAR_PID" == "$observed_sidecar" ]] &&
    [[ "$(lsof -nP -tiTCP:"$PORT" -sTCP:LISTEN | sort -u)" == "$SIDECAR_PID" ]]
}

launch_once() {
  MODE="$1"
  LABEL="pair$PAIR-$MODE"
  SAMPLE="$RESULT_DIR/$LABEL.json"
  if ! port_free; then
    echo "error: port $PORT is occupied before the $MODE launch" >&2
    return 1
  fi
  probe_launch
  while probe_live "$SAMPLER_PID"; do
    if ! probe_live "$APP_OPEN_PID"; then
      echo "error: the app exited during the $MODE launch" >&2
      return 1
    fi
    sleep 0.5
  done
  local status=0
  wait "$SAMPLER_PID" || status=$?
  SAMPLER_PID=""
  if (( status != 0 )); then return 1; fi
  if ! verify_owned; then
    echo "error: the timed $MODE launch is not verifiably owned by this probe" >&2
    return 1
  fi
  node -e '
    const fs = require("fs");
    const [file, pair, launchedAt] = process.argv.slice(1);
    const result = JSON.parse(fs.readFileSync(file));
    fs.writeFileSync(file, JSON.stringify({ ...result, pair: Number(pair), launchedAt: Number(launchedAt) }));
  ' "$SAMPLE" "$PAIR" "$LAUNCHED_AT"
  echo "pair $PAIR $MODE: usable after $(( $(node -p 'JSON.parse(require("fs").readFileSync(process.argv[1])).at.page_served' "$SAMPLE") - LAUNCHED_AT )) ms"
  # Let the host finish its own readiness pass before the normal Quit, then let
  # the machine settle before the next launch. Neither wait is timed.
  sleep 5
  probe_quit
  probe_save_logs "measure-$LABEL"
  sleep 5
}

version_of() {
  node -p 'JSON.parse(require("fs").readFileSync(process.argv[1])).version' \
    "$APP_PATH/Contents/Resources/runtime-workspace/app/node_modules/@takazudo/$1/package.json"
}

META="$(node -e '
  const [macos, build, model, zfb, zudoDoc] = process.argv.slice(1);
  console.log(JSON.stringify({ macos, build, model, zfb, zudo_doc: zudoDoc }));
' "$(sw_vers -productVersion)" "$(sw_vers -buildVersion)" "$(sysctl -n hw.model)" \
  "$(version_of zfb)" "$(version_of zudo-doc)")"

RESULT_DIR="$(mktemp -d /tmp/ccresdoc-measure-results.XXXXXX)"
RESULTS=()
for PAIR in $(seq 1 "$PAIRS"); do
  echo "=== Pair $PAIR/$PAIRS ==="
  PROBE_DIR="$(mktemp -d /tmp/ccresdoc-measure.XXXXXX)"
  PROBE_DIR="$(cd "$PROBE_DIR" && pwd -P)"
  PROBE_HOME="$PROBE_DIR/home"
  HOST_LOG="$PROBE_HOME/Library/Application Support/com.takazudo.ccresdoc/ccresdoc.log"
  prepare_launch_fixture
  for mode in cold warm; do
    launch_once "$mode"
    RESULTS+=("$SAMPLE")
  done
  probe_remove_directory
  PROBE_DIR=""
done
node "$SAMPLER" report "$META" "${RESULTS[@]}"
