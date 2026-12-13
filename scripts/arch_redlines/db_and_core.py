from __future__ import annotations

from pathlib import Path
import re

from arch_redlines import (
    SKIP_DIRS,
    Violation,
    _walk_dir,
    iter_cargo_tomls,
    iter_controlled_files,
    iter_prod_rs_files,
    scan_balanced,
    scan_rust_literal,
    strip_rust_tests_and_comments,
    strip_sql_comments,
    strip_toml_comments,
)

_INLINE_SQL_RE = re.compile(
    r"\b(?:"
    r"SELECT\s+.+\s+FROM"
    r"|INSERT\s+INTO"
    r"|UPDATE\s+(?:OR\s+\w+\s+)?[A-Za-z_\"`\[\]][\w.\"`\[\]]*\s+SET"
    r"|DELETE\s+FROM"
    r"|CREATE\s+(?:TABLE|INDEX|UNIQUE)"
    r"|PRAGMA\s+\w+"
    r")\b",
    re.IGNORECASE,
)

_SQL_DML_PATTERNS: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"\bINSERT\s+INTO\b", re.IGNORECASE), "Tier 2 SQL forbids business DML: INSERT INTO"),
    (
        re.compile(r'\bUPDATE\s+(?:OR\s+\w+\s+)?[A-Za-z_"`\[\]][\w."`\[\]]*\s+SET\b', re.IGNORECASE),
        "Tier 2 SQL forbids business DML: UPDATE ... SET",
    ),
    (re.compile(r"\bDELETE\s+FROM\b", re.IGNORECASE), "Tier 2 SQL forbids business DML: DELETE FROM"),
)
_SQL_SELECT_RE = re.compile(r"\bSELECT\b", re.IGNORECASE)
_SQL_NULLS_NOT_DISTINCT_RE = re.compile(r"\bNULLS\s+NOT\s+DISTINCT\b", re.IGNORECASE)

_TOASTY_ESCAPE_PATTERNS: tuple[re.Pattern[str], ...] = (
    re.compile(r"\btoasty\s*::\s*sql\s*::\s*(?:query|statement)\b"),
    re.compile(r"\btoasty\s*::\s*sql\s*::\s*\{[^}]*\b(?:query|statement)\b"),
)

_TABLE_PREFIX_RE = re.compile(r"\btable_name_prefix\b")
_TABLE_ATTR_RE = re.compile(r"#\s*\[\s*table\s*=")
_MACRO_DEF_RE = re.compile(r"\bmacro_rules\s*!\s*([A-Za-z_]\w*)\s*([{(\[])")
_TABLE_FAMILY_CALL_RE = re.compile(r"\bdefine_library_table_family\s*!\s*([{(\[])")
_CONCAT_MACRO_RE = re.compile(r"\bconcat\s*!")
_LITERAL_FRAG_RE = re.compile(r"\$[A-Za-z_]\w*\s*:\s*literal\b")

_RESTRICT_PARENT_STRUCT_RE = re.compile(r"\bstruct\s+(BookGroupRecord|TagDefinitionRecord|BookRecord)\b")
_HAS_REL_ATTR_RE = re.compile(r"#\s*\[\s*(?:[A-Za-z_]\w*\s*::\s*)?(?:has_many|has_one)\b")
_ARCHIVED_ROOT_RE = re.compile(r"\barchived_root_group_id\b")

_FORBIDDEN_SQLITE_DRIVERS: frozenset[str] = frozenset({"toasty-driver-sqlite", "sqlx", "diesel", "sea-orm"})
_FORBIDDEN_CORE_DEPS: frozenset[str] = frozenset({
    "tokio", "toasty", "toasty-core", "rusqlite", "fjall",
    "axum", "tauri", "async-trait", "reqwest", "anyhow",
})
_LAYER_FORBIDDEN_EDGES: tuple[tuple[str, frozenset[str]], ...] = (
    ("apps/client/src-tauri/Cargo.toml", frozenset({"shiro-sqlite-models", "shiro-telemetry"})),
    ("apps/server/Cargo.toml", frozenset({"shiro-client-engine", "fjall"})),
)

