# Third-Party Dependencies, Provenance, and Legal Notices

Nearnet is original software licensed under the **Apache License, Version 2.0** (canonical ASF text in [`LICENSE`](LICENSE), SHA-256 `cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30`).

This document tracks third-party dependency provenance across Nearnet's Rust (`Cargo.lock`), Python (`requirements.txt` and `requirements-dev.txt`), and dashboard npm (`dashboard/package-lock.json`) ecosystems as verified offline against local caches by [`lab/licenses.py`](lab/licenses.py), distinguishes distributed components from local build and developer tooling, and documents license compatibility and notice obligations.

---

## 1. Distribution Scope & Legal Justification

### Source vs. Redistributed Artifacts

| Layer | What It Contains | Third-Party Code Redistributed? | Notice Obligation |
| --- | --- | --- | --- |
| **Source repository** (`src/`, `lab/`, `dashboard/src/`, `scenarios/`, `docs/`) | Original Apache-2.0 Nearnet code and documentation (plus 64 aggregate numeric counts in `data/ranks.json`) | **No** (no third-party source libraries are vendored) | Nearnet `LICENSE` + `NOTICE` |
| **Compiled Rust binaries** (`gate`, `study`, `trunk`, `orbit`, `peer`, `vault`, `carriage`, `replay`) | Native executables statically linked via Cargo | **Yes** — 32 host runtime-linked crates from `Cargo.lock` | Must accompany binaries with `LICENSE`, `NOTICE`, and preserved notices under `licenses/rust/` |
| **Compiled dashboard bundles** (`dashboard/dist/app.js`, `dashboard/dist/app.css`) | Browser bundles built by `esbuild --bundle` | **Yes** — 2 runtime npm packages (`bootstrap`, `@popperjs/core`) | Must accompany bundles with `NOTICE` and MIT texts under `licenses/npm/` |
| **Build-time & proc-macro tools** | Rust `build.rs` helpers (`cc`, `find-msvc-tools`, `shlex`), Rust proc-macros (`serde_derive`, `zerocopy-derive`, `proc-macro2`, `quote`, `syn`, `unicode-ident`), dashboard dev tools (`esbuild`, `@esbuild/*`, `typescript`) | **No** — run only on the build host; not linked or bundled into distributed outputs | Inventoried here for supply-chain provenance; no binary redistribution notice required |
| **Python lab/dev environment** (`requirements.txt`, `requirements-dev.txt`) | Experiment harness, browser pilot (`playwright`), plotting (`matplotlib`), and lint/typecheck (`ruff`, `mypy`) tools | **No** — installed locally by users into a Python virtualenv; never shipped in source or Rust binaries | Inventoried here for reproducibility and compatibility verification |
| **Target-conditional Rust crates** | Platform-gated crates in `Cargo.lock` (`wasi`, `windows-*`, `crunchy` for `spirv`) | **No** on macOS/Linux hosts (active only if cross-compiling for those specific targets) | Inventoried here; `wasi` and `windows-sys` notices preserved in `licenses/rust/` for cross-builds |

### Why Both `NOTICE` and `THIRD_PARTY.md` Exist

- **`NOTICE`** follows Apache-2.0 §4(d) guidance: downstream redistributors of Derivative Works are legally obligated to carry forward the contents of `NOTICE`. Keeping `NOTICE` concise—limited to Nearnet's Apache-2.0 attribution, the mandatory redistribution notices for statically linked Rust runtime crates (`ring` / BoringSSL / fiat-crypto, `rustls-webpki`, `untrusted`, `subtle`, `zmij`), the MIT notices for bundled dashboard runtime packages (`bootstrap`, `@popperjs/core`), and the `data/ranks.json` provenance statement—prevents imposing unnecessary notice bloat on downstream projects.
- **`THIRD_PARTY.md`** records the full direct and transitive dependency inventory across all lockfiles and manifests, including build tools, proc-macros, target-conditional crates, and Python lab tools that do not belong in `NOTICE`.
- **`licenses/`** stores verbatim upstream copyright, notice, and non-Apache-2.0 license texts copied directly from local package metadata (`~/.cargo/registry/src` and `dashboard/node_modules`). Standard verbatim copies of the Apache-2.0 license text are not duplicated inside `licenses/` because the canonical Apache-2.0 text is already present at root [`LICENSE`](LICENSE). Exceptions that carry additional terms or attribution (`ring`'s `LICENSE-BoringSSL` and `third_party/fiat/LICENSE`, and `wasi`'s `LICENSE-Apache-2.0_WITH_LLVM-exception`) are preserved in full.

