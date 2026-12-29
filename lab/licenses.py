#!/usr/bin/env python3
"""Reproducible dependency provenance and license notice audit for Nearnet.

Inspects pinned direct and transitive dependencies across:
  1. Rust (`Cargo.toml`, `Cargo.lock`, local Cargo registry cache, `cargo metadata --locked --offline`)
  2. Python (`requirements.txt`, `requirements-dev.txt`, local `.venv` `.dist-info` metadata)
  3. Dashboard npm (`dashboard/package.json`, `dashboard/package-lock.json`, `dashboard/node_modules`)

Operates strictly offline against local files and caches without modifying any
lockfile, manifest, system package, or the root Apache-2.0 `LICENSE`.
"""

from __future__ import annotations

import argparse
import importlib.metadata as importlib_metadata
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tomllib
from dataclasses import dataclass
from typing import Any

from packaging.requirements import Requirement

from _shared import sha256_file

APACHE_2_SHA256 = "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"

DISALLOWED_LICENSE_TOKENS = (
    "AGPL",
    "GPL",
    "LGPL",
    "SSPL",
    "BUSL",
    "BSL-1.1",
    "CPAL",
    "EUPL",
    "OSL",
    "QPL",
    "RPL",
    "CC-BY-NC",
    "CC-BY-SA",
    "PROPRIETARY",
)

WEAK_COPYLEFT_TOKENS = ("MPL",)

LICENSE_FILE_KEYWORDS = ("LICEN", "COPYING", "NOTICE", "UNLICEN", "COPYRIGHT", "LEGAL")

PYTHON_MANIFESTS: tuple[tuple[str, str, str], ...] = (
    ("requirements.txt", "lab-tool", "not redistributed (local lab/pilot/plotting virtualenv tooling only)"),
    ("requirements-dev.txt", "dev-tool", "not redistributed (local lint/typecheck virtualenv tooling only)"),
)


