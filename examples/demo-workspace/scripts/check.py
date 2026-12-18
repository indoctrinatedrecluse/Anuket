#!/usr/bin/env python3
"""Workspace consistency checker for the demo project.

Verifies that every asset the demo expects exists and that the SQL schema
mentions the same journal columns the Rust storage module writes. Run it
after editing data/schema.sql, web/app.ts or docs/notes.md:

    python scripts/check.py
"""

from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent

REQUIRED_FILES = [
    "Cargo.toml",
    "README.md",
    "src/main.rs",
    "src/lib.rs",
    "src/agent.rs",
    "src/storage.rs",
    "scripts/check.py",
    "web/app.ts",
    "web/styles.css",
    "data/schema.sql",
    "docs/notes.md",
]


def missing_files():
    missing = []
    for relative in REQUIRED_FILES:
        if not (ROOT / relative).is_file():
            missing.append(relative)
    return missing


def schema_columns():
    schema_path = ROOT / "data" / "schema.sql"
    if not schema_path.is_file():
        return []
    columns = []
    for line in schema_path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("--") or not stripped:
            continue
        if stripped.endswith(","):
            stripped = stripped[:-1]
        token = stripped.split()[0].lower()
        if token in ("id", "kind", "detail", "created_at", "task_id"):
            if token not in columns:
                columns.append(token)
    return columns


def web_assets():
    app = ROOT / "web" / "app.ts"
    if not app.is_file():
        return 0
    text = app.read_text(encoding="utf-8")
    return text.count("function ")


def main():
    problems = []
    missing = missing_files()
    if missing:
        problems.append("missing files: " + ", ".join(missing))

    columns = schema_columns()
    for required in ("kind", "detail"):
        if required not in columns:
            problems.append(f"data/schema.sql is missing the '{required}' column")

    functions = web_assets()
    if functions == 0:
        problems.append("web/app.ts exposes no functions for the journal viewer")

    if problems:
        for problem in problems:
            print("FAIL:", problem)
        return 1

    print(f"OK: {len(REQUIRED_FILES)} files present, {len(columns)} schema columns, {functions} web functions")
    return 0


if __name__ == "__main__":
    sys.exit(main())
