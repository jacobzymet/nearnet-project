"""The console serves only listed assets. Recording hashes the same files."""

import json
from typing import Any

from _shared import REPO_ROOT

LAB_DIR = REPO_ROOT / "lab"
FIXTURES = LAB_DIR / "fixtures"
SCRIPTS = ("console.js", "network.js", "document.js", "tour.js", "actions.js", "outcomes.js")
STATIC = {
    "/": ("console.html", "text/html"),
    "/static/console.css": ("console.css", "text/css"),
    **{f"/static/{name}": (name, "application/javascript") for name in SCRIPTS},
}
MANIFEST = FIXTURES / "manifest.json"
MAP = FIXTURES / "media/orbital-map.svg"
CHART = FIXTURES / "media/telemetry-chart.png"
FIXTURE_FILES = [*(FIXTURES / name for name, _ in STATIC.values()), MANIFEST, MAP, CHART]


def load_fixtures() -> tuple[dict[str, Any], bytes, bytes, dict[str, tuple[bytes, str]]]:
    assets = {
        route: ((FIXTURES / name).read_bytes(), f"{mime}; charset=utf-8") for route, (name, mime) in STATIC.items()
    }
    return json.loads(MANIFEST.read_text()), MAP.read_bytes(), CHART.read_bytes(), assets
