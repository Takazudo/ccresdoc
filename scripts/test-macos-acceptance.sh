#!/usr/bin/env bash
set -euo pipefail
if (( $# != 2 )) || [[ "$1" != /* || "$2" != /* ]]; then
  echo "Usage: bash scripts/test-macos-acceptance.sh /absolute/CCResDoc.app /absolute/new-evidence-directory" >&2
  exit 2
fi
if [[ "$(uname -s)" != Darwin || "$(uname -m)" != arm64 ]]; then
  echo "SKIP native acceptance: requires macOS arm64" >&2
  exit 77
fi
REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd -P)"
cd "$REPO_ROOT"
source "$REPO_ROOT/scripts/lib/macos-probe.sh"
source "$REPO_ROOT/scripts/lib/macos-evidence.sh"
probe_host_version
APP_PATH="$1"
REVISION="$(git rev-parse HEAD)"
# The evidence names HEAD as the bundle's source; a dirty tree cannot be one.
if [[ -n "$(git status --porcelain)" ]]; then
  echo "BLOCKED native acceptance: checkout has uncommitted changes; build and verify from a clean candidate SHA" >&2
  exit 1
fi
IDENTITY_SCRIPT="$REPO_ROOT/scripts/macos-bundle-identity.mjs"
export CCRESDOC_EVIDENCE_DIR="$2"
mkdir "$CCRESDOC_EVIDENCE_DIR"
echo "Native acceptance evidence: $CCRESDOC_EVIDENCE_DIR"
# Best effort: a verifier host may lack build tools for a retained bundle.
for probe in "sw_vers" "uname -m" "node --version" "pnpm --version" "rustc --version" \
  "cargo tauri --version" "git status --short"; do
  printf '$ %s\n' "$probe"
  $probe 2>&1 || printf '(unavailable: exit %s)\n' "$?"
done > "$CCRESDOC_EVIDENCE_DIR/host.log"
node "$IDENTITY_SCRIPT" "$APP_PATH" "$REVISION" > "$CCRESDOC_EVIDENCE_DIR/bundle.identity.json"

# Run every checker so each leaves evidence; exit with the first failure. A
# checker that would start beside a leftover app or 4892 listener is recorded
# as contaminated (exit 78) instead of blaming it for the earlier failure.
overall=0
checked() {
  local name="$1" status=0
  shift
  local running
  if ! running="$(native_app list)" || ! [[ "$running" =~ ^[0-9]+$ ]]; then
    echo "BLOCKED $name: could not list running CCResDoc instances" | tee "$CCRESDOC_EVIDENCE_DIR/$name.log" >&2
    printf '1\n' > "$CCRESDOC_EVIDENCE_DIR/$name.exit"
    if (( overall == 0 )); then overall=1; fi
    return 0
  fi
  if [[ "$running" != 0 || -n "$(lsof -nP -tiTCP:4892 -sTCP:LISTEN 2>/dev/null || true)" ]]; then
    echo "CONTAMINATED $name: a CCResDoc instance or port-4892 listener remains from an earlier checker" |
      tee "$CCRESDOC_EVIDENCE_DIR/$name.log" >&2
    printf '78\n' > "$CCRESDOC_EVIDENCE_DIR/$name.exit"
    status=78
  else
    run_evidenced_check "$name" "$@" || status=$?
  fi
  if (( status != 0 && overall == 0 )); then overall=$status; fi
}
checked package bash scripts/test-macos-package.sh --existing-bundle "$APP_PATH"
checked settings env "CCRESDOC_SETTINGS_APP=$APP_PATH" pnpm run test:macos-settings
checked launch bash scripts/test-launch.sh --bundle "$APP_PATH" --controls
exit "$overall"
