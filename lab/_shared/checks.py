"""Runtime acceptance checks that remain active under python -O."""

from __future__ import annotations

import traceback


class CheckError(ValueError):
    """Raised when a runtime acceptance check fails."""


def require(condition: object, message: object = None) -> None:
    """Raise CheckError when condition is falsy."""
    if not condition:
        if message is None:
            # Report the failing expression without logging runtime values or secrets.
            caller = traceback.extract_stack(limit=2)[0]
            message = f"check failed in {caller.name} at line {caller.lineno}: {caller.line}"
        raise CheckError(message)