def _cargo_home() -> pathlib.Path:
    return pathlib.Path(os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo")))


def _display_local_path(path: pathlib.Path, repo_root: pathlib.Path) -> str:
    """Render a local cache or node_modules path without absolute user prefixes."""
    for base, prefix in ((repo_root, ""), (_cargo_home(), "$CARGO_HOME/"), (pathlib.Path.home(), "~/")):
        try:
            rel = path.relative_to(base).as_posix()
        except ValueError:
            continue
        return prefix + rel
    return path.name


def _resolve_local_path(value: str, repo_root: pathlib.Path) -> pathlib.Path:
    """Resolve a path stored by audit_rust or audit_npm relative to the repo, CARGO_HOME, or home."""
    if value.startswith("$CARGO_HOME/"):
        return _cargo_home() / value[len("$CARGO_HOME/") :]
    if value.startswith("~/"):
        return pathlib.Path(value).expanduser()
    return repo_root / value


def normalize_py_name(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def sanitize_dir_segment(name: str) -> str:
    return name.lstrip("@").replace("/", "-")


def is_pure_apache_boilerplate(text: str) -> bool:
    """Return True if text is standard Apache-2.0 text without extra third-party terms."""
    norm = re.sub(r"\s+", " ", text.strip())
    if "Apache License Version 2.0, January 2004" not in norm:
        return False
    # Exclude files that append extra licenses/notices (e.g., BoringSSL, LLVM-exception)
    if len(text) > 12000:
        return False
    if "LLVM-exception" in text or "BoringSSL" in text or "Licenses for support code" in text:
        return False
    # Exclude short files that carry specific copyright attribution (e.g., fiat-crypto)
    if len(text) < 8000:
        return False
    return True


def is_apache_compatible(license_expr: str | None, *, allow_weak_copyleft: bool = False) -> tuple[bool, str]:
    """Check whether a license expression is compatible with Apache-2.0 distribution."""
    if not license_expr or license_expr.startswith("UNVERIFIED"):
        return False, "unverified or missing license metadata"
    upper = license_expr.upper()
    # Conservative check: reject any expression containing a restricted/copyleft token.
    for tok in DISALLOWED_LICENSE_TOKENS:
        if re.search(rf"\b{re.escape(tok)}\b", upper):
            return False, f"contains restricted/copyleft token {tok}"
    for tok in WEAK_COPYLEFT_TOKENS:
        if re.search(rf"\b{re.escape(tok)}\b", upper):
            if allow_weak_copyleft:
                return True, f"weak-copyleft ({tok}, non-redistributed dev tool only)"
            return False, f"contains weak-copyleft token {tok} (disallowed in redistributed artifacts)"
    return True, "permissive / Apache-2.0 compatible"


def find_cargo_src_roots() -> list[pathlib.Path]:
    cargo_home = pathlib.Path(os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo")))
    src_dir = cargo_home / "registry" / "src"
    if not src_dir.is_dir():
        return []
    return sorted(p for p in src_dir.iterdir() if p.is_dir())


def find_crate_src_dir(name: str, version: str, src_roots: list[pathlib.Path]) -> pathlib.Path | None:
    folder = f"{name}-{version}"
    for root in src_roots:
        cand = root / folder
        if cand.is_dir():
            return cand
    return None


def detect_host_triple() -> str | None:
    try:
        out = subprocess.check_output(["rustc", "-vV"], text=True, stderr=subprocess.DEVNULL)
    except (OSError, subprocess.CalledProcessError):
        return None
    for line in out.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    return None


def _load_toml(path: pathlib.Path) -> dict[str, Any]:
    with path.open("rb") as handle:
        data: dict[str, Any] = tomllib.load(handle)
    return data


@dataclass
class _HostRustGraph:
    host_triple: str | None
    runtime_keys: set[tuple[str, str]]
    proc_macro_keys: set[tuple[str, str]]
    build_tool_keys: set[tuple[str, str]]
    metadata_by_key: dict[tuple[str, str], dict[str, Any]]


@dataclass
class _CrateLicenseInfo:
    license: str | None
    license_file: str | None
    repository: str | None
    authors: list[str]
    license_files: list[str]


def _mark_host_rust_roles(
    root_id: str,
    root_name: str,
    packages_by_id: dict[str, dict[str, Any]],
    resolve_nodes: dict[str, dict[str, Any]],
    graph: _HostRustGraph,
) -> None:
    seen: set[tuple[str, str]] = set()

    def walk(pid: str, mode: str) -> None:
        pkg = packages_by_id[pid]
        kinds = {kind for target in pkg.get("targets", []) for kind in target.get("kind", [])}
        eff_mode = "proc-macro" if "proc-macro" in kinds and mode == "runtime" else mode
        state = (pid, eff_mode)
        if state in seen:
            return
        seen.add(state)
        key = (pkg["name"], pkg["version"])
        if pkg["name"] != root_name:
            if eff_mode == "runtime":
                graph.runtime_keys.add(key)
            elif eff_mode == "proc-macro":
                graph.proc_macro_keys.add(key)
            else:
                graph.build_tool_keys.add(key)
        node = resolve_nodes.get(pid, {})
        for dep in node.get("deps", []):
            dep_kinds = {dk.get("kind") for dk in dep.get("dep_kinds", [])}
            if None in dep_kinds:
                walk(dep["pkg"], eff_mode)
            if "build" in dep_kinds:
                walk(dep["pkg"], "build-tool")

    walk(root_id, "runtime")


def _collect_host_rust_graph(repo_root: pathlib.Path, root_name: str) -> _HostRustGraph:
    graph = _HostRustGraph(
        host_triple=detect_host_triple(),
        runtime_keys=set(),
        proc_macro_keys=set(),
        build_tool_keys=set(),
        metadata_by_key={},
    )
    if not graph.host_triple:
        return graph
    try:
        raw_meta = subprocess.check_output(
            [
                "cargo",
                "metadata",
                "--locked",
                "--offline",
                "--filter-platform",
                graph.host_triple,
                "--format-version",
                "1",
            ],
            cwd=repo_root,
            text=True,
            stderr=subprocess.PIPE,
        )
        meta = json.loads(raw_meta)
    except (OSError, subprocess.CalledProcessError, json.JSONDecodeError):
        return graph
    packages_by_id = {pkg["id"]: pkg for pkg in meta["packages"]}
    resolve_nodes = {node["id"]: node for node in meta["resolve"]["nodes"]}
    for pkg in meta["packages"]:
        graph.metadata_by_key[(pkg["name"], pkg["version"])] = pkg
    root_id = meta["resolve"]["root"]
    if root_id:
        _mark_host_rust_roles(root_id, root_name, packages_by_id, resolve_nodes, graph)
    return graph


def _rust_reverse_deps(lock_packages: list[dict[str, Any]]) -> dict[str, list[str]]:
    reverse_deps: dict[str, list[str]] = {}
    for lock_pkg in lock_packages:
        parent = f"{lock_pkg['name']} {lock_pkg['version']}"
        for dep_spec in lock_pkg.get("dependencies", []):
            dep_name = dep_spec.split()[0]
            reverse_deps.setdefault(dep_name, []).append(parent)
    return reverse_deps


def _find_target_cfg_reason(
    crate_name: str, reverse_deps: dict[str, list[str]], src_roots: list[pathlib.Path]
) -> str | None:
    reasons: list[str] = []
    for parent_ref in sorted(set(reverse_deps.get(crate_name, []))):
        parent_name, parent_version = parent_ref.split(" ", 1)
        parent_dir = find_crate_src_dir(parent_name, parent_version, src_roots)
        if not parent_dir or not (parent_dir / "Cargo.toml").is_file():
            continue
        try:
            parent_manifest = tomllib.loads((parent_dir / "Cargo.toml").read_text(errors="replace"))
        except tomllib.TOMLDecodeError:
            continue
        for cfg_expr, table in parent_manifest.get("target", {}).items():
            all_deps = set(table.get("dependencies", {}).keys()) | set(table.get("build-dependencies", {}).keys())
            if crate_name in all_deps:
                reasons.append(f"{parent_name} {parent_version} under {cfg_expr}")
    if reasons:
        return "; ".join(reasons)
    if crate_name.startswith("windows"):
        return "Windows target-only import crate"
    return None


def _read_crate_license_info(src_dir: pathlib.Path | None, meta_pkg: dict[str, Any] | None) -> _CrateLicenseInfo:
    if src_dir and (src_dir / "Cargo.toml").is_file():
        lic: str | None = None
        lic_file: str | None = None
        repo_url: str | None = None
        authors: list[str] = []
        discovered_files: list[str] = []
        try:
            manifest = tomllib.loads((src_dir / "Cargo.toml").read_text(errors="replace"))
            package_table = manifest.get("package", {})
            lic = package_table.get("license")
            lic_file = package_table.get("license-file")
            repo_url = package_table.get("repository") or package_table.get("homepage")
            authors = package_table.get("authors", [])
        except tomllib.TOMLDecodeError:
            pass
        for file_path in sorted(src_dir.rglob("*")):
            if not file_path.is_file():
                continue
            rel = file_path.relative_to(src_dir)
            if any(part in ("tests", "benches", "examples") for part in rel.parts):
                continue
            if any(keyword in file_path.name.upper() for keyword in LICENSE_FILE_KEYWORDS):
                discovered_files.append(rel.as_posix())
        return _CrateLicenseInfo(lic, lic_file, repo_url, authors, discovered_files)
    if meta_pkg:
        return _CrateLicenseInfo(
            meta_pkg.get("license"),
            meta_pkg.get("license_file"),
            meta_pkg.get("repository") or meta_pkg.get("homepage"),
            meta_pkg.get("authors", []),
            [],
        )
    return _CrateLicenseInfo(None, None, None, [], [])


def _rust_role_and_distribution(
    key: tuple[str, str],
    name: str,
    graph: _HostRustGraph,
    reverse_deps: dict[str, list[str]],
    src_roots: list[pathlib.Path],
) -> tuple[str, str]:
    if key in graph.runtime_keys:
        return "runtime-linked", "compiled Rust binaries (statically linked)"
    if key in graph.proc_macro_keys:
        return "proc-macro", "build-time only (compiler proc-macro; not linked into binaries)"
    if key in graph.build_tool_keys:
        return "build-tool", "build-time only (Cargo build.rs helper; not linked into binaries)"
    cfg_reason = _find_target_cfg_reason(name, reverse_deps, src_roots)
    distributed_in = (
        f"inactive on host ({graph.host_triple}); active only for {cfg_reason}"
        if cfg_reason
        else f"inactive on host ({graph.host_triple}); cross-target conditional"
    )
    return "target-conditional", distributed_in


def _rust_relation(name: str, direct_deps: set[str], direct_build_deps: set[str], direct_dev_deps: set[str]) -> str:
    if name in direct_deps:
        return "direct"
    if name in direct_build_deps:
        return "direct-build"
    if name in direct_dev_deps:
        return "direct-dev"
    return "transitive"


def _rust_license_display(info: _CrateLicenseInfo, src_dir: pathlib.Path | None) -> str:
    if info.license is None and not src_dir:
        return "UNVERIFIED (not present in local host Cargo cache)"
    if info.license:
        return info.license
    if info.license_file:
        return f"SEE {info.license_file}"
    return "UNKNOWN"


def _build_rust_package(
    lock_pkg: dict[str, Any],
    *,
    direct_deps: set[str],
    direct_build_deps: set[str],
    direct_dev_deps: set[str],
    graph: _HostRustGraph,
    reverse_deps: dict[str, list[str]],
    src_roots: list[pathlib.Path],
    repo_root: pathlib.Path,
) -> dict[str, Any]:
    name = lock_pkg["name"]
    version = lock_pkg["version"]
    key = (name, version)
    src_dir = find_crate_src_dir(name, version, src_roots)
    info = _read_crate_license_info(src_dir, graph.metadata_by_key.get(key))
    role, distributed_in = _rust_role_and_distribution(key, name, graph, reverse_deps, src_roots)
    lic_display = _rust_license_display(info, src_dir)
    if info.license is None and role == "target-conditional":
        compat, compat_note = True, "inactive target-conditional crate not cached locally"
    else:
        compat, compat_note = is_apache_compatible(lic_display)
    return {
        "name": name,
        "version": version,
        "relation": _rust_relation(name, direct_deps, direct_build_deps, direct_dev_deps),
        "role": role,
        "distributed_in": distributed_in,
        "license": lic_display,
        "license_file": info.license_file,
        "repository": info.repository,
        "authors": info.authors,
        "checksum": lock_pkg.get("checksum"),
        "required_by": sorted(set(reverse_deps.get(name, []))),
        "metadata_source": (
            "local-cargo-registry-src" if src_dir else "Cargo.lock-only (uncached target-conditional crate)"
        ),
        "local_src_dir": (_display_local_path(src_dir, repo_root) if src_dir else None),
        "upstream_license_files": info.license_files,
        "apache_compatible": compat,
        "compatibility_note": compat_note,
    }


def audit_rust(repo_root: pathlib.Path) -> dict[str, Any]:
    cargo_toml_path = repo_root / "Cargo.toml"
    cargo_lock_path = repo_root / "Cargo.lock"
    if not cargo_toml_path.is_file() or not cargo_lock_path.is_file():
        return {"status": "not-present", "packages": []}

    cargo_toml = _load_toml(cargo_toml_path)
    cargo_lock = _load_toml(cargo_lock_path)
    root_pkg = cargo_toml.get("package", {})
    root_name = root_pkg.get("name", "")
    direct_deps = set(cargo_toml.get("dependencies", {}).keys())
    direct_dev_deps = set(cargo_toml.get("dev-dependencies", {}).keys())
    direct_build_deps = set(cargo_toml.get("build-dependencies", {}).keys())
    graph = _collect_host_rust_graph(repo_root, root_name)
    src_roots = find_cargo_src_roots()
    lock_packages = cargo_lock.get("package", [])
    reverse_deps = _rust_reverse_deps(lock_packages)
    packages_out = [
        _build_rust_package(
            lock_pkg,
            direct_deps=direct_deps,
            direct_build_deps=direct_build_deps,
            direct_dev_deps=direct_dev_deps,
            graph=graph,
            reverse_deps=reverse_deps,
            src_roots=src_roots,
            repo_root=repo_root,
        )
        for lock_pkg in sorted(lock_packages, key=lambda item: (item["name"], item["version"]))
        if lock_pkg["name"] != root_name
    ]
    return {
        "status": "present",
        "root_package": {"name": root_name, "version": root_pkg.get("version"), "license": root_pkg.get("license")},
        "host_triple": graph.host_triple,
        "manifest": "Cargo.toml",
        "lockfile": "Cargo.lock",
        "total_third_party": len(packages_out),
        "counts_by_role": {
            role: sum(1 for pkg in packages_out if pkg["role"] == role)
            for role in ("runtime-linked", "proc-macro", "build-tool", "target-conditional")
        },
        "packages": packages_out,
    }


def find_venv_site_packages(repo_root: pathlib.Path) -> list[pathlib.Path]:
    venv_dir = repo_root / ".venv"
    candidates: list[pathlib.Path] = []
    if venv_dir.is_dir():
        candidates.extend(sorted(venv_dir.glob("lib/python*/site-packages")))
        win_sp = venv_dir / "Lib" / "site-packages"
        if win_sp.is_dir():
            candidates.append(win_sp)
    return [candidate for candidate in candidates if candidate.is_dir()]


def extract_python_license(dist: importlib_metadata.Distribution) -> str:
    meta = dist.metadata
    expr = meta.get("License-Expression")
    if expr and expr.strip():
        return expr.strip()
    raw_lic = (meta.get("License") or "").strip()
    classifiers = [c.split("::")[-1].strip() for c in (meta.get_all("Classifier") or []) if c.startswith("License ::")]
    if raw_lic:
        first_line = raw_lic.splitlines()[0].strip()
        if len(first_line) <= 48 and not first_line.startswith(("===", "Copyright", "License agreement")):
            return first_line
        # Infer concise SPDX-like label from known full-text headers + classifiers
        lower = raw_lic.lower()
        if "matplotlib" in lower and "1.3.0" in lower:
            return "PSF-2.0 (Matplotlib License)"
        if "kiwi licensing terms" in lower or "modified bsd license" in lower:
            return "BSD-3-Clause (Modified BSD)"
        if "redistribution and use in source and binary forms" in lower:
            if "neither the name" in lower:
                return "BSD-3-Clause"
            return "BSD-2-Clause"
        if "permission is hereby granted, free of charge" in lower:
            return "MIT"
    if classifiers:
        return "; ".join(classifiers)
    return "UNKNOWN"


@dataclass(frozen=True)
class _PinnedPythonPackage:
    name: str
    version: str
    manifest: str
    role: str
    distributed_in: str


def _parse_requirements_file(
    repo_root: pathlib.Path, manifest_spec: tuple[str, str, str]
) -> dict[str, _PinnedPythonPackage]:
    filename, role, distributed_in = manifest_spec
    req_path = repo_root / filename
    pinned: dict[str, _PinnedPythonPackage] = {}
    if not req_path.is_file():
        return pinned
    for raw_line in req_path.read_text(encoding="utf-8").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        match = re.match(r"^([A-Za-z0-9_.-]+)==([^\s;#]+)", line)
        if match:
            name, version = match.group(1), match.group(2)
            pinned[normalize_py_name(name)] = _PinnedPythonPackage(
                name=name, version=version, manifest=filename, role=role, distributed_in=distributed_in
            )
    return pinned


def _collect_pinned_python(repo_root: pathlib.Path) -> tuple[dict[str, _PinnedPythonPackage], list[str]]:
    pinned: dict[str, _PinnedPythonPackage] = {}
    present_manifests: list[str] = []
    for manifest_spec in PYTHON_MANIFESTS:
        filename = manifest_spec[0]
        if (repo_root / filename).is_file():
            present_manifests.append(filename)
        pinned.update(_parse_requirements_file(repo_root, manifest_spec))
    return pinned, present_manifests


def _installed_python_distributions(
    repo_root: pathlib.Path,
) -> tuple[list[pathlib.Path], dict[str, importlib_metadata.Distribution]]:
    sp_dirs = find_venv_site_packages(repo_root)
    search_paths = [str(path) for path in sp_dirs] if sp_dirs else list(sys.path)
    dists: dict[str, importlib_metadata.Distribution] = {}
    for installed in importlib_metadata.distributions(path=search_paths):
        dname = installed.metadata.get("Name")
        if dname:
            dists[normalize_py_name(dname)] = installed
    return sp_dirs, dists


def _python_required_by(
    pinned: dict[str, _PinnedPythonPackage], dists: dict[str, importlib_metadata.Distribution]
) -> dict[str, list[str]]:
    required_by: dict[str, list[str]] = {key: [] for key in pinned}
    for key, req in pinned.items():
        found = dists.get(key)
        if found is None:
            continue
        for req_str in found.requires or []:
            if ";" in req_str and "extra ==" in req_str:
                continue
            dep_norm = normalize_py_name(re.split(r"[ ;<>=!~\[@]", req_str, maxsplit=1)[0])
            if dep_norm in required_by and dep_norm != key:
                required_by[dep_norm].append(f"{req.name}=={req.version}")
    return required_by


def _python_package_entry(
    key: str,
    req: _PinnedPythonPackage,
    dists: dict[str, importlib_metadata.Distribution],
    sp_dirs: list[pathlib.Path],
    required_by: dict[str, list[str]],
) -> dict[str, Any]:
    found_dist = dists.get(key)
    if found_dist:
        inst_ver: str | None = found_dist.version
        lic = extract_python_license(found_dist)
        urls = found_dist.metadata.get_all("Project-URL") or []
        home = found_dist.metadata.get("Home-page") or ""
        repo_url: str | None = home or (urls[0].split(",", 1)[-1].strip() if urls else None)
        dist_path = pathlib.Path(getattr(found_dist, "_path", ""))
        lfiles = (
            sorted(
                path.relative_to(dist_path).as_posix()
                for path in dist_path.rglob("*")
                if path.is_file() and any(word in path.name.upper() for word in LICENSE_FILE_KEYWORDS)
            )
            if dist_path.is_dir()
            else []
        )
        meta_src = f".venv dist-info ({dist_path.name})" if sp_dirs else f"active Python dist-info ({dist_path.name})"
        version_match = inst_ver == req.version
    else:
        inst_ver = None
        lic = "UNVERIFIED (not installed in local .venv)"
        repo_url = None
        lfiles = []
        meta_src = f"{req.manifest}-only"
        version_match = False
    compat, compat_note = is_apache_compatible(lic, allow_weak_copyleft=(req.role == "dev-tool"))
    relation = "direct" if not required_by.get(key) else "transitive"
    return {
        "name": req.name,
        "version": req.version,
        "installed_version": inst_ver,
        "version_matches_pin": version_match,
        "manifest": req.manifest,
        "relation": relation,
        "role": req.role,
        "distributed_in": req.distributed_in,
        "license": lic,
        "repository": repo_url,
        "required_by": sorted(set(required_by.get(key, []))),
        "metadata_source": meta_src,
        "upstream_license_files": lfiles,
        "apache_compatible": compat,
        "compatibility_note": compat_note,
    }


def _undeclared_python_packages(
    dists: dict[str, importlib_metadata.Distribution],
    pinned: dict[str, _PinnedPythonPackage],
    sp_dirs: list[pathlib.Path],
) -> list[dict[str, Any]]:
    undeclared: list[dict[str, Any]] = []
    if not sp_dirs:
        return undeclared
    for key in sorted(set(dists.keys()) - set(pinned.keys())):
        dist = dists[key]
        undeclared.append(
            {
                "name": dist.metadata.get("Name"),
                "version": dist.version,
                "license": extract_python_license(dist),
                "note": "present in local .venv but NOT declared in requirements.txt or requirements-dev.txt",
            }
        )
    return undeclared


def _missing_python_transitive_deps(
    pinned: dict[str, _PinnedPythonPackage], dists: dict[str, importlib_metadata.Distribution]
) -> list[dict[str, str]]:
    """Find non-extra transitive dependencies of pinned packages missing from requirements*.txt."""
    missing: list[dict[str, str]] = []
    seen: set[tuple[str, str]] = set()
    queue = list(pinned.keys())
    visited: set[str] = set()
    while queue:
        key = queue.pop(0)
        if key in visited:
            continue
        visited.add(key)
        dist = dists.get(key)
        if dist is None:
            continue
        parent_label = f"{dist.metadata.get('Name') or key}=={dist.version}"
        for req_str in dist.requires or []:
            requirement = Requirement(req_str)
            if requirement.marker is not None and not requirement.marker.evaluate({"extra": ""}):
                continue
            dep_raw = requirement.name
            dep_norm = normalize_py_name(dep_raw)
            if dep_norm == key:
                continue
            if dep_norm not in pinned:
                dep_dist = dists.get(dep_norm)
                pair = (dep_norm, parent_label)
                if pair not in seen:
                    seen.add(pair)
                    missing.append(
                        {
                            "name": (dep_dist.metadata.get("Name") if dep_dist else None) or dep_raw,
                            "installed_version": dep_dist.version if dep_dist else "not-installed",
                            "required_by": parent_label,
                        }
                    )
            queue.append(dep_norm)
    return sorted(missing, key=lambda item: (item["name"].lower(), item["required_by"]))


def audit_python(repo_root: pathlib.Path) -> dict[str, Any]:
    pinned, present_manifests = _collect_pinned_python(repo_root)
    if not present_manifests:
        return {"status": "not-present", "packages": []}
    sp_dirs, dists = _installed_python_distributions(repo_root)
    required_by = _python_required_by(pinned, dists)
    packages_out = [_python_package_entry(key, pinned[key], dists, sp_dirs, required_by) for key in sorted(pinned)]
    undeclared = _undeclared_python_packages(dists, pinned, sp_dirs)
    missing_transitive = _missing_python_transitive_deps(pinned, dists) if sp_dirs else []
    return {
        "status": "present",
        "manifest": " + ".join(present_manifests),
        "manifests": present_manifests,
        "site_packages": [str(path.relative_to(repo_root)) for path in sp_dirs] if sp_dirs else ["<sys.path>"],
        "total_pinned": len(packages_out),
        "counts_by_relation": {
            "direct": sum(1 for pkg in packages_out if pkg["relation"] == "direct"),
            "transitive": sum(1 for pkg in packages_out if pkg["relation"] == "transitive"),
        },
        "counts_by_role": {
            role: sum(1 for pkg in packages_out if pkg["role"] == role) for role in ("lab-tool", "dev-tool")
        },
        "packages": packages_out,
        "missing_transitive_pins": missing_transitive,
        "undeclared_venv_packages": undeclared,
    }


def _read_npm_disk_metadata(nm_dir: pathlib.Path) -> tuple[str | None, str | None, list[str]]:
    nm_pkg_path = nm_dir / "package.json"
    disk_lic: str | None = None
    repo_url: str | None = None
    discovered_files: list[str] = []
    if not nm_pkg_path.is_file():
        return disk_lic, repo_url, discovered_files
    try:
        nm_pkg = json.loads(nm_pkg_path.read_text(encoding="utf-8", errors="replace"))
        raw_license = nm_pkg.get("license")
        if isinstance(raw_license, dict):
            disk_lic = raw_license.get("type")
        elif isinstance(raw_license, str):
            disk_lic = raw_license
        repo_field = nm_pkg.get("repository")
        if isinstance(repo_field, dict):
            repo_url = repo_field.get("url")
        elif isinstance(repo_field, str):
            repo_url = repo_field
        else:
            repo_url = nm_pkg.get("homepage")
    except json.JSONDecodeError:
        pass
    discovered_files = sorted(
        path.name
        for path in nm_dir.iterdir()
        if path.is_file() and any(keyword in path.name.upper() for keyword in LICENSE_FILE_KEYWORDS)
    )
    return disk_lic, repo_url, discovered_files


def _npm_role_and_distribution(
    name: str, *, is_dev: bool, is_optional: bool, direct_runtime: set[str], direct_dev: set[str]
) -> tuple[str, str, str]:
    if is_dev:
        relation = "direct-dev" if name in direct_dev else "transitive-dev"
        distributed_in = "build-time/typecheck only (not bundled into dashboard/dist)" + (
            "; optional host-platform binary" if is_optional else ""
        )
        return "dev-build-tool", relation, distributed_in
    relation = "direct" if name in direct_runtime else "transitive"
    return "bundled-runtime", relation, "bundled into compiled dashboard/dist assets by esbuild --bundle"


def _build_npm_v3_package(
    path_key: str,
    info: dict[str, Any],
    dash_dir: pathlib.Path,
    repo_root: pathlib.Path,
    direct_runtime: set[str],
    direct_dev: set[str],
) -> dict[str, Any]:
    name = info.get("name") or path_key.split("node_modules/")[-1]
    version = info.get("version", "")
    is_dev = bool(info.get("dev", False))
    is_optional = bool(info.get("optional", False))
    lock_lic = info.get("license")
    nm_dir = dash_dir / path_key
    nm_pkg_path = nm_dir / "package.json"
    disk_lic, repo_url, discovered_files = _read_npm_disk_metadata(nm_dir)
    eff_lic = disk_lic or lock_lic or "UNKNOWN"
    role, relation, distributed_in = _npm_role_and_distribution(
        name, is_dev=is_dev, is_optional=is_optional, direct_runtime=direct_runtime, direct_dev=direct_dev
    )
    compat, compat_note = is_apache_compatible(eff_lic)
    return {
        "name": name,
        "version": version,
        "path_key": path_key,
        "relation": relation,
        "role": role,
        "optional": is_optional,
        "distributed_in": distributed_in,
        "license": eff_lic,
        "repository": repo_url,
        "integrity": info.get("integrity"),
        "metadata_source": (
            "local-node_modules+package-lock.json"
            if nm_pkg_path.is_file()
            else "package-lock.json (uninstalled optional platform package)"
        ),
        "local_src_dir": (_display_local_path(nm_dir, repo_root) if nm_dir.is_dir() else None),
        "upstream_license_files": discovered_files,
        "apache_compatible": compat,
        "compatibility_note": compat_note,
    }


def _audit_npm_v3_packages(
    lock_data: dict[str, Any],
    dash_dir: pathlib.Path,
    repo_root: pathlib.Path,
    direct_runtime: set[str],
    direct_dev: set[str],
) -> list[dict[str, Any]]:
    packages_out: list[dict[str, Any]] = []
    for path_key, info in sorted(lock_data["packages"].items()):
        if path_key == "":
            continue
        packages_out.append(_build_npm_v3_package(path_key, info, dash_dir, repo_root, direct_runtime, direct_dev))
    return packages_out


def _audit_npm_v1_packages(
    lock_data: dict[str, Any], direct_runtime: set[str], direct_dev: set[str]
) -> list[dict[str, Any]]:
    packages_out: list[dict[str, Any]] = []
    for name, info in sorted(lock_data["dependencies"].items()):
        is_dev = bool(info.get("dev", False))
        role, relation, distributed_in = _npm_role_and_distribution(
            name,
            is_dev=is_dev,
            is_optional=bool(info.get("optional", False)),
            direct_runtime=direct_runtime,
            direct_dev=direct_dev,
        )
        eff_lic = info.get("license") or "UNKNOWN"
        compat, compat_note = is_apache_compatible(eff_lic)
        packages_out.append(
            {
                "name": name,
                "version": info.get("version", ""),
                "path_key": f"node_modules/{name}",
                "relation": relation,
                "role": role,
                "optional": bool(info.get("optional", False)),
                "distributed_in": distributed_in,
                "license": eff_lic,
                "repository": None,
                "integrity": info.get("integrity"),
                "metadata_source": "package-lock.json (v1)",
                "local_src_dir": None,
                "upstream_license_files": [],
                "apache_compatible": compat,
                "compatibility_note": compat_note,
            }
        )
    return packages_out


def audit_npm(repo_root: pathlib.Path) -> dict[str, Any]:
    dash_dir = repo_root / "dashboard"
    pkg_json_path = dash_dir / "package.json"
    lock_path = dash_dir / "package-lock.json"
    if not lock_path.is_file():
        return {
            "status": "not-present",
            "directory": "dashboard",
            "manifest": "dashboard/package.json" if pkg_json_path.is_file() else None,
            "lockfile": None,
            "total_third_party": 0,
            "packages": [],
        }
    pkg_json = json.loads(pkg_json_path.read_text(encoding="utf-8")) if pkg_json_path.is_file() else {}
    lock_data = json.loads(lock_path.read_text(encoding="utf-8"))
    direct_runtime = set(pkg_json.get("dependencies", {}).keys())
    direct_dev = set(pkg_json.get("devDependencies", {}).keys())
    if "packages" in lock_data:
        packages_out = _audit_npm_v3_packages(lock_data, dash_dir, repo_root, direct_runtime, direct_dev)
    elif "dependencies" in lock_data:
        packages_out = _audit_npm_v1_packages(lock_data, direct_runtime, direct_dev)
    else:
        packages_out = []
    return {
        "status": "present",
        "directory": "dashboard",
        "root_package": {
            "name": pkg_json.get("name"),
            "version": pkg_json.get("version"),
            "private": pkg_json.get("private"),
        },
        "manifest": "dashboard/package.json",
        "lockfile": "dashboard/package-lock.json",
        "lockfile_version": lock_data.get("lockfileVersion"),
        "total_third_party": len(packages_out),
        "counts_by_role": {
            "bundled-runtime": sum(1 for pkg in packages_out if pkg["role"] == "bundled-runtime"),
            "dev-build-tool": sum(1 for pkg in packages_out if pkg["role"] == "dev-build-tool"),
        },
        "packages": packages_out,
    }


SPECIAL_RUST_LICENSE_FILES = {
    "unicode-ident": "LICENSE-UNICODE",
    "wasi": "LICENSE-Apache-2.0_WITH_LLVM-exception",
    "windows-sys": "license-mit",
}


def collect_expected_license_copies(audit: dict[str, Any], repo_root: pathlib.Path) -> dict[str, pathlib.Path | None]:
    """Map destination paths (relative to `licenses/`) to local upstream source files.

    Preserves verbatim copyright/notice/license texts for all distributed components
    (runtime-linked Rust crates and bundled dashboard npm packages), plus special
    non-Apache/MIT build or cross-target notices (Unicode-3.0, LLVM-exception,
    Microsoft MIT for Windows cross-builds). Pure verbatim copies of the standard
    Apache-2.0 text are omitted because the official Apache-2.0 text is already
    at the repository root `LICENSE`.

    Special cross-target notices stay expected even when the host toolchain has not
    cached that target-conditional crate. A None upstream path means the preserved
    file is still required but cannot be byte-compared on this host.
    """
    mapping: dict[str, pathlib.Path | None] = {}

    rust = audit.get("rust", {})
    for pkg in rust.get("packages", []):
        src_dir_str = pkg.get("local_src_dir")
        src_dir = _resolve_local_path(src_dir_str, repo_root) if src_dir_str else None
        name = pkg["name"]
        ver = pkg["version"]
        role = pkg["role"]

        if role == "runtime-linked" and src_dir is not None:
            for rel in pkg.get("upstream_license_files", []):
                src_file = src_dir / rel
                if not src_file.is_file():
                    continue
                txt = src_file.read_text(encoding="utf-8", errors="replace")
                if is_pure_apache_boilerplate(txt):
                    continue
                dest_rel = f"rust/{name}-{ver}/{rel}"
                mapping[dest_rel] = src_file

        special_rel = SPECIAL_RUST_LICENSE_FILES.get(name)
        if special_rel is not None:
            dest_rel = f"rust/{name}-{ver}/{special_rel}"
            cand = src_dir / special_rel if src_dir is not None else None
            mapping[dest_rel] = cand if cand is not None and cand.is_file() else None

    npm = audit.get("npm", {})
    for pkg in npm.get("packages", []):
        if pkg.get("role") != "bundled-runtime":
            continue
        src_dir_str = pkg.get("local_src_dir")
        if not src_dir_str:
            continue
        src_dir = _resolve_local_path(src_dir_str, repo_root)
        seg = f"{sanitize_dir_segment(pkg['name'])}-{pkg['version']}"
        for rel in pkg.get("upstream_license_files", []):
            src_file = src_dir / rel
            if not src_file.is_file():
                continue
            txt = src_file.read_text(encoding="utf-8", errors="replace")
            if is_pure_apache_boilerplate(txt):
                continue
            mapping[f"npm/{seg}/{rel}"] = src_file

    return dict(sorted(mapping.items()))


def sync_licenses(repo_root: pathlib.Path, audit: dict[str, Any]) -> list[str]:
    licenses_root = repo_root / "licenses"
    expected = collect_expected_license_copies(audit, repo_root)

    # Remove stale files under licenses/ not in expected set
    if licenses_root.is_dir():
        for existing in sorted(licenses_root.rglob("*"), reverse=True):
            if existing.is_file():
                rel = existing.relative_to(licenses_root).as_posix()
                if rel not in expected:
                    existing.unlink()
            elif existing.is_dir():
                try:
                    existing.rmdir()
                except OSError:
                    pass

    written: list[str] = []
    for dest_rel, src_file in expected.items():
        if src_file is None:
            continue
        dest = licenses_root / dest_rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(src_file, dest)
        written.append(dest_rel)
    return written


def _verify_root_license(repo_root: pathlib.Path) -> list[str]:
    lic_path = repo_root / "LICENSE"
    if not lic_path.is_file():
        return ["Missing root LICENSE file."]
    actual_sha = sha256_file(lic_path)
    if actual_sha != APACHE_2_SHA256:
        return [f"Root LICENSE SHA-256 mismatch: expected {APACHE_2_SHA256}, got {actual_sha}."]
    return []


def _notice_mentions_pair(notice_text: str, name: str, version: str) -> bool:
    """Require package name and pinned version to appear together on the same NOTICE line."""
    pattern = re.compile(rf"(?<![A-Za-z0-9_@/-]){re.escape(name)}(?![A-Za-z0-9_/-])[^\n]*\b{re.escape(version)}\b")
    return bool(pattern.search(notice_text))


def _third_party_has_row(tp_text: str, name: str, version: str) -> bool:
    """Require package name and pinned version to match on the same THIRD_PARTY.md table row."""
    pattern = re.compile(rf"^\|\s*`{re.escape(name)}`\s*\|\s*`{re.escape(version)}`\s*\|", re.MULTILINE)
    return bool(pattern.search(tp_text))


def _verify_notice(repo_root: pathlib.Path, audit: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    notice_path = repo_root / "NOTICE"
    if not notice_path.is_file():
        return ["Missing root NOTICE file."]
    notice_text = notice_path.read_text(encoding="utf-8")
    for pkg in audit.get("rust", {}).get("packages", []):
        if pkg["role"] == "runtime-linked":
            lic = pkg.get("license") or ""
            # Any runtime-linked crate without an Apache-2.0 OR option must appear in NOTICE
            has_apache_or = (
                "OR Apache-2.0" in lic or "Apache-2.0 OR" in lic or lic == "Apache-2.0" or "Unlicense OR" in lic
            )
            if not has_apache_or and not _notice_mentions_pair(notice_text, pkg["name"], pkg["version"]):
                errors.append(f"NOTICE missing mandatory runtime Rust crate {pkg['name']} {pkg['version']}.")
    for pkg in audit.get("npm", {}).get("packages", []):
        if pkg["role"] == "bundled-runtime" and not _notice_mentions_pair(notice_text, pkg["name"], pkg["version"]):
            errors.append(f"NOTICE missing bundled runtime npm package {pkg['name']} {pkg['version']}.")
    return errors


def _verify_third_party(repo_root: pathlib.Path, audit: dict[str, Any]) -> list[str]:
    tp_path = repo_root / "THIRD_PARTY.md"
    if not tp_path.is_file():
        return ["Missing root THIRD_PARTY.md file."]
    tp_text = tp_path.read_text(encoding="utf-8")
    errors: list[str] = []
    for pkg in audit.get("rust", {}).get("packages", []):
        if not _third_party_has_row(tp_text, pkg["name"], pkg["version"]):
            errors.append(f"THIRD_PARTY.md missing Rust crate row {pkg['name']} {pkg['version']}.")
    for pkg in audit.get("python", {}).get("packages", []):
        if not _third_party_has_row(tp_text, pkg["name"], pkg["version"]):
            errors.append(f"THIRD_PARTY.md missing Python package row {pkg['name']}=={pkg['version']}.")
    for pkg in audit.get("npm", {}).get("packages", []):
        if not _third_party_has_row(tp_text, pkg["name"], pkg["version"]):
            errors.append(f"THIRD_PARTY.md missing npm package row {pkg['name']}@{pkg['version']}.")
    return errors


def _verify_license_compatibility(audit: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    for eco in ("rust", "python", "npm"):
        for pkg in audit.get(eco, {}).get("packages", []):
            if not pkg.get("apache_compatible", False):
                errors.append(
                    f"Incompatible or unverified license in {eco}: {pkg['name']} {pkg['version']} "
                    f"({pkg.get('license')}: {pkg.get('compatibility_note')})"
                )
    return errors


def _verify_python_pins(audit: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    py_info = audit.get("python", {})
    if py_info.get("site_packages") and py_info["site_packages"] != ["<sys.path>"]:
        for pkg in py_info.get("packages", []):
            if not pkg.get("version_matches_pin"):
                errors.append(
                    f"Python pin mismatch for {pkg['name']}: {pkg.get('manifest')}={pkg['version']}, "
                    f".venv={pkg.get('installed_version')}"
                )
        for missing in py_info.get("missing_transitive_pins", []):
            errors.append(
                f"Unpinned transitive Python dependency {missing['name']}=={missing['installed_version']} "
                f"(required by {missing['required_by']})"
            )
    return errors


def _verify_preserved_license_files(repo_root: pathlib.Path, audit: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    licenses_root = repo_root / "licenses"
    expected = collect_expected_license_copies(audit, repo_root)
    for dest_rel, src_file in expected.items():
        dest = licenses_root / dest_rel
        if not dest.is_file():
            errors.append(f"Missing preserved license file: licenses/{dest_rel}")
        elif src_file is not None and sha256_file(dest) != sha256_file(src_file):
            errors.append(f"Preserved license file differs from upstream: licenses/{dest_rel}")
    if licenses_root.is_dir():
        actual_files = {
            path.relative_to(licenses_root).as_posix() for path in licenses_root.rglob("*") if path.is_file()
        }
        extra_files = sorted(actual_files - set(expected.keys()))
        for extra in extra_files:
            errors.append(f"Unexpected/stale file in licenses/: licenses/{extra}")
    return errors


def verify_all(repo_root: pathlib.Path, audit: dict[str, Any]) -> list[str]:
    errors: list[str] = []
    errors.extend(_verify_root_license(repo_root))
    errors.extend(_verify_notice(repo_root, audit))
    errors.extend(_verify_third_party(repo_root, audit))
    errors.extend(_verify_license_compatibility(audit))
    errors.extend(_verify_python_pins(audit))
    errors.extend(_verify_preserved_license_files(repo_root, audit))
    return errors


def print_summary(audit: dict[str, Any], errors: list[str] | None = None) -> None:
    print("Nearnet Dependency Provenance & License Audit")
    print("=" * 46)

    rust = audit["rust"]
    if rust["status"] == "present":
        counts = rust["counts_by_role"]
        print(
            f"Rust (Cargo.lock): {rust['total_third_party']} third-party crates "
            f"[runtime-linked={counts['runtime-linked']}, proc-macro={counts['proc-macro']}, "
            f"build-tool={counts['build-tool']}, target-conditional={counts['target-conditional']}]"
        )
    else:
        print("Rust: not present")

    py = audit["python"]
    if py["status"] == "present":
        counts = py["counts_by_relation"]
        extra_n = len(py.get("undeclared_venv_packages", []))
        print(
            f"Python ({py.get('manifest', 'requirements.txt')}): {py['total_pinned']} pinned lab/dev packages "
            f"[direct={counts['direct']}, transitive={counts['transitive']}] "
            f"(undeclared local .venv packages={extra_n})"
        )
    else:
        print("Python: not present")

    npm = audit["npm"]
    if npm["status"] == "present":
        counts = npm["counts_by_role"]
        print(
            f"Dashboard npm (dashboard/package-lock.json): {npm['total_third_party']} pinned packages "
            f"[bundled-runtime={counts['bundled-runtime']}, dev-build-tool={counts['dev-build-tool']}]"
        )
    else:
        print("Dashboard npm: no dashboard/package-lock.json present")

    print(f"Preserved license/notice files expected under licenses/: {len(audit['preserved_licenses'])}")

    if errors is not None:
        if errors:
            print(f"\nVERIFICATION FAILED ({len(errors)} issue(s)):")
            for err in errors:
                print(f"  - {err}")
        else:
            print("\nVERIFICATION PASSED: LICENSE, NOTICE, THIRD_PARTY.md, licenses/**, and compatibility OK.")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Offline dependency provenance and license notice audit for Nearnet.")
    parser.add_argument(
        "--repo-root",
        type=pathlib.Path,
        default=pathlib.Path(__file__).resolve().parent.parent,
        help="Path to the Nearnet repository root (default: parent of lab/).",
    )
    parser.add_argument("--json", action="store_true", help="Emit the complete audit inventory as deterministic JSON.")
    parser.add_argument(
        "--sync-licenses",
        action="store_true",
        help="Copy verbatim required upstream license/notice texts from local caches into licenses/.",
    )
    parser.add_argument(
        "--verify",
        action="store_true",
        help="Verify LICENSE, NOTICE, THIRD_PARTY.md, licenses/**, and Apache-2.0 compatibility.",
    )
    args = parser.parse_args(argv)
    repo_root = args.repo_root.resolve()

    audit: dict[str, Any] = {
        "root_license": {
            "path": "LICENSE",
            "expected_spdx": "Apache-2.0",
            "sha256": sha256_file(repo_root / "LICENSE") if (repo_root / "LICENSE").is_file() else None,
            "matches_official_apache_2_0": (
                sha256_file(repo_root / "LICENSE") == APACHE_2_SHA256 if (repo_root / "LICENSE").is_file() else False
            ),
        },
        "rust": audit_rust(repo_root),
        "python": audit_python(repo_root),
        "npm": audit_npm(repo_root),
    }

    expected = collect_expected_license_copies(audit, repo_root)
    audit["preserved_licenses"] = sorted(f"licenses/{key}" for key in expected)

    if args.sync_licenses:
        written = sync_licenses(repo_root, audit)
        audit["synced_files"] = [f"licenses/{written_path}" for written_path in written]

    errors: list[str] | None = None
    if args.verify:
        errors = verify_all(repo_root, audit)
        audit["verification"] = {"passed": len(errors) == 0, "errors": errors}

    if args.json:
        print(json.dumps(audit, indent=2, sort_keys=True))
    else:
        print_summary(audit, errors)

    if args.verify and errors:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