### License Compatibility Summary

- **Zero copyleft in distributed components**: No GPL, AGPL, LGPL, MPL, SSPL, or non-commercial licenses appear in `Cargo.lock`, `dashboard/package-lock.json`, or `requirements.txt`. In local non-redistributed Python developer tooling (`requirements-dev.txt`), `mypy==2.5.0` transitively depends on `pathspec==1.1.1` under `Mozilla Public License 2.0 (MPL 2.0)` (weak file-level copyleft), which runs only on developer/CI hosts for static type checking and is never distributed in source, Rust binaries, or dashboard bundles.
- **Dual/multi-license election**: Where a runtime crate offers `Apache-2.0` as an option (`MIT OR Apache-2.0`, `Apache-2.0 OR ISC OR MIT`, `BSD-2-Clause OR Apache-2.0 OR MIT`), Nearnet elects `Apache-2.0` for consistency with its own license while also preserving upstream MIT/ISC/BSD notices in `licenses/rust/`. For `memchr` (`Unlicense OR MIT`), either election is permissive and compatible; all three upstream files (`COPYING`, `LICENSE-MIT`, `UNLICENSE`) are preserved.
- **No upstream `NOTICE` files**: None of the 56 third-party Rust crates in `Cargo.lock` ship an Apache-2.0 `NOTICE` file.

---

## 2. Rust Dependencies (`Cargo.toml` & `Cargo.lock`)

Root crate: `nearnet 0.1.0` (`Apache-2.0`).  
Total third-party crates pinned in `Cargo.lock`: **56** (7 direct, 49 transitive), partitioned on host `aarch64-apple-darwin` into **32 runtime-linked**, **6 proc-macro**, **6 build-tool**, and **12 target-conditional** crates. All metadata below was extracted offline from `Cargo.lock`, `cargo metadata --locked --offline`, and local Cargo registry crate manifests.

### 2.1 Runtime-Linked Crates (32 — Statically Linked into Compiled Binaries)

