from __future__ import annotations

import contextlib, importlib.util, io, json, tempfile, textwrap, unittest
from pathlib import Path

_SCRIPTS_DIR = Path(__file__).resolve().parent.parent
_TS = "apps/client/ui/packages/shared/src"
_BOOK_SEARCH, _TYPES_TS, _LIBRARY_TS = f"{_TS}/lib/book-search.ts", f"{_TS}/lib/types.ts", f"{_TS}/api/library.ts"
_READER_BRIDGE, _REGION_INDEX = f"{_TS}/api/reader-bridge.ts", f"{_TS}/region/index.ts"

_SPEC = importlib.util.spec_from_file_location("check_signature_freeze_cli", _SCRIPTS_DIR / "check-signature-freeze.py")
assert _SPEC is not None and _SPEC.loader is not None
_CLI = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(_CLI)


class SignatureFreezeTestCase(unittest.TestCase):
    def setUp(self) -> None:
        self._td = tempfile.TemporaryDirectory()
        self.addCleanup(self._td.cleanup)
        self.root, self.baseline = Path(self._td.name), Path(self._td.name) / "baseline.json"

    def _write(self, rel: str, content: str) -> Path:
        path = self.root / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(textwrap.dedent(content).lstrip("\n"), encoding="utf-8", newline="\n")
        return path

    def _run(self, mode: str, baseline: Path | None = None) -> tuple[int, str, str]:
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            rc = _CLI.main([mode, "--root", str(self.root), "--baseline", str(baseline or self.baseline)])
        return rc, out.getvalue(), err.getvalue()

    def _generate(self, baseline: Path | None = None) -> dict[str, object]:
        target = baseline or self.baseline
        rc, _, err = self._run("--generate", target)
        self.assertEqual(rc, 0, msg=err)
        return json.loads(target.read_text(encoding="utf-8"))

    def _assert_ok(self, baseline: Path | None = None) -> None:
        rc, _, err = self._run("--verify", baseline)
        self.assertEqual(rc, 0, msg=err)

    def _assert_fail(self, *needles: str, baseline: Path | None = None) -> str:
        rc, _, err = self._run("--verify", baseline)
        self.assertEqual(rc, 1)
        self.assertIn("--- baseline/", err)
        for needle in needles:
            self.assertIn(needle, err)
        return err

    def _assert_tamper_variants(self, rel: str, variants: tuple[str, ...], needle: str) -> None:
        for content in variants:
            self._write(rel, content)
            self._assert_fail(needle)

    def test_01_deterministic_generation(self) -> None:
        self._write("crates/shiro-domain/src/lib.rs", "pub struct BookId(pub u64);\n")
        self._write("apps/client/src-tauri/src/lib.rs", "pub fn boot() -> bool { true }\n")
        self._write(_TYPES_TS, "export interface Book { readonly id: string }\n")
        b1, b2 = self.root / "b1.json", self.root / "b2.json"
        m1, m2 = self._generate(b1), self._generate(b2)
        self.assertEqual(b1.read_bytes(), b2.read_bytes())
        self.assertEqual(m1["global_sha256"], m2["global_sha256"])
        self.assertEqual(m1["schema_version"], 1)
        self._assert_ok(b1)

    def test_02_rust_body_and_private_field_evolution(self) -> None:
        rel = "crates/shiro-domain/src/lib.rs"
        self._write(rel, """
            pub struct E;
            pub async fn foo(x: u32) -> Result<(), E> { todo!() }
            pub unsafe extern "C" fn abi_hook(ptr: *const u8) { todo!() }
            pub struct Opaque { inner: u8 }
        """)
        self.assertEqual(self._generate()["files"][rel]["signatures"], [
            "pub struct E",
            "pub async fn foo(x: u32) -> Result<(), E>",
            'pub unsafe extern "C" fn abi_hook(ptr: *const u8)',
            "pub struct Opaque {}",
        ])
        self._write(rel, """
            pub struct E;
            pub async fn foo(x: u32) -> Result<(), E> {
                let acc = (0..x).fold(0u32, |a, b| a.wrapping_add(b));
                if acc == 0 { Ok(()) } else { Err(E) }
            }
            pub unsafe extern "C" fn abi_hook(ptr: *const u8) {
                if !ptr.is_null() {
                    let _byte = unsafe { *ptr };
                }
            }
            pub struct Opaque { inner: u8, cache: usize }
        """)
        self._assert_ok()

    def test_03_rust_restricted_vis_and_zero_pub_submodule(self) -> None:
        lib_rel, sub_rel = "crates/shiro-domain/src/lib.rs", "crates/shiro-domain/src/internal_helper.rs"
        self._write(lib_rel, "pub struct Visible { pub id: u64 }\n")
        self._generate()
        self._write(lib_rel, """
            pub struct Visible { pub id: u64, pub(crate) cache: usize }
            pub(crate) fn helper() -> usize { 1 }
            pub(super) struct Internal;
        """)
        self._write(sub_rel, """
            pub(crate) struct InternalBuf;
            impl Default for InternalBuf { fn default() -> Self { Self } }
            pub(crate) fn scratch() -> InternalBuf { InternalBuf::default() }
        """)
        self.assertNotIn(sub_rel, _CLI.build_freeze_manifest(self.root)["files"])
        self._assert_ok()
        self._write(sub_rel, "pub(crate) struct InternalBuf;\npub fn leak() -> bool { true }\n")
        self._assert_fail(sub_rel, "+pub fn leak() -> bool")

    def test_04_rust_public_trait_impl_freeze_and_evolution(self) -> None:
        rel = "apps/client/src-tauri/src/eviction.rs"
        decls = "pub struct BookEvictionNotice { pub id: u64 }\npub struct BookEvictionNoticeDto { pub id: u64 }\n"
        self._write(rel, decls + "impl From<&BookEvictionNotice> for BookEvictionNoticeDto { fn from(_: &BookEvictionNotice) -> Self { todo!() } }\n")
        self.assertIn("impl From<&BookEvictionNotice> for BookEvictionNoticeDto", self._generate()["files"][rel]["signatures"])
        self._write(rel, decls + """
            impl From<&BookEvictionNotice> for BookEvictionNoticeDto {
                fn from(src: &BookEvictionNotice) -> Self {
                    let id = src.id;
                    Self { id }
                }
            }
        """)
        self._assert_ok()
        self._write(rel, decls)
        self._assert_fail("-impl From<&BookEvictionNotice> for BookEvictionNoticeDto")
        self._write(rel, decls + """
            impl TryFrom<&BookEvictionNotice> for BookEvictionNoticeDto {
                type Error = ();
                fn try_from(src: &BookEvictionNotice) -> Result<Self, ()> { Ok(Self { id: src.id }) }
            }
        """)
        self._assert_fail("+impl TryFrom<&BookEvictionNotice> for BookEvictionNoticeDto")

    def test_05_ts_const_let_evolution_and_type_tamper(self) -> None:
        base = textwrap.dedent("""
            export interface TauriBridge { ping(): number }
            export interface ReaderBridge { open(id: string): void }
            export const tauriBridge: TauriBridge = { ping: () => 1 }
            export let readerBridge: ReaderBridge = tauriReaderBridge
            export function invokePing(): number { return tauriBridge.ping() }
        """).lstrip("\n")
        self._write(_READER_BRIDGE, base)
        self._generate()
        evolved = (
            base.replace("() => 1", "() => 2 + 3")
            .replace("= tauriReaderBridge", "= customReaderBridge")
            .replace("{ return tauriBridge.ping() }", "{\n  const n = tauriBridge.ping()\n  return n + 1\n}")
        )
        self._write(_READER_BRIDGE, evolved)
        self._assert_ok()
        self._assert_tamper_variants(_READER_BRIDGE, (
            evolved.replace("readerBridge: ReaderBridge", "readerBridge: LegacyReaderBridge"),
            evolved.replace("export let readerBridge: ReaderBridge = customReaderBridge\n", ""),
        ), "readerBridge")

    def test_06_ts_semi_false_multiline_discriminated_union(self) -> None:
        src = textwrap.dedent("""
            export type TagValueRule =
              | { readonly kind: "flag_only" }
              | { readonly kind: "free_text" }
              | { readonly kind: "regex_constrained"; readonly pattern: string }
            export interface DirtyBookMetadataPatch { readonly subtitle?: string | null }
        """).lstrip("\n")
        self._write(_TYPES_TS, src)
        sigs = self._generate()["files"][_TYPES_TS]["signatures"]
        self.assertEqual(len(sigs), 2)
        self.assertTrue(sigs[0].startswith("export type TagValueRule ="))
        self.assertTrue(sigs[1].startswith("export interface DirtyBookMetadataPatch"))
        self._assert_ok()
        self._assert_tamper_variants(_TYPES_TS, (
            src.replace("readonly pattern: string", "readonly pattern: RegExp"),
            src.replace("readonly pattern: string", "readonly regex: string"),
            src.replace('  | { readonly kind: "free_text" }\n', ""),
        ), "TagValueRule")

    def test_07_rust_public_signature_tamper_blocked(self) -> None:
        rel = "crates/shiro-protocol/src/lib.rs"
        src = textwrap.dedent("""
            pub use crate::inner::Alpha;
            pub struct Record { pub count: u32 }
            pub enum Status { Active, Archived }
            pub trait Codec { fn encode(&self, v: u32) -> Vec<u8>; }
            pub fn compute(a: u32) -> u32 { a }
            pub extern "C" fn c_entry(x: i32) -> i32 { x }
        """).lstrip("\n")
        self._write(rel, src)
        self._generate()
        self._assert_tamper_variants(rel, tuple(src.replace(old, new, 1) for old, new in (
            ("pub count: u32", "pub count: u64"),
            ("Active, Archived", "Active, Archived, Deleted"),
            ("Active, Archived", "Active"),
            ("fn encode(&self, v: u32) -> Vec<u8>;", "fn encode(&self, v: u64) -> Vec<u8>;"),
            ("pub fn compute(a: u32) -> u32", "pub fn compute(a: u32) -> u64"),
            ('pub extern "C" fn c_entry(x: i32) -> i32', 'pub extern "C" fn c_entry(x: i64) -> i32'),
            ("pub use crate::inner::Alpha;", "pub use crate::inner::Beta;"),
        )), rel)

    def test_08_ts_public_contract_tamper_blocked(self) -> None:
        src = textwrap.dedent("""
            export interface LibraryApi { readonly version: number; list(limit: number): Promise<string[]> }
            export function loadBook(id: string): Promise<string> { return Promise.resolve(id) }
            export { Foo, Bar } from "../lib/types"
        """).lstrip("\n")
        self._write(_LIBRARY_TS, src)
        self._generate()
        self._assert_tamper_variants(_LIBRARY_TS, tuple(src.replace(old, new, 1) for old, new in (
            ("readonly version: number", "readonly version: string"),
            ("list(limit: number): Promise<string[]>", "list(limit: string): Promise<string[]>"),
            ("loadBook(id: string): Promise<string>", "loadBook(id: number): Promise<string>"),
            ("loadBook(id: string): Promise<string>", "loadBook(id: string): Promise<number>"),
            ("export { Foo, Bar }", "export { Foo }"),
        )), _LIBRARY_TS)

    def test_09_tests_module_and_comments_zero_false_positive(self) -> None:
        rs_rel = "crates/shiro-domain/src/lib.rs"
        self._write(rs_rel, "pub fn keep() -> u8 { 1 }\n#[cfg(test)]\nmod tests { #[test] fn t1() {} }\n")
        self._write(_REGION_INDEX, 'export const REGION_TAG = "v1"\n')
        self._generate()
        self._write(rs_rel, """
            /// updated doc comment
            /* block comment */
            pub fn keep() -> u8 { 1 } // trailing comment
            #[cfg(test)]
            mod tests { #[test] fn t1() {} #[test] fn t2() { assert_eq!(1, 1); } pub fn helper() {} }
        """)
        self._write(_REGION_INDEX, '/** JSDoc updated */\n// line comment\nexport const REGION_TAG = "v1"\n')
        self._assert_ok()

    def test_10_ts_regex_template_arrow_generics_and_runtime_const_regression(self) -> None:
        src = textwrap.dedent(r'''
            const TAG_NAME_STOP = /[\s:"]/
            export function cmp(a: number, b: number): boolean {
              const c = a + 1, d = b + 1
              const bump = (x: number) => x + 1
              if (a < b || c > d || a <= b || c >= d || (a << 1) > (b >> 1)) {
                return bump(a) > 0 && !TAG_NAME_STOP.test("a->b")
              }
              return false
            }
            export function formatTagToken(name: string, value?: string | null): string {
              return `#${name}:"${value.replace(/[\\"]/g, (c) => `\\${c}`)}"`
            }
            export type IndexedTag = { /** doc */ tokenName: string }
            export type NestedGeneric = Readonly<Record<string, Array<number>>>
            export type AsyncHandler = (
              a: Foo
            ) => Promise<
              Bar
            >
            export interface AfterArrow { run(cb: (x: number) => Promise<void>): () => void }
            export const LANGUAGE_VALUE_REGEX = `^(?:${ITEMS.map(({ code }) => code).join("|")})$`
            export const NEXT_CONST = "ok"
            export function commitSearchDraft(draft: string): { query: string } { return { query: draft } }
        ''').lstrip("\n")
        self._write(_BOOK_SEARCH, src)
        sigs = self._generate()["files"][_BOOK_SEARCH]["signatures"]
        self.assertEqual(sigs, [
            "export function cmp(a: number, b: number): boolean",
            "export function formatTagToken(name: string, value?: string | null): string",
            "export type IndexedTag = { tokenName: string }",
            "export type NestedGeneric = Readonly<Record<string, Array<number>>>",
            "export type AsyncHandler = ( a: Foo ) => Promise< Bar >",
            "export interface AfterArrow { run(cb: (x: number) => Promise<void>): () => void }",
            "export const LANGUAGE_VALUE_REGEX",
            'export const NEXT_CONST = "ok"',
            "export function commitSearchDraft(draft: string): { query: string }",
        ])
        self.assertNotIn("doc", sigs[2])
        benign = (
            src.replace("/** doc */", "/** edited JSDoc */ /* extra */")
            .replace("return false", "return a !== b")
            .replace(r'return `#${name}:"${value.replace(/[\\"]/g, (c) => `\\${c}`)}"`', "return name")
            .replace('ITEMS.map(({ code }) => code).join("|")', 'ITEMS.map((item) => item.code).join("|")')
            .replace("return { query: draft }", "return { query: draft.trim() }")
        )
        self._write(_BOOK_SEARCH, benign)
        self._assert_ok()
        self._assert_tamper_variants(_BOOK_SEARCH, (
            src.replace('export const LANGUAGE_VALUE_REGEX = `^(?:${ITEMS.map(({ code }) => code).join("|")})$`\n', ""),
            src.replace("LANGUAGE_VALUE_REGEX", "LANGUAGE_PATTERN_REGEX"),
            src.replace("Promise<void>", "Promise<boolean>"),
            src.replace("Bar", "Baz"),
            src.replace("{ query: string }", "{ query: number }"),
        ), _BOOK_SEARCH)


if __name__ == "__main__":
    unittest.main()
