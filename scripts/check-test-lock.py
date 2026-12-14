#!/usr/bin/env python3
"""Phase 4 test suite read-only lock & SHA-256 integrity verifier (stdlib only)."""

from __future__ import annotations

import argparse, hashlib, json, os, stat, sys
from pathlib import Path

CONTROLLED_ROOTS: tuple[str, ...] = ("crates", "apps")
SKIP_DIRS: frozenset[str] = frozenset({
    ".git", ".cache", "target", "node_modules", "dist", "gen", "staging",
    "plan", "docs", "scripts", ".vite",
})
DEFAULT_MANIFEST = "scripts/phase4-test-lock.json"


def _is_skipped(rel_parts: tuple[str, ...]) -> bool:
    return any(part in SKIP_DIRS for part in rel_parts)


def _is_locked_test_path(rel_parts: tuple[str, ...]) -> bool:
    if not rel_parts or rel_parts[0] not in CONTROLLED_ROOTS or _is_skipped(rel_parts):
        return False
    name = rel_parts[-1]
    return name.endswith(".rs") and ("tests" in rel_parts[:-1] or name.endswith("_tests.rs"))


def _is_prod_src_path(rel_parts: tuple[str, ...]) -> bool:
    if not rel_parts or rel_parts[0] not in CONTROLLED_ROOTS or _is_skipped(rel_parts):
        return False
    name = rel_parts[-1]
    return name.endswith(".rs") and not name.endswith("_tests.rs") and "src" in rel_parts[:-1] and "tests" not in rel_parts[:-1]


def discover_test_and_prod_files(root: Path) -> tuple[list[Path], list[Path]]:
    test_files: list[Path] = []
    prod_files: list[Path] = []
    for top in CONTROLLED_ROOTS:
        base = root / top
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(base):
            dirnames[:] = sorted(d for d in dirnames if d not in SKIP_DIRS)
            cur = Path(dirpath)
            for fn in sorted(filenames):
                if not fn.endswith(".rs"):
                    continue
                p = cur / fn
                rel_parts = p.relative_to(root).parts
                if _is_locked_test_path(rel_parts):
                    test_files.append(p)
                elif _is_prod_src_path(rel_parts):
                    prod_files.append(p)
    return sorted(test_files), sorted(prod_files)


