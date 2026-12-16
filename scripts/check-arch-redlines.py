#!/usr/bin/env python3
from __future__ import annotations

import argparse
from pathlib import Path
import sys

_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)

from arch_redlines import Violation  # noqa: E402
from arch_redlines.db_and_core import check_db_and_core_redlines  # noqa: E402
from arch_redlines.frontend_and_rust import check_frontend_and_rust_redlines  # noqa: E402


def run_checks(root: Path) -> list[Violation]:
    violations: list[Violation] = []
    violations.extend(check_db_and_core_redlines(root))
    violations.extend(check_frontend_and_rust_redlines(root))
    violations.sort(key=lambda v: (v.rule_id, v.path, v.line, v.message))
    return violations


def build_parser() -> argparse.ArgumentParser:
    default_root = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(
        description="ShiroReader static architecture redlines checker (Rules 1-9).",
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=default_root,
        help="Repository root directory (defaults to current repo root).",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    root = args.root.resolve()
    violations = run_checks(root)
    if violations:
        for v in violations:
            print(f"[FAIL] {v.rule_id} {v.path}:{v.line}: {v.message}")
        print(f"Architecture redlines check FAILED: {len(violations)} violation(s).")
        return 1
    print(f"[OK] Architecture redlines check PASSED: 0 violations (root={root.as_posix()})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
