# Contributing to Nearnet

If you change how an experiment works, update its fixtures and documentation in the same pull request. Explain any changes to recorded results.

## Setup

Install Rust 1.89+ (edition 2024; `rust-toolchain.toml` tracks stable), Python 3.13, Node.js 22 with npm (`.nvmrc`), OpenSSL, NSS `certutil`, and the [Pillow build dependencies](README.md#setup-and-command-reference). Rebuilding the paper also requires TeX Live or MacTeX with `latexmk` and Latin Modern. Then run:

```bash
make setup        # macOS
make setup-linux  # Ubuntu 24.04
```

`make setup` creates `.venv/`, installs Playwright Firefox, builds debug and release Rust binaries, and installs dashboard npm packages. Tests bind only to `127.0.0.1` and create temporary certificates and browser profiles; system trust stores are not modified.

## Checks before opening a pull request

| Goal | Command |
|---|---|
| Non-mutating quick verification (preserves `results/`) | `make test` (alias for `make check`) |
| Repository lint checks | `make lint` |
| Rust unit and property tests | `cargo test --locked` |
| Console fixture verification | `.venv/bin/python lab/demo.py --test --out /tmp/demo.json` |
| License texts, notices, and dependency inventory | `make licenses` (`.venv/bin/python lab/licenses.py --verify`) |
| Rebuild the paper PDF | `make paper` (include the regenerated PDF with paper edits) |

`make experiments` regenerates timed manifests and analysis outputs (`make analyze`); it does not rebuild the paper. Run it only when intentionally updating recorded results, preferably in a disposable clone, and rebuild the PDF separately with `make paper` (see [`docs/verification.md`](docs/verification.md)). Do not hand-edit numbers in `results/` or generated figures. `lab/analyze.py --check` must pass after any change that affects analysis inputs or outputs.

## Scope and style

- Rust implementation lives under `src/<module>/`, with `src/bin/*.rs` kept as thin CLI entry points. Python harnesses live under `lab/` with modular suites in `lab/*_suite/`, and console fixture assets live in `lab/fixtures/`.
- Keep documentation in `docs/` and `README.md` aligned with code paths, commands, and checked-in results. Use concrete paths, values, and commands, and label synthetic or historical measurements as such.
- Do not claim unpublished results, external endorsement, or verified interoperability that the repository does not demonstrate. Keep existing provenance fields and manifest structure intact.
- Use plain ASCII punctuation in new prose and avoid em dashes. Do not add emoji or decorative icons to docs or console assets.
- Console changes must keep the existing palette and typography, avoid decorative UI gradients or extra visual clutter outside the landing panorama illustration, and preserve the accessibility and Playwright checks in `lab/demo.py --test`.

## Commits and pull requests

Keep commits focused. Describe what changed, the commands you ran, and whether any recorded result or generated artifact changed. Do not mix unrelated refactors with documentation or fixture changes. If a change affects security assumptions, mention it and follow [SECURITY.md](SECURITY.md) for private reports.

## License

Contributions are part of Nearnet under the Apache License 2.0 ([LICENSE](LICENSE)). Third-party notices and dependency provenance are tracked in [NOTICE](NOTICE) and [THIRD_PARTY.md](THIRD_PARTY.md).
