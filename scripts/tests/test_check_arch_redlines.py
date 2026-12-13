from __future__ import annotations

import contextlib
import importlib.util
import io
from pathlib import Path
import sys
import tempfile
import unittest

_SCRIPTS_DIR = Path(__file__).resolve().parent.parent
if str(_SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(_SCRIPTS_DIR))

from arch_redlines import Violation, strip_rust_tests_and_comments  # noqa: E402
from arch_redlines.db_and_core import check_db_and_core_redlines  # noqa: E402
from arch_redlines.frontend_and_rust import (  # noqa: E402
    check_frontend_and_rust_redlines,
    strip_ts_comments,
)


def _load_cli_module():
    spec = importlib.util.spec_from_file_location(
        "check_arch_redlines_cli",
        _SCRIPTS_DIR / "check-arch-redlines.py",
    )
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


_CLI = _load_cli_module()


class RedlinesTestCase(unittest.TestCase):
    def _write(self, root: Path, rel: str, content: str) -> Path:
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf-8")
        return p

    def _seed_minimal_repo(self, root: Path) -> None:
        self._write(
            root,
            "crates/shiro-protocol/src/hlc.rs",
            "pub struct Hlc;\nimpl Hlc {\n    pub const LOGICAL_MAX: u16 = u16::MAX;\n}\n",
        )

    def _rule_ids(self, violations: list[Violation]) -> set[str]:
        return {v.rule_id for v in violations}

    def test_rule1_inline_sql_and_tier2_sql(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(
                root,
                "crates/shiro-sqlite-models/sql/migrations/001_init.sql",
                (
                    "-- INSERT INTO books VALUES (1);\n"
                    "/* SELECT * FROM books; */\n"
                    "CREATE TABLE groups (id TEXT PRIMARY KEY);\n"
                    "CREATE TABLE books (\n"
                    "  id TEXT PRIMARY KEY,\n"
                    "  group_id TEXT REFERENCES groups(id) ON DELETE RESTRICT ON UPDATE CASCADE,\n"
                    "  parent_id TEXT REFERENCES books(id) ON DELETE CASCADE\n"
                    ");\n"
                ),
            )
            self._write(
                root,
                "crates/shiro-client-engine/src/lib.rs",
                "// SELECT * FROM books\npub fn clean() -> &'static str { \"ok\" }\n",
            )
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(
                root,
                "crates/shiro-client-engine/src/bad.rs",
                'pub const Q: &str = "SELECT id FROM books";\n'
                'pub const M: &str = "\nINSERT\nINTO books VALUES (1)";\n',
            )
            self._write(
                root,
                "crates/shiro-sqlite-models/sql/migrations/002_bad.sql",
                (
                    "INSERT INTO books VALUES ('1');\n"
                    "UPDATE books SET id = '2';\n"
                    "DELETE FROM books WHERE id = '2';\n"
                    "SELECT id FROM books;\n"
                    "CREATE UNIQUE INDEX uq_b ON books(id) NULLS NOT DISTINCT;\n"
                ),
            )
            vs = check_db_and_core_redlines(root)
            r1_raw = [v for v in vs if v.rule_id == "R1-RAW-SQL"]
            r1_sql = [v for v in vs if v.rule_id == "R1-TIER2-SQL"]
            self.assertEqual(len(r1_raw), 2)
            self.assertEqual(len(r1_sql), 5)

    def test_rule2_toasty_escape(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(root, "crates/shiro-client-engine/src/ok.rs", "pub fn f() { let _ = toasty::stmt::in_list([1]); }\n")
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(
                root,
                "crates/shiro-client-engine/src/bad.rs",
                "use toasty::sql::{query};\npub fn g() { let _ = toasty::sql::statement(\"x\"); }\n",
            )
            vs = check_db_and_core_redlines(root)
            self.assertEqual(len([v for v in vs if v.rule_id == "R2-TOASTY-ESCAPE"]), 2)

    def test_rule3_second_sqlite(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(
                root,
                "crates/shiro-sqlite-models/Cargo.toml",
                '[dependencies]\ntoasty = { version = "0.12.0", default-features = false }\n'
                'rusqlite = "0.32"\n# sqlx = "0.8"\n# toasty-driver-sqlite = "0.12"\n',
            )
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(
                root,
                "crates/shiro-sqlite-models/Cargo.toml",
                '[dependencies]\ntoasty = { version = "0.12.0", features = ["sqlite"] }\n'
                'sqlx = "0.8"\ndrv = { package = "toasty-driver-sqlite", version = "0.12" }\n',
            )
            vs = check_db_and_core_redlines(root)
            self.assertEqual(len([v for v in vs if v.rule_id == "R3-SECOND-SQLITE"]), 3)

    def test_rule4_table_macros_and_prefix(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(
                root,
                "crates/shiro-sqlite-models/src/models.rs",
                'macro_rules! define_library_table_family { ($tbl:tt) => { #[table = $tbl] struct T; }; }\n'
                'define_library_table_family!("base_books");\n',
            )
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(
                root,
                "crates/shiro-sqlite-models/src/bad.rs",
                'pub const P: &str = "table_name_prefix";\n'
                '#[table = concat!("base_", "books")] struct Bad;\n'
                'macro_rules! bad_m { ($t:literal) => { concat!("x", $t) }; }\n',
            )
            vs = check_db_and_core_redlines(root)
            self.assertIn("R4-TABLE-PREFIX", self._rule_ids(vs))
            self.assertEqual(len([v for v in vs if v.rule_id == "R4-TABLE-MACRO"]), 3)

    def test_rule5_restrict_and_archived_root(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(
                root,
                "crates/shiro-sqlite-models/src/models.rs",
                "// archived_root_group_id\nstruct BookRecord { #[belongs_to] group: String }\n",
            )
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(
                root,
                "crates/shiro-sqlite-models/src/models.rs",
                "struct BookGroupRecord { #[has_many] books: Vec<String>, archived_root_group_id: Option<String> }\n",
            )
            vs = check_db_and_core_redlines(root)
            self.assertIn("R5-RESTRICT-REL", self._rule_ids(vs))
            self.assertIn("R5-ARCHIVED-ROOT", self._rule_ids(vs))

    def test_rule6_core_purity_and_layer_edges(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(root, "crates/shiro-domain/Cargo.toml", '[dependencies]\nthiserror = "2"\n')
            self._write(root, "crates/shiro-sync-kernel/Cargo.toml", '[dependencies]\nshiro-domain = { path = "../shiro-domain" }\n')
            self._write(root, "crates/shiro-sync-kernel/src/lib.rs", "pub fn apply(cas: &impl CasLookup) { let _ = cas; }\n")
            self._write(root, "apps/client/src-tauri/Cargo.toml", '[dependencies]\nshiro-client-engine = { path = "../../../crates/shiro-client-engine" }\n')
            self._write(root, "apps/server/Cargo.toml", '[dependencies]\nshiro-telemetry = { path = "../../crates/shiro-telemetry" }\n')
            self.assertEqual(_CLI.run_checks(root), [])

            self._write(root, "crates/shiro-domain/Cargo.toml", '[dependencies]\ntokio = "1"\n')
            self._write(root, "crates/shiro-domain/src/lib.rs", "pub async fn bad() { let _ = SystemTime::now(); let _: Hlc = todo!(); }\n")
            self._write(root, "crates/shiro-sync-kernel/src/lib.rs", "pub fn bad(c: &dyn CasLookup) { let _ = c; }\n")
            self._write(root, "apps/client/src-tauri/Cargo.toml", '[dependencies]\nshiro-sqlite-models = "0.0.1"\nshiro-telemetry = "0.0.1"\n')
            self._write(root, "apps/server/Cargo.toml", '[dependencies]\nshiro-client-engine = "0.0.1"\nfjall = "2"\n')
            vs = check_db_and_core_redlines(root)
            ids = self._rule_ids(vs)
            self.assertTrue({"R6-CORE-DEP", "R6-DOMAIN-PURITY", "R6-KERNEL-PURITY", "R6-LAYER-EDGE"} <= ids)
            self.assertEqual(len([v for v in vs if v.rule_id == "R6-LAYER-EDGE"]), 4)

    def test_rule7_frontend_monorepo_and_keep_allowlist_bidirectional(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            # Compliant monorepo files, comments, test files, and exact 2 KEEP allowlist entries
            self._write(root, "apps/client/ui/package.json", '{"dependencies": {"react": "19.0.0"}}\n')
            self._write(root, "apps/client/ui/packages/desktop/package.json", '{"devDependencies": {"vitest": "2.0.0"}}\n')
            self._write(
                root,
                "apps/client/ui/packages/desktop/src/clean.ts",
                '// fetch("https://example.com")\n'
                '/* new WebSocket("wss://x")\n const x: any = 1;\n*/\n'
                'export const fontUrl = "shiro-font://default";\n',
            )
            self._write(
                root,
                "apps/client/ui/packages/mobile/src/ignore.spec.tsx",
                'export const x: any = fetch("https://test");\n',
            )
            self._write(
                root,
                "apps/client/ui/packages/shared/src/ignore.test.ts",
                'import axios from "axios";\nconst y: any = new XMLHttpRequest();\n',
            )
            self._write(
                root,
                "apps/client/ui/packages/shared/src/features/reader/engine/epub/overlayer-renderer.ts",
                "export type Draw = OverlayerDrawFn<any>;\nexport function f(x: any) { return x as any; }\n",
            )
            self._write(
                root,
                "apps/client/ui/packages/shared/src/features/reader/settings/reader-settings-store.ts",
                'export async function loadFont() { return fetch("shiro-font://local/font.ttf"); }\n',
            )
            # Default, --strict-client, and --deny-todo all permanently allow the 2 KEEP entries
            self.assertEqual(_CLI.run_checks(root, strict_client=False, deny_todo=False), [])
            self.assertEqual(_CLI.run_checks(root, strict_client=True, deny_todo=False), [])
            self.assertEqual(_CLI.run_checks(root, strict_client=False, deny_todo=True), [])

            # Mismatched sub-rules on the 2 KEEP files MUST be intercepted
            self._write(
                root,
                "apps/client/ui/packages/shared/src/features/reader/engine/epub/overlayer-renderer.ts",
                'export type Draw = OverlayerDrawFn<any>;\nexport const r = fetch("https://bad");\n',
            )
            self._write(
                root,
                "apps/client/ui/packages/shared/src/features/reader/settings/reader-settings-store.ts",
                'export const bad: any = fetch("shiro-font://local");\nimport axios from "axios";\n',
            )
            # Other frontend packages & root/subpackage package.json MUST be intercepted
            self._write(root, "apps/client/ui/package.json", '{"dependencies": {"@tanstack/react-query": "^5"}}\n')
            self._write(root, "apps/client/ui/packages/mobile/package.json", '{"optionalDependencies": {"axios": "^1"}}\n')
            self._write(
                root,
                "apps/client/ui/packages/mobile/src/App.tsx",
                'import { useQuery } from "@tanstack/react-query";\n'
                'const ws = new WebSocket("wss://x");\n'
                'const xhr = new XMLHttpRequest();\n'
                'const v = {} as any;\n',
            )
            vs = check_frontend_and_rust_redlines(root)
            by_pair = {(v.path, v.rule_id) for v in vs}
            self.assertIn(
                ("apps/client/ui/packages/shared/src/features/reader/engine/epub/overlayer-renderer.ts", "R7-REMOTE-NETWORK"),
                by_pair,
            )
            self.assertIn(
                ("apps/client/ui/packages/shared/src/features/reader/settings/reader-settings-store.ts", "R7-TS-EXPLICIT-ANY"),
                by_pair,
            )
            self.assertIn(
                ("apps/client/ui/packages/shared/src/features/reader/settings/reader-settings-store.ts", "R7-FORBIDDEN-UI-DEP"),
                by_pair,
            )
            self.assertIn(("apps/client/ui/package.json", "R7-FORBIDDEN-UI-DEP"), by_pair)
            self.assertIn(("apps/client/ui/packages/mobile/package.json", "R7-FORBIDDEN-UI-DEP"), by_pair)
            self.assertIn(("apps/client/ui/packages/mobile/src/App.tsx", "R7-REMOTE-NETWORK"), by_pair)
            self.assertIn(("apps/client/ui/packages/mobile/src/App.tsx", "R7-FORBIDDEN-UI-DEP"), by_pair)
            self.assertIn(("apps/client/ui/packages/mobile/src/App.tsx", "R7-TS-EXPLICIT-ANY"), by_pair)

    def test_strip_ts_comments_preserves_urls_and_line_numbers(self) -> None:
        src = (
            '// fetch("ignored")\n'
            'const a = "shiro-font://foo/bar"; // trailing comment\n'
            "/* multi\n"
            "   line fetch(1)\n"
            "*/\n"
            "const b = `keep // inside template`;\n"
            "fetch(a);\n"
        )
        lines = dict(strip_ts_comments(src))
        self.assertNotIn("fetch", lines[1])
        self.assertIn('"shiro-font://foo/bar"', lines[2])
        self.assertNotIn("trailing", lines[2])
        self.assertNotIn("fetch", lines[4])
        self.assertIn("keep // inside template", lines[6])
        self.assertEqual(lines[7].strip(), "fetch(a);")

    def test_rule8_constants_and_hlc_logical_max(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            # Missing hlc.rs MUST be flagged
            self.assertIn("R8-HLC-LOGICAL-MAX", self._rule_ids(check_frontend_and_rust_redlines(root)))

            self._write(root, "crates/shiro-protocol/src/hlc.rs", "impl Hlc { pub const LOGICAL_MAX: u16 = 65535; }\n")
            self._write(root, "crates/shiro-protocol/src/use_hlc.rs", "pub fn max() -> u16 { Hlc::LOGICAL_MAX }\n")
            self._write(root, "crates/shiro-domain/src/constants.rs", 'pub const RESERVED: &str = "__shiro_tmp_";\n')
            self._write(root, "crates/shiro-crypto/src/timeline.rs", 'pub const TAG: &[u8] = b"shiro-timeline-chain";\n')
            self._write(root, "crates/shiro-book-container/src/constants.rs", 'pub const MAGIC: &[u8] = b"shiro-book-v1";\n')
            self.assertEqual(_CLI.run_checks(root), [])

            # Break HLC::LOGICAL_MAX, parameterize it, and scatter magic literals
            self._write(root, "crates/shiro-protocol/src/hlc.rs", "impl Hlc { pub const LOGICAL_MAX: u16 = 1024; }\n")
            self._write(
                root,
                "crates/shiro-protocol/src/config.rs",
                "pub struct Cfg {\n    pub hlc_logical_max: u16,\n    pub LOGICAL_MAX: u16,\n    pub logical_max: u16,\n}\n",
            )
            self._write(root, "crates/shiro-protocol/config.json", '{"hlc_logical_max": 100}\n')
            self._write(root, "crates/shiro-sync-kernel/src/bad.rs", 'pub const A: &str = "__shiro_tmp_";\npub const B: &str = "shiro-timeline-chain";\npub const C: &str = "shiro-book-v1";\n')
            vs = check_frontend_and_rust_redlines(root)
            self.assertEqual(len([v for v in vs if v.rule_id == "R8-HLC-LOGICAL-MAX"]), 5)
            self.assertEqual(len([v for v in vs if v.rule_id == "R8-CONST-SINGLE-DEF"]), 3)

    def test_rule9_rust_philosophy_allowlist_and_deps(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            # Permanent dyn_dispatch allowlist & compliant patterns
            self._write(
                root,
                "crates/shiro-sqlite-models/src/driver.rs",
                "pub type Fut = std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>;\n",
            )
            self._write(
                root,
                "apps/client/src-tauri/src/error_sink.rs",
                "pub struct Holder(std::sync::Arc<dyn ErrorSink>);\n",
            )
            self._write(
                root,
                "crates/shiro-protocol/Cargo.toml",
                '[dependencies]\nthiserror = "2"\n# anyhow = "1"\n# async-trait = "0.1"\n',
            )
            self._write(
                root,
                "apps/server/Cargo.toml",
                '[dependencies]\nanyhow = "1"\n# async-trait = "0.1"\n',
            )
            self.assertEqual(_CLI.run_checks(root, strict_client=True, deny_todo=True), [])

            # Positive violations across all Rule 9 sub-rules
            self._write(
                root,
                "crates/shiro-protocol/src/bad.rs",
                "pub trait IBookService {}\n"
                "pub struct AbstractRepo;\n"
                "pub struct BookServiceImpl;\n"
                "pub fn bad(is_hard: bool, is_ordering_barrier: bool) {\n"
                "    let _ = (is_hard, is_ordering_barrier);\n"
                "    let _: Rc<RefCell<u32>> = todo!();\n"
                "    let _: Arc<tokio::sync::Mutex<u32>> = None.unwrap();\n"
                "    let _: Box<dyn Send> = None.expect(\"x\");\n"
                "    let _ = tokio::sync::mpsc::unbounded_channel::<u8>();\n"
                "    panic!(\"boom\");\n"
                "}\n",
            )
            self._write(root, "crates/shiro-protocol/Cargo.toml", '[dependencies]\nanyhow = "1"\n')
            self._write(root, "Cargo.toml", '[workspace.dependencies]\nasync-trait = "0.1"\n')
            vs = check_frontend_and_rust_redlines(root, deny_todo=True)
            expected = {
                "R9-PANIC-PRIMITIVES",
                "R9-UNBOUNDED-CHANNEL",
                "R9-SHARED-ARC-LOCK",
                "R9-DYN-DISPATCH",
                "R9-RC-REFCELL",
                "R9-OOP-NAMING",
                "R9-BOOL-DEP",
                "R9-ANYHOW-IN-LIB",
                "R9-ASYNC-TRAIT",
                "REDLINE-9-TODO",
            }
            self.assertTrue(expected <= self._rule_ids(vs), f"Missing rules: {expected - self._rule_ids(vs)}")

    def test_client_transitional_exemptions_bidirectional_and_deny_todo(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            # Registered transitional exemptions (explicitly covering dto.rs dyn_dispatch) + todo!()
            self._write(
                root,
                "apps/client/src-tauri/src/dto.rs",
                "pub type CoverByteStream = std::pin::Pin<Box<dyn Stream>>;\n",
            )
            self._write(
                root,
                "apps/client/src-tauri/src/reader_windows.rs",
                'pub fn w(x: Option<u8>) -> u8 { x.expect("target window exists") }\n',
            )
            self._write(
                root,
                "apps/client/src-tauri/src/pdfium.rs",
                "pub type Guard = Option<Arc<Mutex<u8>>>;\n",
            )
            self._write(
                root,
                "crates/shiro-domain/src/skel.rs",
                "pub fn placeholder() { todo!(\"phase 5\"); }\n",
            )
            # Default mode: transitional exemptions + todo!() allowed
            self.assertEqual(_CLI.run_checks(root, strict_client=False, deny_todo=False), [])
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(_CLI.main(["--root", str(root)]), 0)

            # --strict-client: transitional exemptions rejected, todo!() still allowed
            strict_vs = _CLI.run_checks(root, strict_client=True, deny_todo=False)
            self.assertEqual(
                {(v.path, v.rule_id) for v in strict_vs},
                {
                    ("apps/client/src-tauri/src/dto.rs", "R9-DYN-DISPATCH"),
                    ("apps/client/src-tauri/src/reader_windows.rs", "R9-PANIC-PRIMITIVES"),
                    ("apps/client/src-tauri/src/pdfium.rs", "R9-SHARED-ARC-LOCK"),
                },
            )
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(_CLI.main(["--root", str(root), "--strict-client"]), 1)

            # --deny-todo: intercepts todo!() as REDLINE-9-TODO AND implies strict_client=True
            todo_vs = _CLI.run_checks(root, strict_client=False, deny_todo=True)
            self.assertIn(("crates/shiro-domain/src/skel.rs", "REDLINE-9-TODO"), {(v.path, v.rule_id) for v in todo_vs})
            self.assertIn(("apps/client/src-tauri/src/dto.rs", "R9-DYN-DISPATCH"), {(v.path, v.rule_id) for v in todo_vs})
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(_CLI.main(["--root", str(root), "--deny-todo"]), 1)

            # Mismatched sub-rule on registered file & unregistered path MUST fail even in default mode
            self._write(
                root,
                "apps/client/src-tauri/src/dto.rs",
                "pub type CoverByteStream = std::pin::Pin<Box<dyn Stream>>;\npub fn bad(x: Option<u8>) -> u8 { x.unwrap() }\n",
            )
            self._write(
                root,
                "apps/client/src-tauri/src/unlisted.rs",
                "pub fn bad(x: Option<u8>) -> u8 { x.unwrap() }\n",
            )
            default_vs = _CLI.run_checks(root, strict_client=False, deny_todo=False)
            self.assertEqual(
                {(v.path, v.rule_id) for v in default_vs},
                {
                    ("apps/client/src-tauri/src/dto.rs", "R9-PANIC-PRIMITIVES"),
                    ("apps/client/src-tauri/src/unlisted.rs", "R9-PANIC-PRIMITIVES"),
                },
            )

    def test_strip_rust_tests_and_comments_cfg_boundaries(self) -> None:
        src = (
            "#[cfg(test)]\n"
            "mod tests {\n"
            "    fn t() { None::<u8>.unwrap(); }\n"
            "}\n"
            '#[cfg(all(test, not(target_os = "android")))]\n'
            "mod desktop_tests {\n"
            "    fn t() { panic!(\"test\"); }\n"
            "}\n"
            "#[cfg(test)]\n"
            "pub(crate) fn helper(\n"
            "    v: Option<u8>,\n"
            ") -> u8 {\n"
            "    v.expect(\"helper\")\n"
            "}\n"
            "#[cfg(test)]\n"
            "mod test_support;\n"
            "pub fn prod_after_stripped() -> u8 { 42 }\n"
            "#[cfg(any(debug_assertions, test))]\n"
            "pub fn keep_any() { None::<u8>.unwrap(); }\n"
            "#[cfg(not(test))]\n"
            "pub fn keep_not_test() { unreachable!(); }\n"
        )
        cleaned_lines = dict(strip_rust_tests_and_comments(src))
        cleaned_text = "\n".join(cleaned_lines.values())
        self.assertNotIn("desktop_tests", cleaned_text)
        self.assertNotIn("test_support", cleaned_text)
        self.assertNotIn("helper", cleaned_text)
        self.assertIn("prod_after_stripped", cleaned_lines[17])
        self.assertIn(".unwrap()", cleaned_lines[19])
        self.assertIn("unreachable!()", cleaned_lines[21])

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            self._write(root, "crates/shiro-domain/src/cfg_mix.rs", src)
            vs = check_frontend_and_rust_redlines(root)
            self.assertEqual([v.line for v in vs if v.rule_id == "R9-PANIC-PRIMITIVES"], [19, 21])

    def test_controlled_traversal_boundaries_and_non_prod_exclusions(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            self._seed_minimal_repo(root)
            poison = (
                'SELECT * FROM books; archived_root_group_id; hlc_logical_max; '
                '"__shiro_tmp_"; None.unwrap(); fetch("https://bad"); const x: any = 1;\n'
            )
            ignored_paths = [
                "plan/notes.rs",
                "scripts/tool.rs",
                "docs/arch.rs",
                ".git/hooks/x.rs",
                ".cache/x.rs",
                "target/debug/x.rs",
                "apps/client/ui/node_modules/pkg/src/x.ts",
                "apps/client/ui/node_modules/pkg/package.json",
                "apps/client/ui/dist/bundle.js",
                "apps/client/src-tauri/gen/x.rs",
                "apps/client/src-tauri/staging/x.rs",
                "ShiroReader-v21.typ",
                "crates/shiro-domain/tests/integration.rs",
                "crates/shiro-domain/benches/perf.rs",
            ]
            for rel in ignored_paths:
                content = '{"dependencies": {"axios": "1", "@tanstack/react-query": "5"}}' if rel.endswith(".json") else poison
                self._write(root, rel, content)
            self._write(
                root,
                "Cargo.toml",
                "# sqlx = '0.8'\n# async-trait = '0.1'\n# hlc_logical_max = 1\n# archived_root_group_id = 1\n",
            )
            self.assertEqual(_CLI.run_checks(root, strict_client=True, deny_todo=True), [])


if __name__ == "__main__":
    unittest.main()
