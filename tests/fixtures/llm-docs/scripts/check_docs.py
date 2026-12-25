#!/usr/bin/env python3
"""Fixture docs verification script for orders-service."""
import pathlib
import sys


def main() -> int:
    overview = pathlib.Path("docs/llm/overview.md")
    if not overview.is_file():
        print("missing docs/llm/overview.md", file=sys.stderr)
        return 1
    text = overview.read_text(encoding="utf-8").strip()
    if not text.startswith("#") or len(text) < 20:
        print("overview.md must start with a markdown heading and be non-trivial", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