| Crate | Version | Relation | Required By | Upstream License | Elected / Applied | Preserved Notice(s) |
| --- | --- | --- | --- | --- | --- | --- |
| `ciborium` | `0.2.2` | Direct | `nearnet` | `Apache-2.0` | `Apache-2.0` | Root `LICENSE` |
| `ring` | `0.17.14` | Direct | `nearnet`, `rustls`, `rustls-webpki` | `Apache-2.0 AND ISC` | `Apache-2.0 AND ISC` | [`licenses/rust/ring-0.17.14/`](licenses/rust/ring-0.17.14/LICENSE) (`LICENSE`, `LICENSE-BoringSSL`, `LICENSE-other-bits`, `third_party/fiat/LICENSE`, `src/polyfill/once_cell/LICENSE-MIT`) |
| `rusqlite` | `0.32.1` | Direct | `nearnet` | `MIT` | `MIT` | [`licenses/rust/rusqlite-0.32.1/`](licenses/rust/rusqlite-0.32.1/) |
| `rustls` | `0.23.49` | Direct | `nearnet` | `Apache-2.0 OR ISC OR MIT` | `Apache-2.0` | [`licenses/rust/rustls-0.23.49/`](licenses/rust/rustls-0.23.49/LICENSE-MIT) (`LICENSE-ISC`, `LICENSE-MIT`) |
| `rustls-pemfile` | `2.2.0` | Direct | `nearnet` | `Apache-2.0 OR ISC OR MIT` | `Apache-2.0` | [`licenses/rust/rustls-pemfile-2.2.0/`](licenses/rust/rustls-pemfile-2.2.0/LICENSE) (`LICENSE`, `LICENSE-ISC`, `LICENSE-MIT`) |
| `serde` | `1.0.228` | Direct | `nearnet`, `ciborium`, `serde_json` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/serde-1.0.228/LICENSE-MIT`](licenses/rust/serde-1.0.228/LICENSE-MIT) |
| `serde_json` | `1.0.154` | Direct | `nearnet` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/serde_json-1.0.154/LICENSE-MIT`](licenses/rust/serde_json-1.0.154/LICENSE-MIT) |
| `cfg-if` | `1.0.5` | Transitive | `ahash`, `getrandom`, `half`, `ring` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/cfg-if-1.0.5/LICENSE-MIT`](licenses/rust/cfg-if-1.0.5/LICENSE-MIT) |
| `ciborium-io` | `0.2.2` | Transitive | `ciborium`, `ciborium-ll` | `Apache-2.0` | `Apache-2.0` | Root `LICENSE` |
| `ciborium-ll` | `0.2.2` | Transitive | `ciborium` | `Apache-2.0` | `Apache-2.0` | Root `LICENSE` |
| `getrandom` | `0.2.17` | Transitive | `ring` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/getrandom-0.2.17/LICENSE-MIT`](licenses/rust/getrandom-0.2.17/LICENSE-MIT) |
| `half` | `2.7.1` | Transitive | `ciborium-ll` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/half-2.7.1/LICENSE-MIT`](licenses/rust/half-2.7.1/LICENSE-MIT) |
| `itoa` | `1.0.19` | Transitive | `serde_json` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/itoa-1.0.19/LICENSE-MIT`](licenses/rust/itoa-1.0.19/LICENSE-MIT) |
| `libc` | `0.2.192` | Transitive | `getrandom`, `ring` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/libc-0.2.192/LICENSE-MIT`](licenses/rust/libc-0.2.192/LICENSE-MIT) |
| `memchr` | `2.8.3` | Transitive | `serde_json` | `Unlicense OR MIT` | `Unlicense` (or `MIT`) | [`licenses/rust/memchr-2.8.3/`](licenses/rust/memchr-2.8.3/COPYING) (`COPYING`, `LICENSE-MIT`, `UNLICENSE`) |
| `once_cell` | `1.21.4` | Transitive | `ahash`, `rustls` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/once_cell-1.21.4/LICENSE-MIT`](licenses/rust/once_cell-1.21.4/LICENSE-MIT) |
| `rustls-pki-types` | `1.16.0` | Transitive | `rustls`, `rustls-pemfile`, `rustls-webpki` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/rustls-pki-types-1.16.0/LICENSE-MIT`](licenses/rust/rustls-pki-types-1.16.0/LICENSE-MIT) |
| `rustls-webpki` | `0.103.17` | Transitive | `rustls` | `ISC` | `ISC` | [`licenses/rust/rustls-webpki-0.103.17/LICENSE`](licenses/rust/rustls-webpki-0.103.17/LICENSE) |
| `serde_core` | `1.0.228` | Transitive | `serde`, `serde_json` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/serde_core-1.0.228/LICENSE-MIT`](licenses/rust/serde_core-1.0.228/LICENSE-MIT) |
| `subtle` | `2.6.1` | Transitive | `rustls` | `BSD-3-Clause` | `BSD-3-Clause` | [`licenses/rust/subtle-2.6.1/LICENSE`](licenses/rust/subtle-2.6.1/LICENSE) |
| `untrusted` | `0.9.0` | Transitive | `ring`, `rustls-webpki` | `ISC` | `ISC` | [`licenses/rust/untrusted-0.9.0/LICENSE.txt`](licenses/rust/untrusted-0.9.0/LICENSE.txt) |
| `zerocopy` | `0.8.66` | Transitive | `ahash`, `half` | `BSD-2-Clause OR Apache-2.0 OR MIT` | `Apache-2.0` | [`licenses/rust/zerocopy-0.8.66/`](licenses/rust/zerocopy-0.8.66/LICENSE-BSD) (`LICENSE-BSD`, `LICENSE-MIT`) |
| `zeroize` | `1.9.2` | Transitive | `rustls`, `rustls-pki-types` | `Apache-2.0 OR MIT` | `Apache-2.0` | [`licenses/rust/zeroize-1.9.2/LICENSE-MIT`](licenses/rust/zeroize-1.9.2/LICENSE-MIT) |
| `ahash` | `0.8.12` | Transitive | `hashbrown` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/ahash-0.8.12/`](licenses/rust/ahash-0.8.12/) |
| `bitflags` | `2.13.2` | Transitive | `rusqlite` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/bitflags-2.13.2/`](licenses/rust/bitflags-2.13.2/) |
| `fallible-iterator` | `0.3.0` | Transitive | `rusqlite` | `MIT/Apache-2.0` | `Apache-2.0` | [`licenses/rust/fallible-iterator-0.3.0/`](licenses/rust/fallible-iterator-0.3.0/) |
| `fallible-streaming-iterator` | `0.1.9` | Transitive | `rusqlite` | `MIT/Apache-2.0` | `Apache-2.0` | [`licenses/rust/fallible-streaming-iterator-0.1.9/`](licenses/rust/fallible-streaming-iterator-0.1.9/) |
| `hashbrown` | `0.14.5` | Transitive | `hashlink` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/hashbrown-0.14.5/`](licenses/rust/hashbrown-0.14.5/) |
| `hashlink` | `0.9.1` | Transitive | `rusqlite` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/hashlink-0.9.1/`](licenses/rust/hashlink-0.9.1/) |
| `libsqlite3-sys` | `0.30.1` | Transitive | `rusqlite` | `MIT` | `MIT` | [`licenses/rust/libsqlite3-sys-0.30.1/`](licenses/rust/libsqlite3-sys-0.30.1/) |
| `smallvec` | `1.16.6` | Transitive | `rusqlite` | `MIT OR Apache-2.0` | `Apache-2.0` | [`licenses/rust/smallvec-1.16.6/`](licenses/rust/smallvec-1.16.6/) |
| `zmij` | `1.0.23` | Transitive | `serde_json` | `MIT` | `MIT` | [`licenses/rust/zmij-1.0.23/LICENSE-MIT`](licenses/rust/zmij-1.0.23/LICENSE-MIT) |

