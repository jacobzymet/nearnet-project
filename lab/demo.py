#!/usr/bin/env python3
"""Expanded Nearnet interactive browsing demo and scripted verification suite.

Uses shared helpers in lab/_shared.
Run interactively:
    .venv/bin/python lab/demo.py
Run full automated verification suite:
    .venv/bin/python lab/demo.py --test
"""

from __future__ import annotations

from demo_suite.runner import main

if __name__ == "__main__":
    main()
