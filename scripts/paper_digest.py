"""Bind the distributed report to its TeX sources, bibliography and figures."""

import argparse
from hashlib import sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPORT = ROOT / "output/pdf/nearnet.pdf"
MANIFEST = REPORT.with_suffix(".sha256")


def checksums() -> str:
    paper = ROOT / "paper"
    paths = [REPORT, paper / "build.sh", paper / "refs.bib"]
    for pattern in ("*.tex", "sections/*.tex", "generated/*.tex", "generated/*.pdf", "*-logo.pdf"):
        paths.extend(paper.glob(pattern))
    return "".join(f"{sha256(p.read_bytes()).hexdigest()}  {p.relative_to(ROOT).as_posix()}\n" for p in sorted(paths))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    current = checksums()
    if args.write:
        MANIFEST.write_text(current)
    elif not MANIFEST.is_file() or current != MANIFEST.read_text():
        raise SystemExit("Report or paper inputs changed. Rebuild with make paper.")