_DOMAIN_FORBIDDEN: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"\bHlc\b"), "shiro-domain forbids Hlc"),
    (re.compile(r"\bServerSeq\b"), "shiro-domain forbids ServerSeq"),
    (re.compile(r"\bLocalSeq\b"), "shiro-domain forbids LocalSeq"),
    (re.compile(r"\bCommandEnvelope\b"), "shiro-domain forbids CommandEnvelope"),
    (re.compile(r"\basync\b"), "shiro-domain forbids async"),
    (re.compile(r"\.await\b"), "shiro-domain forbids .await"),
    (re.compile(r"\bSystemTime\s*::\s*now\b"), "shiro-domain forbids SystemTime::now"),
    (re.compile(r"\bInstant\s*::\s*now\b"), "shiro-domain forbids Instant::now"),
    (re.compile(r"\bstd\s*::\s*fs\b"), "shiro-domain forbids std::fs"),
    (re.compile(r"\btoasty\s*::"), "shiro-domain forbids toasty::"),
    (re.compile(r"\bUuid\s*::\s*now_v7\b"), "shiro-domain forbids Uuid::now_v7"),
)

_KERNEL_FORBIDDEN: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"\basync\b"), "shiro-sync-kernel forbids async"),
    (re.compile(r"\.await\b"), "shiro-sync-kernel forbids .await"),
    (re.compile(r"\bSystemTime\s*::\s*now\b"), "shiro-sync-kernel forbids SystemTime::now"),
    (re.compile(r"\bInstant\s*::\s*now\b"), "shiro-sync-kernel forbids Instant::now"),
    (re.compile(r"\bstd\s*::\s*fs\b"), "shiro-sync-kernel forbids std::fs"),
    (re.compile(r"\btoasty\s*::"), "shiro-sync-kernel forbids toasty::"),
    (re.compile(r"\bdyn\s+(?:[A-Za-z_]\w*\s*::\s*)*CasLookup\b"), "shiro-sync-kernel forbids dyn CasLookup"),
    (
        re.compile(r"\bdyn\s+(?:[A-Za-z_]\w*\s*::\s*)*FootprintTopologyLookup\b"),
        "shiro-sync-kernel forbids dyn FootprintTopologyLookup",
    ),
)

_TOML_SECTION_RE = re.compile(r"^\s*\[([^\[\]]+)\]\s*$")
_DEP_TABLE_RE = re.compile(r"^(?:(?:workspace|target\..+)\.)?(?:dependencies|dev-dependencies|build-dependencies)$")
_DEP_SUBTABLE_RE = re.compile(
    r"^(?:(?:workspace|target\..+)\.)?(?:dependencies|dev-dependencies|build-dependencies)\.([A-Za-z0-9_-]+|\"[^\"]+\"|'[^']+')$"
)
_TOML_KV_RE = re.compile(r"^\s*([A-Za-z0-9_-]+|\"[^\"]+\"|'[^']+')(?:\.([A-Za-z0-9_-]+))?\s*=\s*(.*)$")
_PKG_ASSIGN_RE = re.compile(r'\bpackage\s*=\s*(?:"([^"]+)"|\'([^\']+)\')')
_QUOTED_STR_RE = re.compile(r'"([^"]+)"|\'([^\']+)\'')
_CLOSING_DELIM: dict[str, str] = {"{": "}", "(": ")", "[": "]"}


def _rel(root: Path, path: Path) -> str:
    return path.relative_to(root).as_posix()


