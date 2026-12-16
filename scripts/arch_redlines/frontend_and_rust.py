from __future__ import annotations

import json
from pathlib import Path
import re

from arch_redlines import (
    DEFAULT_CONTROLLED_SUFFIXES,
    SKIP_DIRS,
    Violation,
    _mask_preserving_newlines,
    _walk_dir,
    iter_cargo_tomls,
    iter_controlled_files,
    iter_prod_rs_files,
    strip_rust_tests_and_comments,
    strip_sql_comments,
    strip_toml_comments,
)
from arch_redlines.db_and_core import _line_of, _parse_cargo_toml, _read_text, _rel

# Scoped frontend sub-rule allowlist (strictly per-file + per-sub-rule; all other files/rules are zero-exemption).
FRONTEND_ALLOWLIST: frozenset[tuple[str, str]] = frozenset({
    (
        "apps/client/ui/packages/shared/src/features/reader/engine/epub/overlayer-renderer.ts",
        "ts_explicit_any",
    ),  # foliate-js/overlayer.js generic callback variance bridge: OverlayerDrawFn<any>
    (
        "apps/client/ui/packages/shared/src/features/reader/settings/reader-settings-store.ts",
        "remote_network_api",
    ),  # Linux local custom Tauri protocol `shiro-font://` fallback fetch (non-remote)
    (
        "apps/client/ui/packages/shared/src/api/bindings.ts",
        "ts_explicit_any",
    ),  # Auto-generated tauri-specta runtime event helper uses `any`
})

# Scoped dynamic dispatch allowlist for unavoidable framework/trait boundaries.
DYN_DISPATCH_ALLOWLIST: frozenset[str] = frozenset({
    "crates/shiro-sqlite-models/src/driver.rs",
    "apps/client/src-tauri/src/error_sink.rs",
    "apps/client/src-tauri/src/import_manager.rs",
    "apps/client/src-tauri/src/commands.rs",
    "apps/client/src-tauri/src/runtime.rs",
})

_TS_COMMENT_OR_STR_RE = re.compile(
    r'"(?:\\[\s\S]|[^"\\\n])*"'
    r"|'(?:\\[\s\S]|[^'\\\n])*'"
    r"|`(?:\\[\s\S]|[^`\\])*`"
    r"|//[^\n]*"
    r"|/\*[\s\S]*?(?:\*/|$)"
)

_FRONTEND_SRC_SUFFIXES: frozenset[str] = frozenset({".ts", ".tsx", ".js", ".jsx"})
_FRONTEND_TEST_FILE_RE = re.compile(r"\.(?:test|spec)\.", re.IGNORECASE)
_FORBIDDEN_UI_DEPS: frozenset[str] = frozenset({"@tanstack/react-query", "axios"})
_PKG_DEP_FIELDS: tuple[str, ...] = (
    "dependencies", "devDependencies", "peerDependencies", "optionalDependencies",
)

_FRONTEND_SOURCE_RULES: tuple[tuple[str, str, re.Pattern[str], str, bool], ...] = (
    ("remote_network_api", "R7-REMOTE-NETWORK", re.compile(r"\bfetch\s*\(|\bnew\s+WebSocket\b|\bXMLHttpRequest\b|\baxios\b"), "Frontend forbids direct remote network API", True),
    ("forbidden_ui_dep", "R7-FORBIDDEN-UI-DEP", re.compile(r"@tanstack/react-query|\baxios\b"), "Frontend forbids @tanstack/react-query and axios", False),
    ("ts_explicit_any", "R7-TS-EXPLICIT-ANY", re.compile(r":\s*any\b|\bas\s+any\b|<\s*any\s*>"), "Frontend TypeScript forbids explicit `any`", True),
)

