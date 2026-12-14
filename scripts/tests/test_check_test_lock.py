"""Unit tests for scripts/check-test-lock.py (Phase 4 test read-only lock)."""

from __future__ import annotations

import importlib.util, json, os, stat, tempfile, unittest
from pathlib import Path

SCRIPT_PATH = Path(__file__).resolve().parent.parent / "check-test-lock.py"
SPEC = importlib.util.spec_from_file_location("check_test_lock", SCRIPT_PATH)
assert SPEC is not None and SPEC.loader is not None
MOD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MOD)


def _write(path: Path, text: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")
    return path


class TestPhase4TestLock(unittest.TestCase):
    def _seed_repo(self, root: Path) -> tuple[Path, Path, Path, Path]:
        prod_todo = _write(root / "apps/server/src/cas/pdfium_worker.rs", "pub fn f() { todo!() }\n#[cfg(test)]\nmod pdfium_worker_tests;\n")
        whitebox = _write(root / "apps/server/src/cas/pdfium_worker/pdfium_worker_tests.rs", "#[cfg(test)] mod tests { #[test] fn ok() {} }\n")
        integ = _write(root / "crates/shiro-domain/tests/domain_invariants.rs", "#![cfg(test)]\n#[test] fn ok() {}\n")
        ignored = _write(root / "target/tests/fake.rs", "// ignored build artifact\n")
        return prod_todo, whitebox, integ, ignored

    def _restore_writable(self, root: Path) -> None:
        for p in root.rglob("*"):
            if p.is_file():
                os.chmod(p, 0o644)

    def test_lock_and_verify_locks_only_tests_and_keeps_prod_todo_writable(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            prod, whitebox, integ, _ = self._seed_repo(root)
            manifest = root / "scripts/phase4-test-lock.json"
            try:
                data = MOD.lock_tests(root, manifest)
                self.assertEqual(data["file_count"], 2)
                self.assertIn("apps/server/src/cas/pdfium_worker/pdfium_worker_tests.rs", data["files"])
                self.assertIn("crates/shiro-domain/tests/domain_invariants.rs", data["files"])
                self.assertNotIn("apps/server/src/cas/pdfium_worker.rs", data["files"])
                self.assertEqual(stat.S_IMODE(whitebox.stat().st_mode) & 0o222, 0)
                self.assertEqual(stat.S_IMODE(integ.stat().st_mode) & 0o222, 0)
                self.assertNotEqual(stat.S_IMODE(prod.stat().st_mode) & 0o200, 0)
                ok, errs = MOD.verify_test_lock(root, manifest)
                self.assertTrue(ok, errs)
            finally:
                self._restore_writable(root)

    def test_verify_detects_tampered_header_sha_writable_unregistered_missing_and_readonly_prod(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            prod, whitebox, integ, _ = self._seed_repo(root)
            manifest = root / "scripts/phase4-test-lock.json"
            try:
                MOD.lock_tests(root, manifest)
                orig_manifest = manifest.read_text(encoding="utf-8")

                # 1) Tampering manifest header file_count or global_sha256 MUST fail --verify!
                bad = json.loads(orig_manifest)
                bad["file_count"] = 99
                bad["global_sha256"] = "0" * 64
                manifest.write_text(json.dumps(bad, sort_keys=True, indent=2) + "\n", encoding="utf-8")
                ok_hdr, errs_hdr = MOD.verify_test_lock(root, manifest, skip_mode_check=True)
                self.assertFalse(ok_hdr)
                self.assertTrue(any("file_count" in e for e in errs_hdr))
                self.assertTrue(any("global_sha256" in e for e in errs_hdr))
                manifest.write_text(orig_manifest, encoding="utf-8")

                # 2) Unregistered test file on disk MUST fail --verify with UNREGISTERED + file_count!
                extra = _write(root / "crates/shiro-domain/tests/rogue.rs", "#![cfg(test)]\n")
                ok_extra, errs_extra = MOD.verify_test_lock(root, manifest, skip_mode_check=True)
                self.assertFalse(ok_extra)
                self.assertTrue(any("UNREGISTERED" in e for e in errs_extra))
                extra.unlink()

                # 3) Making a locked test writable fails strict --verify (passes --skip-mode-check).
                os.chmod(integ, 0o644)
                ok, errs = MOD.verify_test_lock(root, manifest)
                self.assertFalse(ok)
                self.assertTrue(any("UNLOCKED" in e for e in errs))
                ok_ci, errs_ci = MOD.verify_test_lock(root, manifest, skip_mode_check=True)
                self.assertTrue(ok_ci, errs_ci)

                # 4) Tampering test content fails even with --skip-mode-check.
                integ.write_text("#![cfg(test)]\n// weakened!\n", encoding="utf-8")
                os.chmod(integ, 0o444)
                ok_tamper, errs_tamper = MOD.verify_test_lock(root, manifest, skip_mode_check=True)
                self.assertFalse(ok_tamper)
                self.assertTrue(any("TAMPERED" in e for e in errs_tamper))

                # 5) Making production todo!() file read-only MUST fail --verify!
                os.chmod(prod, 0o444)
                ok_prod, errs_prod = MOD.verify_test_lock(root, manifest)
                self.assertFalse(ok_prod)
                self.assertTrue(any("FORBIDDEN read-only production" in e for e in errs_prod))
                os.chmod(prod, 0o644)

                # 6) Deleting a locked whitebox test file fails --verify.
                os.chmod(whitebox, 0o644)
                whitebox.unlink()
                ok_del, errs_del = MOD.verify_test_lock(root, manifest)
                self.assertFalse(ok_del)
                self.assertTrue(any("MISSING" in e for e in errs_del))
            finally:
                self._restore_writable(root)


if __name__ == "__main__":
    unittest.main()