def sha256_file(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def compute_global_sha256(pairs: list[tuple[str, str]]) -> str:
    payload = "".join(f"{rel}:{digest}\n" for rel, digest in sorted(pairs))
    return hashlib.sha256(payload.encode("utf-8")).hexdigest()


def build_lock_manifest(root: Path) -> dict[str, object]:
    test_files, prod_files = discover_test_and_prod_files(root)
    if not test_files:
        raise RuntimeError(f"no Rust test files discovered under {root}")
    prod_set = {p.relative_to(root).as_posix() for p in prod_files}
    files_map: dict[str, dict[str, str]] = {}
    digest_pairs: list[tuple[str, str]] = []
    for p in test_files:
        rel = p.relative_to(root).as_posix()
        if rel in prod_set:
            raise RuntimeError(f"internal classification overlap on production file: {rel}")
        h = sha256_file(p)
        files_map[rel] = {"sha256": h, "mode": "0444"}
        digest_pairs.append((rel, h))
    return {
        "schema_version": 1, "file_count": len(files_map),
        "global_sha256": compute_global_sha256(digest_pairs), "files": files_map,
    }


def lock_tests(root: Path, manifest_path: Path) -> dict[str, object]:
    test_files, prod_files = discover_test_and_prod_files(root)
    readonly_prod = [p.relative_to(root).as_posix() for p in prod_files if (stat.S_IMODE(p.stat().st_mode) & 0o200) == 0]
    if readonly_prod:
        raise RuntimeError(f"production src files unexpectedly read-only before lock: {readonly_prod}")
    manifest = build_lock_manifest(root)
    for p in test_files:
        os.chmod(p, 0o444)
    manifest_path.parent.mkdir(parents=True, exist_ok=True)
    manifest_path.write_text(json.dumps(manifest, sort_keys=True, indent=2) + "\n", encoding="utf-8", newline="\n")
    return manifest


def verify_test_lock(root: Path, manifest_path: Path, *, skip_mode_check: bool = False) -> tuple[bool, list[str]]:
    errors: list[str] = []
    if not manifest_path.is_file():
        return False, [f"missing lock manifest: {manifest_path}"]
    data = json.loads(manifest_path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or data.get("schema_version") != 1 or not isinstance(data.get("files"), dict):
        return False, ["invalid phase4-test-lock manifest schema"]
    expected: dict[str, dict[str, str]] = data["files"]
    test_files, prod_files = discover_test_and_prod_files(root)
    actual_tests = {p.relative_to(root).as_posix(): p for p in test_files}
    prod_map = {p.relative_to(root).as_posix(): p for p in prod_files}

    # 0) Verify manifest header integrity: file_count vs manifest & disk scan, and global_sha256.
    hdr_count = data.get("file_count")
    if isinstance(hdr_count, bool) or not isinstance(hdr_count, int) or hdr_count != len(expected) or hdr_count != len(actual_tests):
        errors.append(f"MANIFEST file_count mismatch: header={hdr_count}, manifest={len(expected)}, disk={len(actual_tests)}")
    manifest_global = compute_global_sha256([(rel, str(meta.get("sha256", ""))) for rel, meta in expected.items()])
    actual_global = compute_global_sha256([(rel, sha256_file(p)) for rel, p in actual_tests.items()])
    if data.get("global_sha256") != manifest_global or data.get("global_sha256") != actual_global:
        errors.append("MANIFEST global_sha256 mismatch (header or test tree tampered)")

    # 1) Never lock any production src/*.rs file (especially files containing todo!()).
    for rel, p in prod_map.items():
        if rel in expected:
            errors.append(f"FORBIDDEN production file in test lock manifest: {rel}")
        mode = stat.S_IMODE(p.stat().st_mode)
        if not skip_mode_check and (mode & 0o200) == 0:
            errors.append(f"FORBIDDEN read-only production src file (blocks Phase 5): {rel} (mode={oct(mode)})")

    # 2) Check exact locked test file set, SHA-256, and 0444 read-only permissions.
    for rel, meta in sorted(expected.items()):
        p = actual_tests.get(rel)
        if p is None:
            errors.append(f"MISSING locked test file: {rel}")
            continue
        if sha256_file(p) != meta.get("sha256"):
            errors.append(f"TAMPERED test file SHA-256 mismatch: {rel}")
        mode = stat.S_IMODE(p.stat().st_mode)
        if not skip_mode_check and (mode & 0o222) != 0:
            errors.append(f"UNLOCKED writable test file (must be chmod 444): {rel} (mode={oct(mode)})")

    for rel in sorted(actual_tests.keys() - expected.keys()):
        errors.append(f"UNREGISTERED test file not in lock manifest: {rel}")

    return len(errors) == 0, errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Lock and verify Phase 4 Rust test files.")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--lock", action="store_true", help="chmod 444 test files and write SHA-256 manifest")
    mode.add_argument("--verify", action="store_true", help="verify test SHA-256, read-only bits, and writable prod src")
    parser.add_argument("--root", type=Path, default=Path("."), help="repository root directory")
    parser.add_argument("--manifest", type=Path, default=None, help="lock manifest path")
    parser.add_argument("--skip-mode-check", action="store_true", help="verify SHA-256 only (for fresh git-checkout CI)")
    args = parser.parse_args(argv)
    root = args.root.resolve()
    manifest = (args.manifest or (root / DEFAULT_MANIFEST)).resolve()

    if args.lock:
        data = lock_tests(root, manifest)
        print(f"LOCKED {data['file_count']} test files -> {manifest.relative_to(root) if manifest.is_relative_to(root) else manifest}")
        return 0

    ok, errors = verify_test_lock(root, manifest, skip_mode_check=args.skip_mode_check)
    if ok:
        print(f"OK: Phase 4 test lock verified ({manifest.name})")
        return 0
    for err in errors:
        print(f"ERROR: {err}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
