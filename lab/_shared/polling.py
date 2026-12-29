"""Single polling contract shared by all suites."""

from __future__ import annotations

import time
from collections.abc import Callable


def wait_until(predicate: Callable[[], bool], timeout_s: float = 8.0, poll_s: float = 0.04) -> bool:
    """Poll predicate until it returns true or timeout_s elapses, returning its final value."""
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(poll_s)
    return bool(predicate())


def wait_past_unix_s(target_unix_s: int) -> None:
    """Sleep until wall-clock integer Unix seconds strictly exceeds target_unix_s."""
    while int(time.time()) <= target_unix_s:
        remaining = (target_unix_s + 1) - time.time()
        time.sleep(max(0.05, min(remaining, 0.25)))
