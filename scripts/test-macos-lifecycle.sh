#!/usr/bin/env bash
set -euo pipefail

# Packaged process-lifecycle acceptance for issue #323 (macOS arm64).
#
# Each scenario launches the given fresh bundle with an isolated HOME/config,
# records host / zfb sidecar / compiler-worker PID, PPID and PGID tables, then
# interrupts the runtime at a specific point and measures teardown:
#   cold-quit     App Quit during the first cold config/island compilation.
#   cold-cancel   Main-window close during the same cold compilation. The
#                 runtime must stop; with no other window the host exits too
#                 (recorded either way, held to the same bound).
#   rebuild-quit  Settings apply (port change) restarts the sidecar; App Quit
#                 while the replacement generation is still compiling.
#   supersede     Two Settings applies back to back; the superseded
#                 generation's group exits while the app keeps running, and the
#                 final generation becomes ready.
#   refresh-cancel  Edit a source and, once generation 1 has started
#                 rebuilding it, press Command-R (Reload Documentation): the
#                 old group exits, generation 1's rebuild is withdrawn as
#                 superseded, and generation 2 serves the edit on the same port.
#   watchers      Two sources (Claude Code and Codex rules) edited at the same
#                 instant publish together under one generation; after a
#                 Settings restart, only the new generation's watchers publish
#                 (issue #175).
#   host-term     Direct SIGTERM to the probe-owned host PID, not Quit. The
#                 owned sidecar group must empty and the loopback port must
#                 release within the same teardown budget (issue #348).
#   host-int      Direct SIGINT to the probe-owned host PID, same assertions.
# A foreign process and a foreign loopback listener started beforehand must
# survive every scenario. Node is a failing sentinel on PATH, and no owned
# group may contain a Node or plugin-host process at any sample. Teardown is
# observed, never assisted: the probe signals only after an assertion failed.

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd -P)"
source "$SCRIPT_DIR/lib/macos-probe.sh"
source "$SCRIPT_DIR/lib/launch-fixture.sh"