def _line_of(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


def _norm_crate(name: str) -> str:
    return name.strip().strip("\"'").replace("_", "-").lower()


def _read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8", errors="replace")


def _extract_quoted(text: str) -> list[str]:
    return [a or b for a, b in _QUOTED_STR_RE.findall(text)]


def _parse_cargo_toml(
    lines: list[tuple[int, str]],
) -> tuple[list[tuple[str, int]], list[tuple[str, str, int]]]:
    deps: list[tuple[str, int]] = []
    dep_features: list[tuple[str, str, int]] = []
    seen_deps: set[tuple[str, int]] = set()
    seen_feats: set[tuple[str, str, int]] = set()

    def add_dep(name: str, line_no: int) -> None:
        norm = _norm_crate(name)
        if norm and (norm, line_no) not in seen_deps:
            seen_deps.add((norm, line_no))
            deps.append((norm, line_no))

    def add_feat(crate: str, feat: str, line_no: int) -> None:
        norm = _norm_crate(crate)
        if norm and (norm, feat, line_no) not in seen_feats:
            seen_feats.add((norm, feat, line_no))
            dep_features.append((norm, feat, line_no))

    section_kind = ""
    aliases: dict[str, set[str]] = {}
    pending_feats: list[tuple[str, str, int]] = []
    sub_alias = ""
    array_alias: str | None = None
    in_features_array = False

    def flush_section() -> None:
        nonlocal aliases, pending_feats, sub_alias, array_alias
        for alias, feat, ln in pending_feats:
            for crate in ({alias} | aliases.get(alias, set())):
                add_feat(crate, feat, ln)
        aliases, pending_feats, sub_alias, array_alias = {}, [], "", None

    def consume_array(chunk: str, line_no: int, alias: str) -> bool:
        close_idx = chunk.find("]")
        segment = chunk if close_idx == -1 else chunk[:close_idx]
        for item in _extract_quoted(segment):
            pending_feats.append((alias, item, line_no))
        return close_idx == -1

    for line_no, raw in lines:
        s = raw.strip()
        if not s:
            continue
        if sec_m := _TOML_SECTION_RE.match(s):
            flush_section()
            in_features_array = False
            sec = sec_m.group(1).strip()
            if _DEP_TABLE_RE.match(sec):
                section_kind = "dep_table"
            elif sub_m := _DEP_SUBTABLE_RE.match(sec):
                section_kind = "dep_subtable"
                sub_alias = _norm_crate(sub_m.group(1))
                add_dep(sub_alias, line_no)
            elif sec == "features":
                section_kind = "features"
            else:
                section_kind = ""
            continue

        if array_alias is not None:
            if not consume_array(s, line_no, array_alias):
                array_alias = None
            continue

        if section_kind == "features":
            if in_features_array or "=" in s:
                rhs = s.split("=", 1)[1] if (not in_features_array and "=" in s) else s
                for item in _extract_quoted(rhs):
                    if item.startswith("dep:"):
                        add_dep(item[4:], line_no)
                    elif "/" in item:
                        crate_part, feat_part = item.split("/", 1)
                        crate_clean = crate_part.rstrip("?")
                        add_dep(crate_clean, line_no)
                        add_feat(crate_clean, feat_part, line_no)
                if "[" in rhs and "]" not in rhs:
                    in_features_array = True
                elif "]" in rhs:
                    in_features_array = False
            continue

        kv_m = _TOML_KV_RE.match(s)
        if not kv_m:
            continue
        key_raw, subkey, rhs = kv_m.group(1), kv_m.group(2), kv_m.group(3)

        if section_kind == "dep_table":
            alias = _norm_crate(key_raw)
            add_dep(alias, line_no)
            if subkey == "package":
                for pkg in _extract_quoted(rhs):
                    add_dep(pkg, line_no)
                    aliases.setdefault(alias, set()).add(_norm_crate(pkg))
            elif pkg_m := _PKG_ASSIGN_RE.search(rhs):
                pkg = pkg_m.group(1) or pkg_m.group(2)
                add_dep(pkg, line_no)
                aliases.setdefault(alias, set()).add(_norm_crate(pkg))
            if subkey == "features" and "[" in rhs:
                if consume_array(rhs.split("[", 1)[1], line_no, alias):
                    array_alias = alias
            elif feat_m := re.search(r"\bfeatures\s*=\s*\[", rhs):
                if consume_array(rhs[feat_m.end() :], line_no, alias):
                    array_alias = alias
        elif section_kind == "dep_subtable":
            key = key_raw.strip("\"'")
            if key == "package":
                for pkg in _extract_quoted(rhs):
                    norm_pkg = _norm_crate(pkg)
                    add_dep(norm_pkg, line_no)
                    aliases.setdefault(sub_alias, set()).add(norm_pkg)
            elif key == "features" and "[" in rhs:
                if consume_array(rhs.split("[", 1)[1], line_no, sub_alias):
                    array_alias = sub_alias

    flush_section()
    return deps, dep_features


def _check_rule1_sql(root: Path, violations: list[Violation]) -> None:
    for path in iter_prod_rs_files(root, ("crates", "apps/client/src-tauri", "apps/server")):
        rel = _rel(root, path)
        lines = strip_rust_tests_and_comments(_read_text(path))
        flagged: set[int] = set()
        for line_no, line in lines:
            if m := _INLINE_SQL_RE.search(line):
                flagged.add(line_no)
                violations.append(Violation("R1-RAW-SQL", rel, line_no, f"Inline SQL forbidden in prod Rust: {m.group(0)!r}"))
        cleaned = "\n".join(line for _, line in lines)
        i, n = 0, len(cleaned)
        while i < n:
            lit_end = scan_rust_literal(cleaned, i)
            if lit_end is not None:
                lit = cleaned[i:lit_end]
                if "\n" in lit and (m := _INLINE_SQL_RE.search(re.sub(r"\s+", " ", lit))):
                    ln = _line_of(cleaned, i)
                    if ln not in flagged:
                        flagged.add(ln)
                        violations.append(Violation("R1-RAW-SQL", rel, ln, f"Multiline inline SQL forbidden in prod Rust: {m.group(0)!r}"))
                i = lit_end
            else:
                i += 1

    sql_root = root / "crates/shiro-sqlite-models/sql"
    for path in _walk_dir(sql_root, SKIP_DIRS):
        if path.suffix.lower() != ".sql":
            continue
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in strip_sql_comments(_read_text(path)))
        for pat, msg in _SQL_DML_PATTERNS:
            for m in pat.finditer(cleaned):
                violations.append(Violation("R1-TIER2-SQL", rel, _line_of(cleaned, m.start()), msg))
        rel_parts = path.relative_to(sql_root).parts
        sub = rel_parts[0] if rel_parts else ""
        if sub in ("migrations", "pragmas", "maintenance"):
            for m in _SQL_SELECT_RE.finditer(cleaned):
                violations.append(Violation("R1-TIER2-SQL", rel, _line_of(cleaned, m.start()), f"Tier 2 sql/{sub} forbids SELECT"))
        if sub == "migrations":
            for m in _SQL_NULLS_NOT_DISTINCT_RE.finditer(cleaned):
                violations.append(Violation("R1-TIER2-SQL", rel, _line_of(cleaned, m.start()), "Tier 2 sql/migrations forbids NULLS NOT DISTINCT"))


