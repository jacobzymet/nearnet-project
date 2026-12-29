SHELL := /bin/bash

PYTHON ?= .venv/bin/python
PYTHON_VERSION ?= 3.13
CARGO ?= cargo
NPM ?= npm
DASHBOARD_DIR := dashboard

export PLAYWRIGHT_SKIP_BROWSER_GC := 1

.DEFAULT_GOAL := help

.PHONY: help setup setup-linux build build-debug build-release build-orbit-release \
	test-rust orbit-verify carriage vectors federation replay failover trunk demo demo-test \
	pilot physical batch analyze analyze-check geometry \
	dashboard-install dashboard-build dashboard-test dashboard \
	paper check verify test licenses lint experiments clean

help: ## Show available targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z0-9_-]+:.*## / {printf "  %-20s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

setup: ## Install Python venv, Playwright Firefox, Rust binaries, and dashboard npm packages
setup-linux: FIREFOX_FLAGS := --with-deps
setup-linux: ## Install Linux setup including Playwright Firefox OS libraries
setup setup-linux:
	@set -euo pipefail; \
	if ! test -x "$(PYTHON)"; then \
		if command -v uv >/dev/null 2>&1; then \
			uv venv --python "$(PYTHON_VERSION)" .venv; \
		elif command -v python$(PYTHON_VERSION) >/dev/null 2>&1; then \
			python$(PYTHON_VERSION) -m venv .venv; \
		elif python3 -c 'import sys; sys.exit("%d.%d" % sys.version_info[:2] != "$(PYTHON_VERSION)")' 2>/dev/null; then \
			python3 -m venv .venv; \
		else \
			echo "Install uv or Python $(PYTHON_VERSION) with venv support, then retry setup." >&2; exit 1; \
		fi; \
	fi; \
	"$(PYTHON)" -c 'import sys; sys.exit(0 if "%d.%d" % sys.version_info[:2] == "$(PYTHON_VERSION)" else "Expected Python $(PYTHON_VERSION) at $(PYTHON). Recreate the virtual environment or set PYTHON.")'; \
	if command -v uv >/dev/null 2>&1; then \
		uv pip install --python "$(PYTHON)" -r requirements.txt -r requirements-dev.txt; \
	else \
		"$(PYTHON)" -m pip install -r requirements.txt -r requirements-dev.txt; \
	fi
	PLAYWRIGHT_SKIP_BROWSER_GC=1 "$(PYTHON)" -m playwright install $(FIREFOX_FLAGS) firefox
	$(CARGO) build --locked --bins
	$(CARGO) build --locked --release --bins
	$(NPM) --prefix "$(DASHBOARD_DIR)" ci
	$(NPM) --prefix "$(DASHBOARD_DIR)" run typecheck
	$(NPM) --prefix "$(DASHBOARD_DIR)" run build
	@echo "Setup complete. Next: run 'make check' (non-mutating verification) or 'make demo'."

build-debug: ## Build all Rust binaries in debug mode (gate, study, trunk, peer, vault, orbit, carriage, replay)
	$(CARGO) build --locked --bins

build-release: ## Build all Rust binaries in release mode
	$(CARGO) build --locked --release --bins

build-orbit-release: ## Build only the release orbit binary used by the dashboard
	$(CARGO) build --locked --release --bin orbit

build: build-debug build-release dashboard-build ## Build all Rust binaries and dashboard TypeScript bundle

test-rust: ## Run all Rust unit and property tests
	$(CARGO) test --locked

orbit-verify: build-debug ## Run orbital analytic and exhaustive CGR routing verifier (240 queries)
	./target/debug/orbit verify

.PHONY: check-recording
check-recording: ## Require clean experiment inputs before recording
	bash scripts/check-recording.sh

carriage: check-recording build-debug ## Run scheduled-carriage suite and record results/carriage.json
	"$(PYTHON)" lab/carriage.py

vectors: build-debug ## Verify executable interoperability vectors against live binaries
	"$(PYTHON)" lab/vectors.py --verify

federation: check-recording build-debug ## Run multi-process mTLS federation suite and record results/federation.json
	"$(PYTHON)" lab/federation.py

replay: check-recording build-debug ## Run matched virtual/live peer transport replay suite and record results/replay.json
	"$(PYTHON)" lab/replay.py --profile debug