_HLC_RS_REL = "crates/shiro-protocol/src/hlc.rs"
_HLC_CONST_DEF_RE = re.compile(r"\bpub\s+const\s+LOGICAL_MAX\s*:\s*u16\s*=\s*(?:u16\s*::\s*MAX|65_?535)\s*;")
_HLC_LOGICAL_MAX_RE = re.compile(r"\bhlc[_-]?logical[_-]?max\b", re.IGNORECASE)
_RUST_LOGICAL_MAX_LOWER_RE = re.compile(r"\blogical_max\b")
_RUST_CONST_LOGICAL_MAX_RE = re.compile(r"\bconst\s+LOGICAL_MAX\b")
_RUST_LOGICAL_MAX_COLON_RE = re.compile(r"\bLOGICAL_MAX\s*:(?!:)")
_TRAILING_CONST_RE = re.compile(r"\bconst\s+$")
_LOGICAL_MAX_CONFIG_RE = re.compile(r"\blogical_max\b.*(?:config|env|serde|arg)", re.IGNORECASE)
_NON_RUST_LOGICAL_MAX_RE = re.compile(r"\b(?:hlc[_-]?)?logical[_-]?max\b", re.IGNORECASE)
_RULE8_SUFFIXES: frozenset[str] = DEFAULT_CONTROLLED_SUFFIXES | frozenset({".json"})

_SINGLE_DEF_LITERALS: tuple[tuple[str, str], ...] = (
    ('"__shiro_tmp_"', "crates/shiro-domain/src/constants.rs"),
    ('"shiro-timeline-chain"', "crates/shiro-crypto/src/timeline.rs"),
    ('"shiro-book-v1"', "crates/shiro-book-container/src/constants.rs"),
)

_RUST_PROD_RULES: tuple[tuple[str, str, re.Pattern[str], str, bool], ...] = (
    ("panic_primitives", "R9-PANIC-PRIMITIVES", re.compile(r"\.unwrap\s*\(|\.expect\s*\(|\b(?:panic|unreachable)\s*!\s*[\(\[\{]"), "Prod Rust forbids unwrap/expect/panic!/unreachable!", False),
    ("unbounded_channel", "R9-UNBOUNDED-CHANNEL", re.compile(r"\bunbounded_channel\b"), "Prod Rust forbids unbounded_channel", False),
    ("shared_arc_lock", "R9-SHARED-ARC-LOCK", re.compile(r"\bArc\s*<\s*(?:(?:std\s*::\s*sync|parking_lot|tokio\s*::\s*sync)\s*::\s*)?(?:Mutex|RwLock)\s*<"), "Prod Rust forbids Arc<Mutex/RwLock<...>> shared mutable state", False),
    ("dyn_dispatch", "R9-DYN-DISPATCH", re.compile(r"\b(?:Box|Arc)\s*<\s*dyn\b"), "Prod Rust forbids non-allowlisted Box<dyn>/Arc<dyn> dynamic dispatch", True),
    ("rc_refcell", "R9-RC-REFCELL", re.compile(r"\b(?:Rc|Weak)\s*<\s*RefCell\s*<"), "Prod Rust forbids Rc<RefCell<...>>/Weak<RefCell<...>> pointer trees", False),
    ("oop_naming", "R9-OOP-NAMING", re.compile(r"\btrait\s+I[A-Z]|\bAbstract[A-Z]|(?:Service|Repository)Impl\b"), "Prod Rust forbids OOP interface/impl naming", False),
    ("todo_macro", "R9-TODO", re.compile(r"\btodo\s*!\s*[\(\[\{]"), "Prod Rust forbids todo!() placeholders", False),
)
_BOOL_DEP_RE = re.compile(r"\bis_hard(?:_precondition)?\b|\bis_ordering_barrier\b")


def strip_ts_comments(source: str) -> list[tuple[int, str]]:
    src = source.replace("\r\n", "\n")

    def _replace(m: re.Match[str]) -> str:
        tok = m.group(0)
        return _mask_preserving_newlines(tok) if tok.startswith(("//", "/*")) else tok

    cleaned = _TS_COMMENT_OR_STR_RE.sub(_replace, src)
    return [(idx, line) for idx, line in enumerate(cleaned.splitlines(), start=1)]


