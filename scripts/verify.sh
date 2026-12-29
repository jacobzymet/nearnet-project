#!/usr/bin/env bash
# Nearnet verification runner (compatible with macOS bash 3.2 and Linux bash).
#
# Usage:
#   bash scripts/verify.sh --pre-check   # Validate checked-in results before regenerating runs
#   bash scripts/verify.sh --quick       # Default: non-mutating check (preserves recorded results)
#   bash scripts/verify.sh --full        # Full regeneration: timed runs, batch, analyze, paper
#   bash scripts/verify.sh --dry-run     # Print commands without executing

set -euo pipefail

export PLAYWRIGHT_SKIP_BROWSER_GC=1

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

PYTHON="${PYTHON:-.venv/bin/python}"
MODE="quick"
DRY_RUN=0
SKIP_DASHBOARD=0

usage() {
  cat <<'EOF'
Nearnet verification runner (compatible with macOS bash 3.2 and Linux bash).

Usage:
  bash scripts/verify.sh --pre-check   # Validate checked-in results before regenerating runs
  bash scripts/verify.sh --quick       # Default: non-mutating check (preserves recorded results)
  bash scripts/verify.sh --full        # Full regeneration: timed runs, batch, analyze, paper, re-check
  bash scripts/verify.sh --dry-run     # Print commands without executing
  bash scripts/verify.sh --skip-dashboard  # Omit dashboard build/tests (used when CI runs dashboard separately)
EOF
}

for arg in "$@"; do
  case "$arg" in
    --pre-check) MODE="pre-check" ;;
    --quick)     MODE="quick" ;;
    --full)      MODE="full" ;;
    --dry-run)   DRY_RUN=1 ;;
    --skip-dashboard) SKIP_DASHBOARD=1 ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    local hint=""
    case "$1" in
      cargo)   hint="Install Rust 1.89+ from https://rustup.rs and rerun 'make setup'." ;;
      openssl) hint="Install OpenSSL, then rerun 'make setup'." ;;
      certutil) hint="Install NSS tools: 'brew install nss' on macOS or 'sudo apt-get install -y libnss3-tools' on Ubuntu." ;;
      npm)     hint="Install Node.js 22 with npm, then rerun 'make setup'." ;;
      latexmk) hint="Install TeX Live or MacTeX with latexmk to build the paper." ;;
    esac
    echo "ERROR: required command not found on PATH: $1" >&2
    if [[ -n "$hint" ]]; then
      echo "  $hint" >&2
    fi
    exit 1
  fi
}

check_python() {
  if [[ "$DRY_RUN" -eq 1 ]]; then return 0; fi
  if [[ ! -x "$PYTHON" ]]; then
    echo "ERROR: Python virtualenv not found at $PYTHON. Run 'make setup' first." >&2
    exit 1
  fi
}

require_common_commands() {
  if [[ "$DRY_RUN" -eq 1 ]]; then return 0; fi
  local extra="${1:-}"
  require_cmd cargo
  require_cmd openssl
  require_cmd certutil
  require_cmd npm
  if [[ -n "$extra" ]]; then
    require_cmd "$extra"
  fi
  check_python
}

TMP_DIR=""
PASSED=0
FAILED=0
SUMMARY=()

cleanup() {
  if [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]]; then
    rm -rf "$TMP_DIR"
  fi
  if [[ "$DRY_RUN" -eq 0 ]]; then
    echo
    echo "Verification summary ($MODE): $PASSED passed, $FAILED failed"
    if [[ "${#SUMMARY[@]}" -gt 0 ]]; then
      local line
      for line in "${SUMMARY[@]}"; do
        echo "  $line"
      done
    fi
    if [[ "$FAILED" -gt 0 ]]; then
      echo "See docs/verification.md for recovery steps."
    fi
  fi
}
trap cleanup EXIT

ensure_tmp_dir() {
  if [[ -z "$TMP_DIR" ]]; then
    TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/nearnet-verify.XXXXXX")"
  fi
}

run_step() {
  local label="$1"
  shift
  if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "[dry-run] $label: $*"
    return 0
  fi
  echo "==> $label"
  local start end elapsed
  start=$(date +%s)
  if "$@"; then
    end=$(date +%s)
    elapsed=$((end - start))
    PASSED=$((PASSED + 1))
    SUMMARY+=("PASS  ${elapsed}s  $label")
  else
    end=$(date +%s)
    elapsed=$((end - start))
    FAILED=$((FAILED + 1))
    SUMMARY+=("FAIL  ${elapsed}s  $label")
    echo "FAILED: $label" >&2
    return 1
  fi
}

