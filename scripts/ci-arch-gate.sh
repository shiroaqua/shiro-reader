#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

export PYTHONDONTWRITEBYTECODE=1

echo "[gate 1/7] Running automated architecture & Rust philosophy redlines..."
python3 scripts/check-arch-redlines.py "$@"

echo "[gate 2/7] Running redline checker self-tests..."
python3 -m unittest discover -s scripts/tests

echo "[gate 3/7] Verifying 11-member workspace topology and L5/L6 compile-time isolation..."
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
import pathlib, re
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
PY
! grep -n 'pub fn new' crates/shiro-client-engine/src/db/views.rs
grep -n 'pub(crate) struct SyncWriteTx' crates/shiro-client-engine/src/db/write_db.rs >/dev/null
grep -n 'pub(crate) async fn begin_sync_write_tx' crates/shiro-client-engine/src/db/write_db.rs >/dev/null
! grep -nE 'shiro-client-engine|\bfjall\b' apps/server/Cargo.toml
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
for root in ("crates", "apps/server"):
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

echo "[gate 4/7] Checking all 11 workspace members and all targets..."
cargo check -q --workspace --all-targets --message-format=short

echo "[gate 5/7] Clippy strict check on L0-L5 & apps/server production targets..."
cargo clippy -q --workspace --exclude shiro-reader-client --lib --bins --message-format=short -- -D warnings

echo "[gate 6/7] Clippy full-target check on L0-L5 & apps/server..."
cargo clippy -q --workspace --exclude shiro-reader-client --all-targets --message-format=short -- -D warnings

echo "[gate 7/7] Running L0 error-catalog contract tests..."
cargo test -q -p shiro-error-catalog -- --nocapture | tail -n 30

echo "ALL PHASE 2 FULL-WORKSPACE ARCH & CLIPPY GATES PASSED."