def _check_rule2_toasty_escape(root: Path, violations: list[Violation]) -> None:
    for path in iter_prod_rs_files(root):
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in strip_rust_tests_and_comments(_read_text(path)))
        seen: set[int] = set()
        for pat in _TOASTY_ESCAPE_PATTERNS:
            for m in pat.finditer(cleaned):
                ln = _line_of(cleaned, m.start())
                if ln not in seen:
                    seen.add(ln)
                    violations.append(Violation("R2-TOASTY-ESCAPE", rel, ln, "Forbidden Toasty raw SQL escape (toasty::sql::query/statement)"))


def _check_rule3_second_sqlite(root: Path, violations: list[Violation]) -> None:
    for path in iter_cargo_tomls(root):
        rel = _rel(root, path)
        deps, dep_features = _parse_cargo_toml(strip_toml_comments(_read_text(path)))
        for crate, line_no in deps:
            if crate in _FORBIDDEN_SQLITE_DRIVERS:
                violations.append(Violation("R3-SECOND-SQLITE", rel, line_no, f"Forbidden second SQLite driver/ORM: {crate}"))
        for crate, feat, line_no in dep_features:
            if crate == "toasty" and feat == "sqlite":
                violations.append(Violation("R3-SECOND-SQLITE", rel, line_no, "Forbidden toasty sqlite feature (must use ShiroSqliteDriver)"))