def _find_json_key_line(text: str, section: str, key: str) -> int:
    lines = text.replace("\r\n", "\n").splitlines()
    sec_tok, key_tok, in_section = f'"{section}"', f'"{key}"', False
    for idx, line in enumerate(lines, start=1):
        if sec_tok in line:
            in_section = True
            continue
        if in_section and key_tok in line:
            return idx
    for idx, line in enumerate(lines, start=1):
        if key_tok in line:
            return idx
    return 1


def _check_rule7_frontend(root: Path, violations: list[Violation]) -> None:
    packages_dir = root / "apps/client/ui/packages"
    if packages_dir.is_dir():
        for pkg_dir in sorted(packages_dir.iterdir()):
            if not pkg_dir.is_dir() or pkg_dir.name in SKIP_DIRS:
                continue
            for path in _walk_dir(pkg_dir / "src", SKIP_DIRS):
                if path.suffix.lower() not in _FRONTEND_SRC_SUFFIXES or _FRONTEND_TEST_FILE_RE.search(path.name):
                    continue
                rel = _rel(root, path)
                lines = strip_ts_comments(_read_text(path))
                for sub_rule, rule_id, pat, msg, allow_scoped in _FRONTEND_SOURCE_RULES:
                    if allow_scoped and (rel, sub_rule) in FRONTEND_ALLOWLIST:
                        continue
                    for line_no, line in lines:
                        if m := pat.search(line):
                            violations.append(Violation(rule_id, rel, line_no, f"{msg}: {m.group(0)!r}"))

    for path in _walk_dir(root / "apps/client/ui", SKIP_DIRS):
        if path.name != "package.json":
            continue
        rel = _rel(root, path)
        text = _read_text(path)
        try:
            data = json.loads(text)
        except json.JSONDecodeError:
            continue
        if not isinstance(data, dict):
            continue
        for section in _PKG_DEP_FIELDS:
            deps = data.get(section)
            if not isinstance(deps, dict):
                continue
            for dep in sorted(deps):
                if dep in _FORBIDDEN_UI_DEPS:
                    violations.append(
                        Violation("R7-FORBIDDEN-UI-DEP", rel, _find_json_key_line(text, section, dep), f"Forbidden frontend dependency in {section}: {dep}")
                    )


def _strip_by_suffix(
    path: Path,
    rs_cache: dict[Path, list[tuple[int, str]]],
) -> list[tuple[int, str]]:
    sfx = path.suffix.lower()
    if sfx == ".rs":
        cached = rs_cache.get(path)
        if cached is None:
            cached = strip_rust_tests_and_comments(_read_text(path))
            rs_cache[path] = cached
        return cached
    text = _read_text(path)
    if sfx == ".sql":
        return strip_sql_comments(text)
    if sfx == ".toml":
        return strip_toml_comments(text)
    if sfx in _FRONTEND_SRC_SUFFIXES:
        return strip_ts_comments(text)
    return list(enumerate(text.replace("\r\n", "\n").splitlines(), start=1))