The vault uses the bundled public-domain SQLite amalgamation from `libsqlite3-sys`. SQLCipher is disabled.

> **Note on `ring 0.17.14`**: `ring` combines original code under ISC (`Copyright 2015-2025 Brian Smith`), BoringSSL-derived cryptographic code under Apache-2.0 and ISC (`LICENSE-BoringSSL` notes that BoringSSL's Go/Chromium test support code is not compiled into linked libraries), `fiat-crypto` code under Apache-2.0 (`Copyright 2015-2020 the fiat-crypto authors`), and a small `once_cell` polyfill under `Apache-2.0 / MIT`. All five relevant notice files are preserved verbatim in [`licenses/rust/ring-0.17.14/`](licenses/rust/ring-0.17.14/LICENSE).

### 2.2 Build-Time & Proc-Macro Crates (12 — Build Host Only, Not Linked into Binaries)

These crates run only during `cargo build` (build scripts or compiler procedural-macro expansion) and are not linked as runtime library code into distributed Nearnet binaries.

| Crate | Version | Role | Required By | Upstream License | Notes |
| --- | --- | --- | --- | --- | --- |
| `cc` | `1.15.0` | `build-tool` | `ring`, `libsqlite3-sys` (`build.rs`) | `MIT OR Apache-2.0` | Invokes C/asm compiler for `ring` and SQLite at build time |
| `find-msvc-tools` | `0.1.18` | `build-tool` | `cc` | `MIT OR Apache-2.0` | Build-script toolchain discovery |
| `shlex` | `2.0.1` | `build-tool` | `cc` | `MIT OR Apache-2.0` | Build-script argument splitting |
| `pkg-config` | `0.3.34` | `build-tool` | `libsqlite3-sys` | `MIT OR Apache-2.0` | Build configuration |
| `vcpkg` | `0.2.15` | `build-tool` | `libsqlite3-sys` | `MIT/Apache-2.0` | Build configuration |
| `version_check` | `0.9.5` | `build-tool` | `ahash` | `MIT/Apache-2.0` | Build configuration |
| `proc-macro2` | `1.0.107` | `proc-macro` | `quote`, `serde_derive`, `syn`, `zerocopy-derive` | `MIT OR Apache-2.0` | Macro token stream support |
| `quote` | `1.0.47` | `proc-macro` | `serde_derive`, `syn`, `zerocopy-derive` | `MIT OR Apache-2.0` | Macro code generation |
| `serde_derive` | `1.0.228` | `proc-macro` | `serde`, `serde_core` | `MIT OR Apache-2.0` | `#[derive(Serialize, Deserialize)]` macro |
| `syn` | `2.0.119` | `proc-macro` | `serde_derive`, `zerocopy-derive` | `MIT OR Apache-2.0` | Rust syntax parser for proc-macros |
| `unicode-ident` | `1.0.27` | `proc-macro` | `proc-macro2`, `syn` | `(MIT OR Apache-2.0) AND Unicode-3.0` | Unicode identifier tables used at compile time; `LICENSE-UNICODE` preserved in [`licenses/rust/unicode-ident-1.0.27/LICENSE-UNICODE`](licenses/rust/unicode-ident-1.0.27/LICENSE-UNICODE) |
| `zerocopy-derive` | `0.8.66` | `proc-macro` | `zerocopy` | `BSD-2-Clause OR Apache-2.0 OR MIT` | Derive macro for `zerocopy` |

### 2.3 Target-Conditional Crates (12 — Inactive on macOS/Linux Hosts)

These crates are recorded in `Cargo.lock` for multi-platform resolution but are excluded by Cargo target `cfg(...)` gates on macOS and Linux builds.

| Crate | Version | Target Gate | Required By | Upstream License | Local Metadata Status |
| --- | --- | --- | --- | --- | --- |
| `wasi` | `0.11.1+wasi-snapshot-preview1` | `cfg(target_os = "wasi")` | `getrandom 0.2.17` | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` | Verified in local Cargo cache; [`LICENSE-Apache-2.0_WITH_LLVM-exception`](licenses/rust/wasi-0.11.1+wasi-snapshot-preview1/LICENSE-Apache-2.0_WITH_LLVM-exception) preserved |
| `windows-sys` | `0.52.0` | `cfg(target_os = "windows")` | `ring 0.17.14` | `MIT OR Apache-2.0` | Verified in local Cargo cache; [`license-mit`](licenses/rust/windows-sys-0.52.0/license-mit) preserved for Windows cross-builds |
| `windows-targets` | `0.52.6` | Windows target | `windows-sys 0.52.0` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_aarch64_gnullvm` | `0.52.6` | `aarch64-pc-windows-gnullvm` | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_aarch64_msvc` | `0.52.6` | `aarch64` Windows MSVC | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_i686_gnu` | `0.52.6` | `i686` Windows GNU | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_i686_gnullvm` | `0.52.6` | `i686-pc-windows-gnullvm` | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_i686_msvc` | `0.52.6` | `i686` Windows MSVC | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_x86_64_gnu` | `0.52.6` | `x86_64` Windows GNU | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_x86_64_gnullvm` | `0.52.6` | `x86_64-pc-windows-gnullvm` | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `windows_x86_64_msvc` | `0.52.6` | `x86_64` Windows MSVC | `windows-targets 0.52.6` | `MIT OR Apache-2.0` | Verified in local Cargo cache |
| `crunchy` | `0.2.4` | `cfg(target_arch = "spirv")` | `half 2.7.1` | Unverified locally (not cached on non-SPIR-V host) | `Cargo.lock` checksum `460fbee9c2c2f33933d720630a6a0bac33ba7053db5344fac858d4b8952d77d5`; never fetched or compiled on CPU targets |

---

## 3. Python Lab & Development Dependencies (`requirements.txt`, `requirements-dev.txt`)

All **21 pinned packages** across [`requirements.txt`](requirements.txt) (**15**: 2 direct, 13 transitive) and [`requirements-dev.txt`](requirements-dev.txt) (**6**: 2 direct dev tools, 4 transitive `mypy` dependencies) are **non-redistributed lab, browser-pilot, figure-generation, lint, and typecheck tools** installed into a local virtualenv to reproduce experiments, plots, and repository checks. None are vendored in the repository or linked into Nearnet binaries. All 21 versions, licenses, and project URLs were verified directly from local `.venv` `.dist-info` metadata.

| Package | Pinned Version | Relation | Required By | License (from `.dist-info`) | Project URL | Role / Distribution |
| --- | --- | --- | --- | --- | --- | --- |
| `matplotlib` | `3.11.2` | Direct | `lab/` plotting scripts | `PSF-2.0 (Matplotlib License)` | https://matplotlib.org | Lab tool (not redistributed) |
| `playwright` | `1.58.0` | Direct | `lab/pilot.py`, `lab/demo.py` | `Apache-2.0` | https://github.com/Microsoft/playwright-python | Lab browser-pilot tool (not redistributed; installs and drives local Playwright Firefox separately) |
| `contourpy` | `1.4.0` | Transitive | `matplotlib==3.11.2` | `BSD-3-Clause` | https://github.com/contourpy/contourpy | Lab tool (not redistributed) |
| `cycler` | `0.12.1` | Transitive | `matplotlib==3.11.2` | `BSD-3-Clause` | https://matplotlib.org/cycler/ | Lab tool (not redistributed) |
| `fonttools` | `4.69.1` | Transitive | `matplotlib==3.11.2` | `MIT` | http://github.com/fonttools/fonttools | Lab tool (not redistributed) |
| `greenlet` | `3.5.6` | Transitive | `playwright==1.58.0` | `MIT AND PSF-2.0` | https://greenlet.readthedocs.io | Lab tool (not redistributed) |
| `kiwisolver` | `1.5.1` | Transitive | `matplotlib==3.11.2` | `BSD-3-Clause (Modified BSD)` | https://github.com/nucleic/kiwi | Lab tool (not redistributed) |
| `numpy` | `2.5.5` | Transitive | `contourpy==1.4.0`, `matplotlib==3.11.2` | `BSD-3-Clause AND 0BSD AND MIT AND Zlib AND CC0-1.0` | https://numpy.org | Lab tool (not redistributed) |
| `packaging` | `26.4` | Transitive | `matplotlib==3.11.2` | `Apache-2.0 OR BSD-2-Clause` | https://packaging.pypa.io/ | Lab tool (not redistributed) |
| `pillow` | `13.1.0.dev0` | Transitive | `matplotlib==3.11.2` | `MIT-CMU` | [Source at `f1d7ae1`](https://github.com/python-pillow/Pillow/commit/f1d7ae17507a9131ee5f7599dd045a6ef4d40e08) | Lab tool (not redistributed) |
| `pyee` | `13.0.1` | Transitive | `playwright==1.58.0` | `MIT` | https://github.com/jfhbrook/pyee | Lab tool (not redistributed) |
| `pyparsing` | `3.3.4` | Transitive | `matplotlib==3.11.2` | `MIT` | https://pyparsing-docs.readthedocs.io/en/latest/ | Lab tool (not redistributed) |
| `python-dateutil` | `4.0.0` | Transitive | `matplotlib==3.11.2` | `BSD-3-Clause` | https://github.com/dateutil/dateutil | Lab tool (not redistributed) |
| `typing-extensions` | `4.16.0` | Transitive | `mypy==2.5.0`, `pyee==13.0.1` | `PSF-2.0` | https://github.com/python/typing_extensions/issues | Lab tool (not redistributed) |
| `tzdata` | `2026.6` | Transitive | `python-dateutil==4.0.0` | `Apache-2.0` | https://github.com/python/tzdata | Lab tool (not redistributed) |
| `ruff` | `0.17.8` | Direct dev | `pyproject.toml` lint/format | `MIT` | https://docs.astral.sh/ruff | Lab dev lint/format tool (`requirements-dev.txt`; not redistributed) |
| `mypy` | `2.5.0` | Direct dev | `pyproject.toml` typecheck | `MIT` | https://www.mypy-lang.org/ | Lab dev static typecheck tool (`requirements-dev.txt`; not redistributed) |
| `ast-serialize` | `0.13.1` | Transitive dev | `mypy==2.5.0` | `MIT` | https://github.com/mypyc/ast_serialize | Dev typecheck transitive dependency (`requirements-dev.txt`; not redistributed) |
| `librt` | `0.17.0` | Transitive dev | `mypy==2.5.0` | `MIT` | https://github.com/mypyc/librt | Dev typecheck transitive dependency (`requirements-dev.txt`; not redistributed) |
| `mypy-extensions` | `1.2.0` | Transitive dev | `librt==0.17.0`, `mypy==2.5.0` | `MIT` | https://github.com/python/mypy_extensions | Dev typecheck transitive dependency (`requirements-dev.txt`; not redistributed) |
| `pathspec` | `1.1.1` | Transitive dev | `mypy==2.5.0` | `Mozilla Public License 2.0 (MPL 2.0)` | https://github.com/cpburnz/python-pathspec | Dev typecheck transitive dependency (`requirements-dev.txt`; weak file-level copyleft, local dev tool only, not redistributed) |

> **Local virtualenv hygiene**: Local developer virtualenvs may contain extra inspection or unrelated tooling packages not listed in `requirements.txt` or `requirements-dev.txt`. All 21 required direct and transitive packages for Nearnet's lab and dev manifests are pinned above; `lab/licenses.py --verify` checks that the resolved non-extra dependency tree of pinned packages is completely covered by those manifests and reports any extra `.venv` packages separately for transparency.

---

## 4. Dashboard npm Dependencies (`dashboard/package.json` & `dashboard/package-lock.json`)

Root package: `nearnet-orbit-dashboard 0.1.0` (`private: true`).  
Total third-party packages pinned in [`dashboard/package-lock.json`](dashboard/package-lock.json) (lockfileVersion 3): **30** (**2 bundled runtime**, **28 dev/build-only**). Metadata was verified against `dashboard/package-lock.json` and installed `dashboard/node_modules/*/package.json`.

### 4.1 Bundled Runtime Dependencies (2 — Included in Compiled `dashboard/dist/*`)

| Package | Pinned Version | Relation | License | Copyright Holder | Preserved Notice |
| --- | --- | --- | --- | --- | --- |
| `bootstrap` | `5.3.9` | Direct | `MIT` | Copyright (c) 2011–2026 The Bootstrap Authors | [`licenses/npm/bootstrap-5.3.9/LICENSE`](licenses/npm/bootstrap-5.3.9/LICENSE) |
| `@popperjs/core` | `2.11.8` | Transitive (peer of `bootstrap`) | `MIT` | Copyright (c) 2019 Federico Zivolo | [`licenses/npm/popperjs-core-2.11.8/LICENSE.md`](licenses/npm/popperjs-core-2.11.8/LICENSE.md) |

### 4.2 Build-Time & Dev-Only Dependencies (28 — Not Bundled into `dashboard/dist/*`)

| Package | Pinned Version | Relation | Optional | License | Role |
| --- | --- | --- | --- | --- | --- |
| `esbuild` | `0.28.2` | Direct dev | No | `MIT` | JS/TS/CSS bundler (build host only) |
| `typescript` | `5.9.3` | Direct dev | No | `Apache-2.0` | Static type checker (`tsc --noEmit`, build host only) |
| `@esbuild/aix-ppc64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/android-arm` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/android-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/android-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/darwin-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary (installed on host) |
| `@esbuild/darwin-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/freebsd-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/freebsd-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-arm` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-ia32` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-loong64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-mips64el` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-ppc64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-riscv64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-s390x` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/linux-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/netbsd-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/netbsd-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/openbsd-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/openbsd-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/openharmony-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/sunos-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/win32-arm64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/win32-ia32` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |
| `@esbuild/win32-x64` | `0.28.2` | Transitive dev | Yes | `MIT` | Platform-specific optional `esbuild` binary |

---

## 5. External Data Provenance

[`data/ranks.json`](data/ranks.json) stores 64 aggregate integer view counts from Wikimedia Analytics (English Wikipedia, 2025-01-01, all access, ranks 4-67) as popularity weights for synthetic workload experiments. It contains no article text, creative prose, or user data. Full provenance and raw SHA-256 are recorded in [`data/README.md`](data/README.md). All other scenarios, benchmarks, and orbital profiles in the repository are synthetic.

---

## 6. Reproducible Offline Audit (`lab/licenses.py`)

[`lab/licenses.py`](lab/licenses.py) is a Python 3.11+ script (using `.venv` with `packaging` installed by `make setup`) that reproduces the dependency and notice audit strictly offline against populated local caches (`~/.cargo/registry/src`, `.venv`, and `dashboard/node_modules`) without modifying `Cargo.lock`, `requirements.txt`, `requirements-dev.txt`, `dashboard/package-lock.json`, `LICENSE`, or any system package:

```bash
# Print human-readable summary across Rust, Python (requirements*.txt), and dashboard npm
.venv/bin/python lab/licenses.py

# Emit deterministic JSON provenance inventory
.venv/bin/python lab/licenses.py --json

# Refresh verbatim upstream notices in licenses/ from local caches
.venv/bin/python lab/licenses.py --sync-licenses

# Verify LICENSE integrity, NOTICE, THIRD_PARTY.md, licenses/** byte-for-byte,
# Python pin consistency, and Apache-2.0 compatibility (exits non-zero on failure)
make licenses
```