check_recorded_results() {
  "$PYTHON" scripts/paper_digest.py || return 1
  "$PYTHON" scripts/resource_table.py || return 1
  "$PYTHON" scripts/test_study.py || return 1
  "$PYTHON" scripts/check_study.py || return 1
  "$PYTHON" lab/test_evidence.py || return 1
  "$PYTHON" lab/demo_suite/test_demo_and_horizons.py || return 1
  "$PYTHON" lab/evidence.py --check-results
}

run_result_checks() {
  run_step "Recorded results presence and pass-status check" check_recorded_results
  run_step "Post-clone analysis integrity check" "$PYTHON" lab/analyze.py --check
}

run_common_steps() {
  run_result_checks
  run_step "License and attribution verification" "$PYTHON" lab/licenses.py --verify
  run_step "Rust unit and property tests" cargo test --locked
  run_step "Build debug Rust binaries" cargo build --locked --bins
}

run_demo_preserving_results() {
  ensure_tmp_dir || return 1
  "$PYTHON" lab/demo.py --test --out "$TMP_DIR/demo.json"
}

regenerate_analysis() {
  "$PYTHON" scripts/check_study.py --raw || return 1
  "$PYTHON" lab/analyze.py || return 1
  "$PYTHON" scripts/resource_table.py --write || return 1
  "$PYTHON" scripts/check_study.py
}

run_dashboard_checks() {
  require_cmd npm
  npm --prefix dashboard run typecheck || return 1
  npm --prefix dashboard run build || return 1
  npm --prefix dashboard test || return 1
  "$PYTHON" dashboard/test_server.py || return 1
  "$PYTHON" dashboard/smoke_test.py
}

case "$MODE" in
  pre-check)
    check_python
    run_result_checks
    ;;
  quick)
    require_common_commands
    run_common_steps
    run_step "Build release orbit and trunk binaries" cargo build --locked --release --bin orbit --bin trunk
    run_step "Orbital analytic and CGR verification" ./target/debug/orbit verify
    run_step "Scheduled carriage test (no-write)" "$PYTHON" lab/carriage.py --no-write
    run_step "Interoperability vector verification" "$PYTHON" lab/vectors.py --verify
    run_step "Multi-process mTLS federation suite (no-write)" "$PYTHON" lab/federation.py --no-write
    run_step "Matched virtual/live peer replay suite (no-write)" "$PYTHON" lab/replay.py --no-write --profile debug
    run_step "Browser relay failover and no retry" "$PYTHON" lab/failover.py --no-write
    run_step "Shared-trunk 2B contention suite (no-write)" "$PYTHON" lab/trunk.py --no-write --skip-build
    run_step "Headless browser and vault demo suite (temp output)" run_demo_preserving_results
    if [[ "$SKIP_DASHBOARD" -eq 0 ]]; then
      run_step "Dashboard TypeScript build and Playwright smoke test" run_dashboard_checks
    fi
    ;;
  full)
    require_common_commands latexmk
    if [[ "$DRY_RUN" == 0 ]]; then bash scripts/check-recording.sh; fi
    run_common_steps
    run_step "Build release Rust binaries" cargo build --locked --release --bins
    run_step "Orbital analytic and CGR verification" ./target/debug/orbit verify
    run_step "Scheduled carriage suite" "$PYTHON" lab/carriage.py
    run_step "Interoperability vector verification" "$PYTHON" lab/vectors.py --verify
    run_step "Multi-process mTLS federation suite" "$PYTHON" lab/federation.py
    run_step "Matched virtual/live peer replay suite" "$PYTHON" lab/replay.py --profile debug
    run_step "Browser relay failover and no retry" "$PYTHON" lab/failover.py
    run_step "Shared-trunk 2B contention suite" "$PYTHON" lab/trunk.py --skip-build
    run_step "Headless browser and vault demo suite" "$PYTHON" lab/demo.py --test
    run_step "Loopback browser pilot" "$PYTHON" lab/record.py pilot
    run_step "Unscaled 182 s light-time probe" "$PYTHON" lab/record.py physical
    run_step "Multi-fidelity study batch" "$PYTHON" lab/batch.py
    run_step "Regenerate analysis outputs" regenerate_analysis
    run_step "Re-verify analysis invariants" "$PYTHON" lab/analyze.py --check
    if [[ "$SKIP_DASHBOARD" -eq 0 ]]; then
      run_step "Dashboard TypeScript build and Playwright smoke test" run_dashboard_checks
    fi
    run_step "Paper build (latexmk)" bash paper/build.sh
    run_step "Post-regeneration recorded results and doc sync check" check_recorded_results
    run_step "Publication provenance and paper/doc sync check" "$PYTHON" lab/analyze.py --check --publication
    ;;
esac