def _check_rule4_table_macros(root: Path, violations: list[Violation]) -> None:
    for path in iter_prod_rs_files(root):
        rel = _rel(root, path)
        for line_no, line in strip_rust_tests_and_comments(_read_text(path)):
            if _TABLE_PREFIX_RE.search(line):
                violations.append(Violation("R4-TABLE-PREFIX", rel, line_no, "Forbidden table_name_prefix dual-pool pattern"))

    for path in iter_prod_rs_files(root, ("crates/shiro-sqlite-models/src",)):
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in strip_rust_tests_and_comments(_read_text(path)))
        seen: set[tuple[int, str]] = set()

        def emit(pos: int, msg: str) -> None:
            ln = _line_of(cleaned, pos)
            if (ln, msg) not in seen:
                seen.add((ln, msg))
                violations.append(Violation("R4-TABLE-MACRO", rel, ln, msg))

        for m in _TABLE_ATTR_RE.finditer(cleaned):
            open_b = cleaned.find("[", m.start())
            end_b = scan_balanced(cleaned, open_b, "[", "]")
            for cm in _CONCAT_MACRO_RE.finditer(cleaned, open_b, end_b):
                emit(cm.start(), "Forbidden concat! inside #[table = ...] attribute")

        for m in _MACRO_DEF_RE.finditer(cleaned):
            open_idx, open_ch = m.end() - 1, m.group(2)
            end_idx = scan_balanced(cleaned, open_idx, open_ch, _CLOSING_DELIM[open_ch])
            for cm in _CONCAT_MACRO_RE.finditer(cleaned, open_idx, end_idx):
                emit(cm.start(), f"Forbidden concat! inside macro_rules! {m.group(1)}")
            for lm in _LITERAL_FRAG_RE.finditer(cleaned, open_idx, end_idx):
                emit(lm.start(), f"Forbidden :literal fragment in macro_rules! {m.group(1)} (use :tt)")

        for m in _TABLE_FAMILY_CALL_RE.finditer(cleaned):
            open_idx, open_ch = m.end() - 1, m.group(1)
            end_idx = scan_balanced(cleaned, open_idx, open_ch, _CLOSING_DELIM[open_ch])
            for cm in _CONCAT_MACRO_RE.finditer(cleaned, open_idx, end_idx):
                emit(cm.start(), "Forbidden concat! in define_library_table_family! invocation")


