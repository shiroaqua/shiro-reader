#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PYTHONDONTWRITEBYTECODE=1

echo "[gate 1/10] Running automated architecture & Rust philosophy redlines (strict client)..."
python3 scripts/check-arch-redlines.py --strict-client "$@"

echo "[gate 2/10] Verifying L0-L6 Rust & shared TS public signature freeze baseline..."
python3 scripts/check-signature-freeze.py --verify

echo "[gate 3/10] Verifying Phase 4 test suite read-only lock & SHA-256 baseline..."
python3 scripts/check-test-lock.py --verify

echo "[gate 4/10] Running architecture, signature-freeze & test-lock checker self-tests..."
python3 -m unittest discover -s scripts/tests

echo "[gate 5/10] Verifying 11-member topology, L5/L6 boundaries, client manifest & Phase 1 stub removal..."
for m in \
  crates/error-catalog \
  crates/shiro-domain \
  crates/shiro-crypto \
  crates/shiro-book-container \
  crates/shiro-protocol \
  crates/shiro-sync-kernel \
  crates/shiro-sqlite-models \
  crates/shiro-telemetry \
  crates/shiro-client-engine \
  apps/server \
  apps/client/src-tauri; do
  test -f "$m/Cargo.toml"
done
python3 - <<'PY'
import pathlib, re, tomllib
code = pathlib.Path("crates/shiro-client-engine/src/lib.rs").read_text(encoding="utf-8")
while True:
    nxt = re.sub(r"/\*[^*]*\*+(?:[^/*][^*]*\*+)*/", " ", code)
    if nxt == code:
        break
    code = nxt
code = re.sub(r"//[^\n]*", "", code)
def expand(tree, prefix=()):
    tree = tree.strip()
    if not tree: return []
    if "{" not in tree:
        segs = tuple(s.strip() for s in re.split(r"\s+as\s+", tree, maxsplit=1)[0].split("::") if s.strip())
        return [prefix] if segs == ("self",) else [prefix + segs]
    lb, rb = tree.find("{"), tree.rfind("}")
    cur = prefix + tuple(s.strip() for s in tree[:lb].strip().rstrip(":").split("::") if s.strip())
    parts, d, buf = [], 0, []
    for ch in tree[lb + 1 : rb]:
        d += (ch == "{") - (ch == "}")
        if ch == "," and d == 0:
            if "".join(buf).strip(): parts.append("".join(buf).strip())
            buf = []
        else: buf.append(ch)
    if "".join(buf).strip(): parts.append("".join(buf).strip())
    return [p for part in parts for p in expand(part, cur)]
assert not re.search(r"\buse\s+(?:::)?(?:shiro_sqlite_models|shiro_telemetry)\s+as\b", code), "aliased L4 import forbidden"
by_root = {}
for m in re.finditer(r"\bpub\s+use\s+([^;]+);", code, re.S):
    for path in expand(m.group(1)):
        by_root.setdefault(path[0], set()).add("::".join(path[1:]))
for bad_root in ("toasty", "toasty_core", "rusqlite", "fjall"):
    assert bad_root not in by_root, f"forbidden pub use root: {bad_root}"
assert by_root.get("shiro_sqlite_models") == {"ConnectionDrainBarrier", "DbError", "DrainedSqlitePath", "SqliteDriverConfig", "WalCheckpointReport", "run_wal_checkpoint"}, f"shiro_sqlite_models re-export mismatch: {by_root.get('shiro_sqlite_models')!r}"
assert by_root.get("shiro_telemetry") == {"ClientLsmStore", "TelemetryStoreError"}, f"shiro_telemetry re-export mismatch: {by_root.get('shiro_telemetry')!r}"
bad_db = sorted({t for t in re.findall(r"\bDb[A-Z][A-Za-z0-9_]*\b", code) if t != "DbError"})
assert not bad_db, f"forbidden Db* symbols in lib.rs: {bad_db}"
banned = re.findall(r"\b(?:base|work|proj|client_meta|server_proj_meta|server_identity)_models\b|\b(?:ShiroSqliteDriver|ShiroSqliteConnection|ServerLsmStore|ServerLsmSnapshot|MAX_COLS_PER_MODEL|SyncWriteTx|BaseWriteView|begin_sync_write_tx|toasty)\b", code)
assert not banned, f"forbidden ORM/internal symbols in lib.rs: {sorted(set(banned))}"