usage() {
  echo "Usage: bash scripts/test-macos-lifecycle.sh --bundle /absolute/path/CCResDoc.app [scenario...]"
  echo "Scenarios: cold-quit cold-cancel rebuild-quit supersede refresh-cancel watchers host-term host-int (default: all)"
}
if [[ "${1:-}" == --help ]]; then usage; exit 0; fi
if [[ "${1:-}" != --bundle || $# -lt 2 ]]; then usage >&2; exit 2; fi
APP_PATH="$2"
shift 2
SCENARIOS=("$@")
if (( ${#SCENARIOS[@]} == 0 )); then SCENARIOS=(cold-quit cold-cancel rebuild-quit supersede refresh-cancel watchers host-term host-int); fi
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
  echo "SKIP lifecycle: requires macOS arm64" >&2
  exit 77
fi
probe_host_version
probe_bundle "$APP_PATH"
probe_preflight
if [[ "$(native_app accessibility)" != trusted ]]; then
  echo "BLOCKED lifecycle: Accessibility must be available to the invoking terminal" >&2
  exit 77
fi
if lsof -nP -tiTCP:4892 -sTCP:LISTEN >/dev/null 2>&1; then
  echo "BLOCKED lifecycle: port 4892 already has a listener this probe does not own" >&2
  exit 77
fi

# The documented sidecar shutdown is TERM, at most 1 s, then KILL, at most
# 1 s (src-tauri/src/main.rs). Allow AppKit's quit dispatch on top of that.
SHUTDOWN_BOUND_MS="${CCRESDOC_LIFECYCLE_BOUND_MS:-5000}"
EVIDENCE_ROOT="${CCRESDOC_EVIDENCE_DIR:-}"
FOREIGN_PID=""
FOREIGN_LISTENER_PID=""
FOREIGN_PORT=""
SEEN_GROUPS=()
RESULTS=()

now_ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time()*1000'; }

cleanup() {
  local status=$?
  trap - EXIT
  trap '' INT TERM
  if [[ -n "${PROBE_DIR:-}" ]]; then
    probe_quit || status=1
    probe_save_logs "lifecycle-${SCENARIO:-setup}" || status=1
    probe_remove_directory || status=1
  fi
  stop_foreign || status=1
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

start_foreign() {
  local info
  info="$(mktemp "${TMPDIR:-/tmp}/ccresdoc-lifecycle-foreign.XXXXXX")"
  /bin/sleep 86400 &
  FOREIGN_PID=$!
  node --input-type=module - "$info" >/dev/null 2>&1 <<'NODE' &
import { createServer } from "node:net";
import { writeFileSync } from "node:fs";
const server = createServer((socket) => socket.end("HTTP/1.0 200 OK\r\nContent-Length: 7\r\n\r\nforeign"));
server.listen({ host: "127.0.0.1", port: 0 }, () => writeFileSync(process.argv.at(-1), String(server.address().port)));
process.once("SIGTERM", () => server.close(() => process.exit(0)));
NODE
  FOREIGN_LISTENER_PID=$!
  for _ in $(seq 1 100); do [[ -s "$info" ]] && break; sleep 0.05; done
  FOREIGN_PORT="$(cat "$info")"
  rm -f "$info"
  [[ "$FOREIGN_PORT" =~ ^[0-9]+$ ]]
}

foreign_alive() {
  kill -0 "$FOREIGN_PID" 2>/dev/null &&
    kill -0 "$FOREIGN_LISTENER_PID" 2>/dev/null &&
    [[ "$(lsof -nP -tiTCP:"$FOREIGN_PORT" -sTCP:LISTEN 2>/dev/null)" == "$FOREIGN_LISTENER_PID" ]]
}

stop_foreign() {
  local pid
  for pid in "$FOREIGN_PID" "$FOREIGN_LISTENER_PID"; do
    [[ -n "$pid" ]] && kill -TERM "$pid" 2>/dev/null || true
  done
  for pid in "$FOREIGN_PID" "$FOREIGN_LISTENER_PID"; do
    [[ -n "$pid" ]] && wait "$pid" 2>/dev/null || true
  done
  FOREIGN_PID=""
  FOREIGN_LISTENER_PID=""
}

free_port() {
  node -e 'const s=require("net").createServer();s.listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'
}

remember_group() {
  local pgid="$1" seen
  for seen in "${SEEN_GROUPS[@]:-}"; do [[ "$seen" == "$pgid" ]] && return 0; done
  SEEN_GROUPS+=("$pgid")
}

owned_groups_alive() {
  local pgid
  for pgid in "${SEEN_GROUPS[@]:-}"; do
    [[ -n "$pgid" ]] && probe_group_alive "$pgid" && return 0
  done
  return 1
}

# The owned set: the host, every process in a captured sidecar group, and any
# direct host child. Commands are printed without environment.
snapshot() {
  local label="$1" out="$PROBE_DIR/tables.log" pgids
  pgids=" ${SEEN_GROUPS[*]:-} "
  {
    printf '## %s t=%s\n' "$label" "$(now_ms)"
    ps -axww -o pid=,ppid=,pgid=,stat=,command= | awk -v host="${APP_PID:-0}" -v groups="$pgids" \
      -v f1="$FOREIGN_PID" -v f2="$FOREIGN_LISTENER_PID" '
      { if ($1 == host || $2 == host || index(groups, " " $3 " ") || $1 == f1 || $1 == f2) print }'
  } >> "$out"
  if ps -axww -o pgid=,command= | awk -v groups="$pgids" 'index(groups, " " $1 " ")' |
     grep -Eq '(^|[ /])(node|plugin-host(\.mjs)?)( |$)'; then
    echo "error: a Node or plugin-host process ran inside an owned sidecar group ($label)" >&2
    return 1
  fi
}

sidecar_port() {
  sed -n 's/.*spawn_zfb_dev:.* port=\([0-9][0-9]*\)$/\1/p' "$HOST_LOG" 2>/dev/null | tail -n 1
}

spawn_count() {
  grep -c 'spawn_zfb_dev: pid=' "$HOST_LOG" 2>/dev/null || true
}

wait_new_sidecar() {
  local previous="$1" label="$2" attempt
  for attempt in $(seq 1 600); do
    probe_host_alive || probe_find_host || true
    if probe_capture_sidecar 2>/dev/null && [[ "$SIDECAR_PID" != "$previous" ]]; then
      remember_group "$SIDECAR_PID"
      snapshot "$label sidecar $SIDECAR_PID spawned"
      return 0
    fi
    sleep 0.05
  done
  echo "error: no new owned sidecar appeared ($label)" >&2
  return 1
}

docs_ready() {
  local port="$1" body
  body="$(curl -fsS --max-time 2 "http://127.0.0.1:$port/docs/" 2>/dev/null)" &&
    [[ "$body" == *"CCResDoc Resources"* ]]
}

wait_ready() {
  local port="$1" attempt
  for attempt in $(seq 1 300); do
    docs_ready "$port" && return 0
    probe_host_alive || return 1
    sleep 1
  done
  return 1
}

assert_compiling() {
  local port="$1"
  if docs_ready "$port"; then
    echo "error: /docs/ was already ready on $port; the interruption would not be during compilation" >&2
    return 1
  fi
}

# Wait for every captured group and the host (unless kept) to disappear.
measure_teardown() {
  local started="$1" keep_host="$2" host_gone="" groups_gone="" t
  while :; do
    t="$(now_ms)"
    if [[ -z "$groups_gone" ]] && ! owned_groups_alive; then groups_gone=$((t - started)); fi
    if [[ "$keep_host" == 0 && -z "$host_gone" ]] && ! probe_live "$APP_PID"; then host_gone=$((t - started)); fi
    if [[ -n "$groups_gone" && ( "$keep_host" == 1 || -n "$host_gone" ) ]]; then break; fi
    if (( t - started > SHUTDOWN_BOUND_MS * 3 )); then break; fi
    sleep 0.05
  done
  TEARDOWN_GROUPS_MS="${groups_gone:-timeout}"
  TEARDOWN_HOST_MS="${host_gone:-kept}"
  [[ "$keep_host" == 1 ]] && TEARDOWN_HOST_MS="kept"
  [[ "$TEARDOWN_GROUPS_MS" != timeout ]] && (( TEARDOWN_GROUPS_MS <= SHUTDOWN_BOUND_MS )) || {
    echo "error: owned sidecar groups outlived the ${SHUTDOWN_BOUND_MS} ms bound (${TEARDOWN_GROUPS_MS})" >&2
    return 1
  }
  if [[ "$keep_host" == 0 ]]; then
    [[ "$TEARDOWN_HOST_MS" != kept ]] && (( TEARDOWN_HOST_MS <= SHUTDOWN_BOUND_MS )) || {
      echo "error: host outlived the ${SHUTDOWN_BOUND_MS} ms bound (${TEARDOWN_HOST_MS})" >&2
      return 1
    }
  fi
}

assert_port_released() {
  local port
  for port in "$@"; do
    [[ -z "$port" ]] && continue
    if lsof -nP -tiTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
      echo "error: port $port still has a listener after teardown" >&2
      return 1
    fi
  done
}

app_quit_now() {
  local requested
  requested="$(native_app quit "$APP_PATH" "$APP_PID")"
  [[ "$requested" == requested ]]
}

close_main_window() {
  osascript -e "tell application \"System Events\" to tell (first application process whose unix id is $APP_PID)" \
    -e 'click (first button of window "CCResDoc" whose subrole is "AXCloseButton")' -e 'end tell' >/dev/null
}

begin_scenario() {
  SCENARIO="$1"
  echo "=== $SCENARIO ==="
  PROBE_DIR="$(mktemp -d /tmp/ccresdoc-lifecycle.XXXXXX)"
  PROBE_DIR="$(cd "$PROBE_DIR" && pwd -P)"
  PROBE_HOME="$PROBE_DIR/home"
  HOST_LOG="$PROBE_HOME/Library/Application Support/com.takazudo.ccresdoc/ccresdoc.log"
  SEEN_GROUPS=()
  SIDECAR_PID=""
  prepare_launch_fixture
  if [[ "$SCENARIO" == watchers ]]; then add_codex_source "ccresdoccodexinitial$RANDOM"; fi
  mkdir -p "$PROBE_DIR/sentinel-bin"
  printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> %q\nexit 97\n' "$PROBE_DIR/node-invocations.log" > "$PROBE_DIR/sentinel-bin/node"
  chmod +x "$PROBE_DIR/sentinel-bin/node"
  : > "$PROBE_DIR/node-invocations.log"
  foreign_alive
  probe_launch --env "PATH=$PROBE_DIR/sentinel-bin:$PATH"
  local attempt
  for attempt in $(seq 1 200); do
    probe_find_host && break
    sleep 0.05
  done
  probe_host_isolated
  snapshot "launched host $APP_PID"
}

end_scenario() {
  local result="$1"
  foreign_alive || { echo "error: foreign process or listener did not survive $SCENARIO" >&2; return 1; }
  [[ ! -s "$PROBE_DIR/node-invocations.log" ]] || { echo "error: Node sentinel was invoked during $SCENARIO" >&2; return 1; }
  if [[ -n "$EVIDENCE_ROOT" ]]; then
    mkdir -p "$EVIDENCE_ROOT"
    cp "$PROBE_DIR/tables.log" "$EVIDENCE_ROOT/lifecycle-$SCENARIO-tables.log"
  fi
  # Teardown already happened and was measured; this only reaps the waiter.
  probe_quit
  probe_save_logs "lifecycle-$SCENARIO"
  probe_remove_directory
  PROBE_DIR=""
  RESULTS+=("$result")
  echo "PASS $result"
}

scenario_cold() {
  local method="$1" port started
  begin_scenario "cold-$method"
  wait_new_sidecar "" "cold"
  port="$(sidecar_port)"
  # Give the cold compile time to fork its workers, but stay before readiness.
  sleep 1
  snapshot "cold compile in progress"
  assert_compiling "$port"
  started="$(now_ms)"
  if [[ "$method" == quit ]]; then
    app_quit_now
  else
    close_main_window
  fi
  measure_teardown "$started" 0
  snapshot "after $method"
  assert_port_released "$port" 4892
  end_scenario "cold-$method: groups gone ${TEARDOWN_GROUPS_MS} ms, host ${TEARDOWN_HOST_MS} after the interrupt; port $port released; foreign survived"
}

scenario_rebuild_quit() {
  local first second new_port started
  begin_scenario "rebuild-quit"
  wait_new_sidecar "" "initial"
  first="$SIDECAR_PID"
  wait_ready "$(sidecar_port)"
  new_port="$(free_port)"
  osascript "$SCRIPT_DIR/assert-app-settings-port.applescript" "$APP_PID" "$new_port"
  wait_new_sidecar "$first" "rebuild"
  second="$SIDECAR_PID"
  assert_compiling "$new_port"
  snapshot "rebuild compile in progress"
  started="$(now_ms)"
  app_quit_now
  measure_teardown "$started" 0
  snapshot "after quit"
  assert_port_released 4892 "$new_port"
  end_scenario "rebuild-quit: groups $first and $second gone ${TEARDOWN_GROUPS_MS} ms, host ${TEARDOWN_HOST_MS} ms after quit during the replacement compile"
}

scenario_supersede() {
  local first second third p2 p3 started t
  begin_scenario "supersede"
  wait_new_sidecar "" "initial"
  first="$SIDECAR_PID"
  wait_ready "$(sidecar_port)"
  p2="$(free_port)"
  osascript "$SCRIPT_DIR/assert-app-settings-port.applescript" "$APP_PID" "$p2"
  wait_new_sidecar "$first" "second generation"
  second="$SIDECAR_PID"
  p3="$(free_port)"
  [[ "$p3" != "$p2" ]] || p3="$(free_port)"
  osascript "$SCRIPT_DIR/assert-app-settings-port.applescript" "$APP_PID" "$p3"
  wait_new_sidecar "$second" "third generation"
  third="$SIDECAR_PID"
  started="$(now_ms)"
  while probe_group_alive "$first" || probe_group_alive "$second"; do
    t="$(now_ms)"
    if (( t - started > SHUTDOWN_BOUND_MS )); then
      echo "error: a superseded generation outlived the ${SHUTDOWN_BOUND_MS} ms bound" >&2
      snapshot "superseded timeout"
      return 1
    fi
    sleep 0.05
  done
  t=$(( $(now_ms) - started ))
  probe_host_alive
  wait_ready "$p3" || { echo "error: final generation never became ready on $p3" >&2; return 1; }
  snapshot "final generation ready on $p3"
  assert_port_released 4892 "$p2"
  started="$(now_ms)"
  app_quit_now
  measure_teardown "$started" 0
  assert_port_released "$p3"
  end_scenario "supersede: generations $first/$second exited ${t} ms after generation $third spawned; final ready on $p3; quit teardown ${TEARDOWN_GROUPS_MS} ms"
}

reload_enabled() {
  osascript -e "tell application \"System Events\" to tell (first application process whose unix id is $APP_PID)" \
    -e 'return enabled of menu item "Reload Documentation" of menu 1 of menu bar item "View" of menu bar 1' \
    -e 'end tell' 2>/dev/null
}

# After a generation switch, a superseded watcher may only log that its
# rebuild was withdrawn; any other line (republished, failed) is stale.
stale_watcher_lines() {
  local switch_line="$1" current="$2"
  tail -n +"$switch_line" "$HOST_LOG" | grep -E 'watch\[[0-9]+\]' | grep -v "watch\[$current\]" |
    grep -v 'superseded; rebuild withdrawn' || true
}

press_reload() {
  osascript -e "tell application \"System Events\" to tell (first application process whose unix id is $APP_PID)" \
    -e 'set frontmost to true' -e 'perform action "AXRaise" of window "CCResDoc"' \
    -e 'keystroke "r" using command down' -e 'end tell' >/dev/null
}

scenario_refresh_cancel() {
  local first term started t switch_line stale built attempt withdrawn
  begin_scenario "refresh-cancel"
  wait_new_sidecar "" "initial"
  first="$SIDECAR_PID"
  wait_ready 4892 || { echo "error: generation 1 never became ready" >&2; return 1; }
  for attempt in $(seq 1 300); do
    [[ "$(reload_enabled)" == true ]] && break
    sleep 0.1
  done
  [[ "$(reload_enabled)" == true ]] || { echo "error: Reload Documentation never became enabled" >&2; return 1; }
  term="ccresdocrefresh$RANDOM"
  built="$(grep -c "launch\[1\]: source $SOURCE_ID " "$HOST_LOG" || true)"
  write_launch_skill refresh-cancel "$term"
  # Press Command-R only once generation 1's watcher has generated the
  # edit, so the reload lands during its promotion/readiness wait.
  for attempt in $(seq 1 300); do
    (( $(grep -c "launch\[1\]: source $SOURCE_ID " "$HOST_LOG" || true) > built )) && break
    sleep 0.05
  done
  (( $(grep -c "launch\[1\]: source $SOURCE_ID " "$HOST_LOG" || true) > built )) ||
    { echo "error: generation 1 never started rebuilding the edited source" >&2; return 1; }
  press_reload
  wait_new_sidecar "$first" "reload during rebuild"
  started="$(now_ms)"
  while probe_group_alive "$first"; do
    t="$(now_ms)"
    if (( t - started > SHUTDOWN_BOUND_MS )); then
      echo "error: the reloaded generation outlived the ${SHUTDOWN_BOUND_MS} ms bound" >&2
      snapshot "reload timeout"
      return 1
    fi
    sleep 0.05
  done
  t=$(( $(now_ms) - started ))
  probe_host_alive
  wait_ready 4892 || { echo "error: generation 2 never became ready after Reload" >&2; return 1; }
  for attempt in $(seq 1 60); do
    index_has 4892 "$SOURCE_ID" "$term" && break
    sleep 1
  done
  index_has 4892 "$SOURCE_ID" "$term" || { echo "error: generation 2 does not serve the edit made before Reload" >&2; return 1; }
  switch_line="$(grep -n 'launch\[2\]: start' "$HOST_LOG" | head -n 1 | cut -d: -f1)"
  [[ "$switch_line" =~ ^[0-9]+$ ]] || { echo "error: Command-R did not start generation 2" >&2; return 1; }
  stale="$(stale_watcher_lines "$switch_line" 2)"
  [[ -z "$stale" ]] || { echo "error: generation 1's watcher acted after Reload: $stale" >&2; return 1; }
  withdrawn="$(tail -n +"$switch_line" "$HOST_LOG" | grep -c "watch\[1\]: source $SOURCE_ID superseded; rebuild withdrawn" || true)"
  (( withdrawn > 0 )) || { echo "error: Reload did not land during generation 1's rebuild (no withdrawn rebuild logged)" >&2; return 1; }
  snapshot "generation 2 ready after Reload"
  started="$(now_ms)"
  app_quit_now
  measure_teardown "$started" 0
  assert_port_released 4892
  end_scenario "refresh-cancel: generation 1 group exited ${t} ms after the Reload sidecar spawned; edit served by generation 2; generation-1 rebuild withdrawn as superseded; quit teardown ${TEARDOWN_GROUPS_MS} ms"
}

add_codex_source() {
  CODEX_ROOT="$PROBE_DIR/codex"
  mkdir -p "$CODEX_ROOT"
  printf '# Codex probe\n\nCodex watcher marker %s.\n' "$1" > "$CODEX_ROOT/AGENTS.md"
  cat >> "$CONFIG_PATH" <<TOML

[[document_sources]]
id = "codex-source"
label = "Synthetic Codex Notes"
enabled = true
root = $(node -p 'JSON.stringify(process.argv[1])' "$CODEX_ROOT")
mount = "codex-notes"

[document_sources.scan_root]
kind = "same"

[document_sources.rules]
kind = "codex"
definition_version = 1
TOML
}

republish_count() {
  grep -c "watch\[[0-9]*\]: source ${1:-.*} republished" "$HOST_LOG" 2>/dev/null || true
}

index_has() {
  local port="$1" source_id="$2" term="$3"
  curl -fsS --max-time 3 "http://127.0.0.1:$port/docs/search-index.json" 2>/dev/null |
    jq -e --arg prefix "$source_id:" --arg term "$term" \
      'any(.[]; (.id | startswith($prefix)) and ([.title, .description, .body] | join(" ") | contains($term)))' >/dev/null
}

landing_marker() {
  curl -fsS --max-time 5 "http://127.0.0.1:$1/docs/$2/" 2>/dev/null |
    sed -n 's/.*data-ccresdoc-generation="\([^"]*\)".*/\1/p' | head -n 1
}

# Edit both sources at once, then wait for the host's next republish and for
# both terms in search. Both landings must name the same generation marker.
concurrent_edit() {
  local port="$1" label="$2" claude_term="$3" codex_term="$4" claude_before codex_before attempt claude_marker codex_marker
  claude_before="$(republish_count "$SOURCE_ID")"
  codex_before="$(republish_count codex-source)"
  local claude_writer codex_writer
  write_launch_skill "$label" "$claude_term" &
  claude_writer=$!
  printf '# Codex probe\n\nCodex watcher marker %s.\n' "$codex_term" > "$CODEX_ROOT/AGENTS.md" &
  codex_writer=$!
  # Never a bare wait: the foreign fixtures and LaunchServices waiter are jobs too.
  wait "$claude_writer" "$codex_writer"
  for attempt in $(seq 1 180); do
    # Each source's own watcher must finish, or a still-queued generation-1
    # callback could log after the next generation starts.
    if (( $(republish_count "$SOURCE_ID") > claude_before && $(republish_count codex-source) > codex_before )) && index_has "$port" "$SOURCE_ID" "$claude_term" &&
       index_has "$port" codex-source "$codex_term"; then
      claude_marker="$(landing_marker "$port" "$SOURCE_MOUNT")"
      codex_marker="$(landing_marker "$port" codex-notes)"
      if [[ -n "$claude_marker" && "$claude_marker" == "$codex_marker" ]]; then
        CONCURRENT_MARKER="$claude_marker"
        return 0
      fi
    fi
    sleep 1
  done
  echo "error: concurrent Claude/Codex edits ($label) never published together under one generation" >&2
  return 1
}

scenario_host_signal() {
  local signal="$1" port started
  begin_scenario "host-$signal"
  wait_new_sidecar "" "initial"
  wait_ready "$(sidecar_port)" || { echo "error: host never became ready before $signal" >&2; return 1; }
  port="$(sidecar_port)"
  snapshot "ready before $signal"
  started="$(now_ms)"
  # Signal only the probe-owned host PID. The sidecar group is a different
  # process group and must be torn down by the host's Quit path.
  kill -s "$signal" "$APP_PID"
  measure_teardown "$started" 0
  snapshot "after $signal"
  assert_port_released "$port" 4892
  end_scenario "host-$signal: groups gone ${TEARDOWN_GROUPS_MS} ms, host ${TEARDOWN_HOST_MS} ms after $signal to host PID $APP_PID; port $port released; foreign survived"
}

scenario_watchers() {
  local first p2 switch_line stale
  begin_scenario "watchers"
  wait_new_sidecar "" "initial"
  first="$SIDECAR_PID"
  wait_ready "$(sidecar_port)"
  concurrent_edit 4892 concurrent-one "ccresdocclaudeone$RANDOM" "ccresdoccodexone$RANDOM"
  local marker_one="$CONCURRENT_MARKER"
  p2="$(free_port)"
  osascript "$SCRIPT_DIR/assert-app-settings-port.applescript" "$APP_PID" "$p2"
  wait_new_sidecar "$first" "generation switch"
  wait_ready "$p2" || { echo "error: generation 2 never became ready on $p2" >&2; return 1; }
  switch_line="$(grep -n 'launch\[2\]: start' "$HOST_LOG" | head -n 1 | cut -d: -f1)"
  [[ "$switch_line" =~ ^[0-9]+$ ]] || { echo "error: no generation 2 launch in the host log" >&2; return 1; }
  concurrent_edit "$p2" concurrent-two "ccresdocclaudetwo$RANDOM" "ccresdoccodextwo$RANDOM"
  stale="$(stale_watcher_lines "$switch_line" 2)"
  if [[ -n "$stale" ]]; then
    echo "error: a superseded generation's watcher published after the switch: $stale" >&2
    return 1
  fi
  [[ "$CONCURRENT_MARKER" != "$marker_one" ]] || { echo "error: generation marker did not advance across publications" >&2; return 1; }
  snapshot "watchers after generation switch"
  app_quit_now
  measure_teardown "$(now_ms)" 0
  assert_port_released 4892 "$p2"
  end_scenario "watchers: concurrent Claude+Codex edits published under one marker in generation 1 and 2; no generation-1 watcher publication after the switch"
}

start_foreign
for SCENARIO in "${SCENARIOS[@]}"; do
  case "$SCENARIO" in
    cold-quit) scenario_cold quit ;;
    cold-cancel) scenario_cold cancel ;;
    rebuild-quit) scenario_rebuild_quit ;;
    supersede) scenario_supersede ;;
    refresh-cancel) scenario_refresh_cancel ;;
    watchers) scenario_watchers ;;
    host-term) scenario_host_signal TERM ;;
    host-int) scenario_host_signal INT ;;
    *) echo "error: unknown scenario $SCENARIO" >&2; exit 2 ;;
  esac
done
foreign_alive
for result in "${RESULTS[@]}"; do echo "RESULT $result"; done
echo "PASS packaged lifecycle: ${#RESULTS[@]} scenario(s); foreign process and listener survived; no kill-by-name or kill-by-port"