failover: check-recording build-debug ## Measure Firefox recovery through an alternative relay
	"$(PYTHON)" lab/failover.py

trunk: check-recording build-release ## Run shared-link FIFO 2B-user contention suite and record results/trunk.json
	"$(PYTHON)" lab/trunk.py --skip-build

demo: build-debug ## Launch interactive Playwright Firefox browsing demo
	"$(PYTHON)" lab/demo.py

demo-test: check-recording build-debug ## Run headless Playwright + vault suite and record results/demo.json
	"$(PYTHON)" lab/demo.py --test

pilot: check-recording build-debug ## Run and record loopback browser pilot (results/pilot.json)
	"$(PYTHON)" lab/record.py pilot

physical: check-recording build-debug ## Run and record 182 s Earth-Mars light-time timeout probe (results/physical.json)
	"$(PYTHON)" lab/record.py physical

batch: check-recording build-release ## Run multi-fidelity study batch (tmp/*.jsonl, results/profiles.json)
	"$(PYTHON)" lab/batch.py

analyze-check: ## Verify checked-in results and generated artifacts (run right after clone)
	"$(PYTHON)" scripts/check_study.py
	"$(PYTHON)" lab/analyze.py --check

analyze: ## Regenerate summary, CSVs, figures, and paper/generated/evaluation.tex, then check
	"$(PYTHON)" scripts/check_study.py --raw
	"$(PYTHON)" lab/analyze.py
	"$(PYTHON)" scripts/resource_table.py --write
	"$(PYTHON)" scripts/check_study.py
	"$(PYTHON)" lab/analyze.py --check

geometry: check-recording build-release ## Cross-check orbital ephemeris against NASA/JPL Horizons (requires network)
	"$(PYTHON)" lab/validate_horizons.py

dashboard-install: ## Install dashboard npm dependencies strictly inside dashboard/
	$(NPM) --prefix "$(DASHBOARD_DIR)" ci

dashboard-build: ## Type-check and bundle dashboard TypeScript assets
	$(NPM) --prefix "$(DASHBOARD_DIR)" run typecheck
	$(NPM) --prefix "$(DASHBOARD_DIR)" run build

dashboard-test: build-orbit-release dashboard-build ## Run dashboard unit, server, and Playwright smoke tests
	$(NPM) --prefix "$(DASHBOARD_DIR)" test
	"$(PYTHON)" dashboard/test_server.py
	"$(PYTHON)" dashboard/smoke_test.py

dashboard: build-orbit-release dashboard-build ## Launch local orbital dashboard server (http://127.0.0.1:8765)
	"$(PYTHON)" "$(DASHBOARD_DIR)/server.py"

paper: ## Rebuild paper PDF via latexmk (paper/build.sh -> output/pdf/nearnet.pdf)
	bash paper/build.sh

check: ## Non-mutating quick verification (preserves checked-in results/)
	bash scripts/verify.sh --quick

test: check ## Alias for check: run the non-mutating quick verification suite

verify: check

licenses: ## Verify license texts, dependency inventory, and attribution notices
	"$(PYTHON)" lab/licenses.py --verify

lint: ## Run Rust formatting and lints plus Python lint/type and dashboard typecheck
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets -- -D warnings
	"$(PYTHON)" -m ruff check lab dashboard scripts
	"$(PYTHON)" -m ruff format --check lab dashboard scripts
	"$(PYTHON)" -m mypy
	$(NPM) --prefix "$(DASHBOARD_DIR)" run typecheck
	git diff --check

experiments: build-debug build-release pilot physical batch orbit-verify carriage vectors federation replay failover trunk demo-test dashboard-test ## Regenerate recorded experimental runs and analysis outputs (run 'make paper' next to rebuild the PDF)
	$(MAKE) analyze

clean: ## Remove regenerable LaTeX auxiliary files, paper/main.pdf, and dashboard/dist (never touches tmp/, .venv/, results/, data/)
	rm -f paper/main.aux paper/main.bbl paper/main.blg paper/main.fdb_latexmk paper/main.fls paper/main.log paper/main.out paper/main.toc paper/main.pdf paper/*.synctex.gz
	rm -rf "$(DASHBOARD_DIR)/dist"