def _check_rule8_constants(
    root: Path,
    violations: list[Violation],
    rs_cache: dict[Path, list[tuple[int, str]]],
) -> None:
    hlc_path = root / _HLC_RS_REL
    if not hlc_path.is_file():
        violations.append(Violation("R8-HLC-LOGICAL-MAX", _HLC_RS_REL, 1, "Missing crates/shiro-protocol/src/hlc.rs defining Hlc::LOGICAL_MAX"))
    else:
        cleaned_hlc = "\n".join(line for _, line in _strip_by_suffix(hlc_path, rs_cache))
        if not _HLC_CONST_DEF_RE.search(cleaned_hlc):
            violations.append(Violation("R8-HLC-LOGICAL-MAX", _HLC_RS_REL, 1, "Missing `pub const LOGICAL_MAX: u16 = u16::MAX;` (or 65535) in hlc.rs"))

    for path in iter_controlled_files(root, _RULE8_SUFFIXES):
        rel = _rel(root, path)
        sfx = path.suffix.lower()
        lines = _strip_by_suffix(path, rs_cache)
        flagged_lines: set[int] = set()
        for line_no, line in lines:
            if _HLC_LOGICAL_MAX_RE.search(line):
                flagged_lines.add(line_no)
                violations.append(Violation("R8-HLC-LOGICAL-MAX", rel, line_no, "Forbidden hlc_logical_max configurable identifier"))
            elif sfx == ".rs":
                if (
                    _RUST_LOGICAL_MAX_LOWER_RE.search(line)
                    or _LOGICAL_MAX_CONFIG_RE.search(line)
                    or (rel != _HLC_RS_REL and _RUST_CONST_LOGICAL_MAX_RE.search(line))
                ):
                    flagged_lines.add(line_no)
                    violations.append(Violation("R8-HLC-LOGICAL-MAX", rel, line_no, "Forbidden parameterization or duplicate definition of LOGICAL_MAX"))
            elif _NON_RUST_LOGICAL_MAX_RE.search(line):
                flagged_lines.add(line_no)
                violations.append(Violation("R8-HLC-LOGICAL-MAX", rel, line_no, "Forbidden LOGICAL_MAX configuration exposure"))
        if sfx == ".rs":
            cleaned = "\n".join(line for _, line in lines)
            for m in _RUST_LOGICAL_MAX_COLON_RE.finditer(cleaned):
                if not _TRAILING_CONST_RE.search(cleaned[: m.start()]):
                    ln = _line_of(cleaned, m.start())
                    if ln not in flagged_lines:
                        flagged_lines.add(ln)
                        violations.append(Violation("R8-HLC-LOGICAL-MAX", rel, ln, "Forbidden parameterization of LOGICAL_MAX"))

    for path in iter_prod_rs_files(root):
        rel = _rel(root, path)
        for line_no, line in _strip_by_suffix(path, rs_cache):
            for lit, allowed_rel in _SINGLE_DEF_LITERALS:
                if lit in line and rel != allowed_rel:
                    violations.append(
                        Violation("R8-CONST-SINGLE-DEF", rel, line_no, f"Forbidden scattered magic literal {lit}; single definition belongs in {allowed_rel}")
                    )


def _check_rule9_rust_philosophy(
    root: Path,
    violations: list[Violation],
    rs_cache: dict[Path, list[tuple[int, str]]],
) -> None:
    for path in iter_prod_rs_files(root):
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in _strip_by_suffix(path, rs_cache))
        for sub_rule, rule_id, pat, msg, allow_exempt in _RUST_PROD_RULES:
            if allow_exempt and sub_rule == "dyn_dispatch" and rel in DYN_DISPATCH_ALLOWLIST:
                continue
            for m in pat.finditer(cleaned):
                violations.append(Violation(rule_id, rel, _line_of(cleaned, m.start()), f"{msg}: {m.group(0)!r}"))

    for path in iter_prod_rs_files(root, ("crates",)):
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in _strip_by_suffix(path, rs_cache))
        for m in _BOOL_DEP_RE.finditer(cleaned):
            violations.append(Violation("R9-BOOL-DEP", rel, _line_of(cleaned, m.start()), f"Forbidden boolean dependency edge naming (use DepKind enum): {m.group(0)!r}"))

    for path in iter_cargo_tomls(root):
        rel = _rel(root, path)
        deps, _ = _parse_cargo_toml(strip_toml_comments(_read_text(path)))
        for crate, line_no in deps:
            if crate == "async-trait":
                violations.append(Violation("R9-ASYNC-TRAIT", rel, line_no, "Forbidden async-trait dependency"))
            if crate == "anyhow" and rel.startswith("crates/"):
                violations.append(Violation("R9-ANYHOW-IN-LIB", rel, line_no, "Forbidden anyhow dependency in library crate"))


def check_frontend_and_rust_redlines(root: Path) -> list[Violation]:
    violations: list[Violation] = []
    rs_cache: dict[Path, list[tuple[int, str]]] = {}
    _check_rule7_frontend(root, violations)
    _check_rule8_constants(root, violations, rs_cache)
    _check_rule9_rust_philosophy(root, violations, rs_cache)
    return violations