def _check_rule5_restrict_and_archived(root: Path, violations: list[Violation]) -> None:
    for path in iter_prod_rs_files(root, ("crates/shiro-sqlite-models/src",)):
        rel = _rel(root, path)
        cleaned = "\n".join(line for _, line in strip_rust_tests_and_comments(_read_text(path)))
        n = len(cleaned)
        for m in _RESTRICT_PARENT_STRUCT_RE.finditer(cleaned):
            struct_name = m.group(1)
            prefix_start = max(cleaned.rfind(";", 0, m.start()), cleaned.rfind("}", 0, m.start()), cleaned.rfind("{", 0, m.start())) + 1
            j, paren, bracket, body_end = m.end(), 0, 0, m.end()
            while j < n:
                lit_end = scan_rust_literal(cleaned, j)
                if lit_end is not None:
                    j = lit_end
                    continue
                ch = cleaned[j]
                if ch == "(":
                    paren += 1
                elif ch == ")":
                    paren = max(0, paren - 1)
                elif ch == "[":
                    bracket += 1
                elif ch == "]":
                    bracket = max(0, bracket - 1)
                elif paren == 0 and bracket == 0:
                    if ch == ";":
                        body_end = j + 1
                        break
                    if ch == "{":
                        body_end = scan_balanced(cleaned, j, "{", "}")
                        break
                j += 1
            for rm in _HAS_REL_ATTR_RE.finditer(cleaned, prefix_start, body_end):
                violations.append(
                    Violation("R5-RESTRICT-REL", rel, _line_of(cleaned, rm.start()), f"Forbidden #[has_many]/#[has_one] on {struct_name}")
                )

    for path in iter_controlled_files(root):
        rel = _rel(root, path)
        text = _read_text(path)
        sfx = path.suffix.lower()
        if sfx == ".rs":
            lines = strip_rust_tests_and_comments(text)
        elif sfx == ".sql":
            lines = strip_sql_comments(text)
        elif sfx == ".toml":
            lines = strip_toml_comments(text)
        else:
            lines = list(enumerate(text.replace("\r\n", "\n").splitlines(), start=1))
        for line_no, line in lines:
            if _ARCHIVED_ROOT_RE.search(line):
                violations.append(Violation("R5-ARCHIVED-ROOT", rel, line_no, "Forbidden archived_root_group_id identifier (VETO-6.5)"))


def _check_rule6_core_and_edges(root: Path, violations: list[Violation]) -> None:
    for rel_toml in ("crates/shiro-domain/Cargo.toml", "crates/shiro-sync-kernel/Cargo.toml"):
        path = root / rel_toml
        if path.is_file():
            deps, _ = _parse_cargo_toml(strip_toml_comments(_read_text(path)))
            for crate, line_no in deps:
                if crate in _FORBIDDEN_CORE_DEPS:
                    violations.append(Violation("R6-CORE-DEP", rel_toml, line_no, f"Forbidden dependency in pure core crate: {crate} (VETO-4.2)"))

    for subdir, rule_id, patterns in (
        ("crates/shiro-domain/src", "R6-DOMAIN-PURITY", _DOMAIN_FORBIDDEN),
        ("crates/shiro-sync-kernel/src", "R6-KERNEL-PURITY", _KERNEL_FORBIDDEN),
    ):
        for path in iter_prod_rs_files(root, (subdir,)):
            rel = _rel(root, path)
            cleaned = "\n".join(line for _, line in strip_rust_tests_and_comments(_read_text(path)))
            for pat, msg in patterns:
                for m in pat.finditer(cleaned):
                    violations.append(Violation(rule_id, rel, _line_of(cleaned, m.start()), msg))

    for rel_toml, forbidden in _LAYER_FORBIDDEN_EDGES:
        path = root / rel_toml
        if path.is_file():
            deps, _ = _parse_cargo_toml(strip_toml_comments(_read_text(path)))
            for crate, line_no in deps:
                if crate in forbidden:
                    violations.append(Violation("R6-LAYER-EDGE", rel_toml, line_no, f"Forbidden layer dependency edge: {crate} (§1.2)"))


def check_db_and_core_redlines(root: Path) -> list[Violation]:
    violations: list[Violation] = []
    _check_rule1_sql(root, violations)
    _check_rule2_toasty_escape(root, violations)
    _check_rule3_second_sqlite(root, violations)
    _check_rule4_table_macros(root, violations)
    _check_rule5_restrict_and_archived(root, violations)
    _check_rule6_core_and_edges(root, violations)
    return violations