client_manifest = tomllib.loads(pathlib.Path("apps/client/src-tauri/Cargo.toml").read_text(encoding="utf-8"))
assert client_manifest.get("lints", {}).get("workspace") is True, "apps/client/src-tauri/Cargo.toml must inherit [lints] workspace = true"
forbidden_client_deps = {"anyhow", "shiro-sqlite-models", "shiro-telemetry"}
dep_tables = [
    client_manifest.get("dependencies", {}),
    client_manifest.get("dev-dependencies", {}),
    client_manifest.get("build-dependencies", {}),
]
for target_cfg in client_manifest.get("target", {}).values():
    if isinstance(target_cfg, dict):
        dep_tables.extend([
            target_cfg.get("dependencies", {}),
            target_cfg.get("dev-dependencies", {}),
            target_cfg.get("build-dependencies", {}),
        ])
found_forbidden = sorted({dep for tbl in dep_tables if isinstance(tbl, dict) for dep in tbl if dep in forbidden_client_deps})
assert not found_forbidden, f"forbidden dependencies in apps/client/src-tauri/Cargo.toml: {found_forbidden}"
PY
! grep -n 'pub fn new' crates/shiro-client-engine/src/db/views.rs
grep -n 'pub(crate) struct SyncWriteTx' crates/shiro-client-engine/src/db/write_db.rs >/dev/null
grep -n 'pub(crate) async fn begin_sync_write_tx' crates/shiro-client-engine/src/db/write_db.rs >/dev/null
! grep -nE 'shiro-client-engine|\bfjall\b' apps/server/Cargo.toml
! grep -nE '^\s*(anyhow|shiro-sqlite-models|shiro-telemetry)\s*=' apps/client/src-tauri/Cargo.toml
! grep -rnE 'pub mod compat\b|mod stub_dtos\b|mod stub_domain_cmds\b|mod stub_engine\b|Phase1BridgeError|TagValueRuleStub|CoverByteStream' apps/client/src-tauri/src
grep -Fq 'version = "0.0.1"' Cargo.toml
for k in \
  'allow-unwrap-in-tests = true' \
  'allow-expect-in-tests = true' \
  'allow-panic-in-tests = true' \
  'allow-indexing-slicing-in-tests = true' \
  'enum-variant-size-threshold = 512'; do
  grep -Fq "$k" clippy.toml
done
python3 - <<'PY'
import pathlib, re
pat = re.compile(r"#!?\s*\[[^\]]*\b(?:allow|expect)\s*\([^\]]*\bclippy\s*::\s*large_enum_variant\b", re.S)
hits = []
for root in ("crates", "apps/server", "apps/client/src-tauri/src"):
    for p in sorted(pathlib.Path(root).rglob("*.rs")):
        code = p.read_text(encoding="utf-8")
        while True:
            nxt = re.sub(r"/\*[^*]*\*+(?:[^/*][^*]*\*+)*/", " ", code)
            if nxt == code:
                break
            code = nxt
        code = re.sub(r"//[^\n]*", "", code)
        if pat.search(code):
            hits.append(str(p))
assert not hits, f"forbidden allow(clippy::large_enum_variant) in: {hits}"
PY

echo "[gate 6/10] Checking all 11 workspace members and compiling all test targets (--no-run)..."
cargo check -q --workspace --all-targets --message-format=short
cargo test -q --workspace --all-targets --no-run

echo "[gate 7/10] Clippy strict check on all 11 workspace production targets..."
cargo clippy -q --workspace --lib --bins --message-format=short -- -D warnings

echo "[gate 8/10] Clippy full-target check on all 11 workspace members..."
cargo clippy -q --workspace --all-targets --message-format=short -- -D warnings

echo "[gate 9/10] Running frontend UI typecheck, lint & tests..."
pnpm --dir apps/client/ui typecheck
pnpm --dir apps/client/ui lint
pnpm --dir apps/client/ui test

echo "[gate 10/10] Running L0 error-catalog contract tests..."
cargo test -q -p shiro-error-catalog -- --nocapture | tail -n 30

echo "ALL PHASE 4 FULL-WORKSPACE DUAL-END ARCH, FREEZE, TEST-LOCK & CLIPPY GATES PASSED."
