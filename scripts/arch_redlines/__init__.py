from __future__ import annotations

from dataclasses import dataclass
import os
from pathlib import Path
import re

ALLOWED_ROOT_FILES: tuple[str, ...] = ("Cargo.toml", "clippy.toml")
ALLOWED_ROOT_DIRS: tuple[str, ...] = ("crates", "apps")
SKIP_DIRS: frozenset[str] = frozenset({
    ".git",
    ".cache",
    "target",
    "node_modules",
    "dist",
    "gen",
    "staging",
    "plan",
    "docs",
    "scripts",
    ".vite",
})
RUST_NON_PROD_DIRS: frozenset[str] = frozenset({"tests", "benches"})
DEFAULT_CONTROLLED_SUFFIXES: frozenset[str] = frozenset({
    ".rs",
    ".sql",
    ".toml",
    ".ts",
    ".tsx",
    ".js",
    ".jsx",
})

_CFG_PREFIX_RE = re.compile(r"^(?:(?:core|std)\s*::\s*)?cfg\s*\(")
_ALL_PREFIX_RE = re.compile(r"^all\s*\(")


@dataclass(frozen=True)
class Violation:
    rule_id: str
    path: str
    line: int
    message: str


def _is_ident_char(ch: str) -> bool:
    return ch.isalnum() or ch == "_"


def _mask_preserving_newlines(segment: str) -> str:
    return "".join("\n" if ch == "\n" else " " for ch in segment)


def scan_rust_literal(src: str, i: int) -> int | None:
    n = len(src)
    prev_ident = i > 0 and _is_ident_char(src[i - 1])
    if not prev_ident:
        prefix_len = (
            2 if src[i : i + 2] in ("br", "cr") else (1 if src[i] == "r" else 0)
        )
        if prefix_len:
            j = i + prefix_len
            while j < n and src[j] == "#":
                j += 1
            if j < n and src[j] == '"':
                end_marker = '"' + "#" * (j - (i + prefix_len))
                end_pos = src.find(end_marker, j + 1)
                return n if end_pos == -1 else end_pos + len(end_marker)

    str_start = (
        i + 1
        if src[i] == '"'
        else (i + 2 if (not prev_ident and src[i : i + 2] in ('b"', 'c"')) else -1)
    )
    if str_start != -1:
        j = str_start
        while j < n:
            if src[j] == "\\":
                j += 2
            elif src[j] == '"':
                return j + 1
            else:
                j += 1
        return n

    if not prev_ident and src[i : i + 2] == "b'":
        j = i + 2
        while j < n:
            if src[j] == "\\":
                j += 2
            elif src[j] == "'":
                return j + 1
            else:
                j += 1
        return n

    if src[i] == "'":
        if i + 1 < n and src[i + 1] == "\\":
            j = min(i + 3, n)
            while j < n and src[j] != "'" and src[j] != "\n":
                j += 1
            if j < n and src[j] == "'":
                return j + 1
        elif i + 2 < n and src[i + 1] not in ("'", "\\", "\n") and src[i + 2] == "'":
            return i + 3
    return None


def scan_balanced(src: str, start: int, open_ch: str, close_ch: str) -> int:
    depth, j, n = 0, start, len(src)
    while j < n:
        lit_end = scan_rust_literal(src, j)
        if lit_end is not None:
            j = lit_end
            continue
        ch = src[j]
        if ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return j + 1
        j += 1
    return n


def _strip_rust_comments(src: str) -> str:
    out: list[str] = []
    i, n = 0, len(src)
    while i < n:
        lit_end = scan_rust_literal(src, i)
        if lit_end is not None:
            out.append(src[i:lit_end])
            i = lit_end
        elif src[i : i + 2] == "//":
            nl = src.find("\n", i + 2)
            end = n if nl == -1 else nl
            out.append(" " * (end - i))
            i = end
        elif src[i : i + 2] == "/*":
            depth, j = 1, i + 2
            while j < n and depth > 0:
                if src[j : j + 2] == "/*":
                    depth += 1
                    j += 2
                elif src[j : j + 2] == "*/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            out.append(_mask_preserving_newlines(src[i:j]))
            i = j
        else:
            out.append(src[i])
            i += 1
    return "".join(out)


def _unwrap_call(expr: str, prefix_re: re.Pattern[str]) -> str | None:
    s = expr.strip()
    m = prefix_re.match(s)
    if not m:
        return None
    open_idx = m.end() - 1
    if scan_balanced(s, open_idx, "(", ")") != len(s):
        return None
    return s[open_idx + 1 : -1]


def _split_top_level_commas(expr: str) -> list[str]:
    parts: list[str] = []
    depth, start, i, n = 0, 0, 0, len(expr)
    while i < n:
        lit_end = scan_rust_literal(expr, i)
        if lit_end is not None:
            i = lit_end
            continue
        ch = expr[i]
        if ch in "([{":
            depth += 1
        elif ch in ")]}":
            depth = max(0, depth - 1)
        elif ch == "," and depth == 0:
            parts.append(expr[start:i].strip())
            start = i + 1
        i += 1
    tail = expr[start:].strip()
    if tail:
        parts.append(tail)
    return parts


def _is_pure_test_cfg(expr: str) -> bool:
    s = expr.strip()
    if s == "test":
        return True
    inner = _unwrap_call(s, _ALL_PREFIX_RE)
    if inner is None:
        return False
    return any(_is_pure_test_cfg(arg) for arg in _split_top_level_commas(inner) if arg)


def _try_outer_attr(code: str, hash_idx: int) -> tuple[int, int] | None:
    j, n = hash_idx + 1, len(code)
    while j < n and code[j].isspace():
        j += 1
    if j < n and code[j] == "[":
        return j, scan_balanced(code, j, "[", "]")
    return None


def strip_rust_tests_and_comments(source: str) -> list[tuple[int, str]]:
    code = _strip_rust_comments(source.replace("\r\n", "\n"))
    out: list[str] = []
    i, n = 0, len(code)
    while i < n:
        lit_end = scan_rust_literal(code, i)
        if lit_end is not None:
            out.append(code[i:lit_end])
            i = lit_end
            continue
        if code[i] == "#":
            attr = _try_outer_attr(code, i)
            if attr is not None:
                open_b, close_b = attr
                body = (
                    code[open_b + 1 : close_b - 1]
                    if close_b > open_b + 1 and code[close_b - 1] == "]"
                    else ""
                )
                cfg_inner = _unwrap_call(body, _CFG_PREFIX_RE)
                if cfg_inner is not None and _is_pure_test_cfg(cfg_inner):
                    j = close_b
                    while j < n:
                        while j < n and code[j].isspace():
                            j += 1
                        if j < n and code[j] == "#":
                            nxt = _try_outer_attr(code, j)
                            if nxt is not None:
                                j = nxt[1]
                                continue
                        break
                    paren = bracket = 0
                    while j < n:
                        inner_lit = scan_rust_literal(code, j)
                        if inner_lit is not None:
                            j = inner_lit
                            continue
                        ch = code[j]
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
                                j += 1
                                break
                            if ch == "{":
                                j = scan_balanced(code, j, "{", "}")
                                break
                            if ch == "}":
                                break
                        j += 1
                    out.append(_mask_preserving_newlines(code[i:j]))
                    i = j
                    continue
        out.append(code[i])
        i += 1
    return [(idx, line) for idx, line in enumerate("".join(out).splitlines(), start=1)]


def strip_sql_comments(source: str) -> list[tuple[int, str]]:
    src = source.replace("\r\n", "\n")
    out: list[str] = []
    i, n = 0, len(src)
    while i < n:
        ch = src[i]
        if ch in ("'", '"'):
            j = i + 1
            while j < n:
                if src[j] == ch:
                    if j + 1 < n and src[j + 1] == ch:
                        j += 2
                        continue
                    j += 1
                    break
                j += 1
            out.append(src[i:j])
            i = j
        elif src[i : i + 2] == "--":
            nl = src.find("\n", i + 2)
            end = n if nl == -1 else nl
            out.append(" " * (end - i))
            i = end
        elif src[i : i + 2] == "/*":
            end_pos = src.find("*/", i + 2)
            j = n if end_pos == -1 else end_pos + 2
            out.append(_mask_preserving_newlines(src[i:j]))
            i = j
        else:
            out.append(ch)
            i += 1
    return [(idx, line) for idx, line in enumerate("".join(out).splitlines(), start=1)]


def strip_toml_comments(source: str) -> list[tuple[int, str]]:
    src = source.replace("\r\n", "\n")
    out: list[str] = []
    i, n = 0, len(src)
    while i < n:
        if src[i : i + 3] in ('"""', "'''"):
            quote = src[i : i + 3]
            qch = quote[0]
            j = i + 3
            while j < n:
                if qch == '"' and src[j] == "\\":
                    j += 2
                    continue
                if src[j : j + 3] == quote:
                    j += 3
                    extra = 0
                    while j < n and src[j] == qch and extra < 2:
                        j += 1
                        extra += 1
                    break
                j += 1
            out.append(src[i:j])
            i = j
        elif src[i] == '"':
            j = i + 1
            while j < n and src[j] != "\n":
                if src[j] == "\\":
                    j += 2
                    continue
                if src[j] == '"':
                    j += 1
                    break
                j += 1
            out.append(src[i:j])
            i = j
        elif src[i] == "'":
            j = i + 1
            while j < n and src[j] != "\n":
                if src[j] == "'":
                    j += 1
                    break
                j += 1
            out.append(src[i:j])
            i = j
        elif src[i] == "#":
            nl = src.find("\n", i + 1)
            end = n if nl == -1 else nl
            out.append(" " * (end - i))
            i = end
        else:
            out.append(src[i])
            i += 1
    return [(idx, line) for idx, line in enumerate("".join(out).splitlines(), start=1)]


def _walk_dir(base: Path, skip_dirs: frozenset[str]) -> list[Path]:
    if not base.is_dir():
        return []
    files: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(base):
        dirnames[:] = sorted(d for d in dirnames if d not in skip_dirs)
        cur = Path(dirpath)
        for name in sorted(filenames):
            files.append(cur / name)
    return files


def iter_prod_rs_files(
    root: Path,
    subdirs: tuple[str, ...] = ALLOWED_ROOT_DIRS,
) -> list[Path]:
    skip = SKIP_DIRS | RUST_NON_PROD_DIRS
    found: dict[str, Path] = {}
    for sub in subdirs:
        rel_parts = Path(sub).parts
        if not rel_parts or rel_parts[0] not in ALLOWED_ROOT_DIRS or ".." in rel_parts:
            continue
        if any(part in skip for part in rel_parts):
            continue
        for p in _walk_dir(root / sub, skip):
            if p.suffix == ".rs":
                found[p.relative_to(root).as_posix()] = p
    return [found[k] for k in sorted(found)]


def iter_cargo_tomls(root: Path) -> list[Path]:
    found: dict[str, Path] = {}
    root_toml = root / "Cargo.toml"
    if root_toml.is_file():
        found["Cargo.toml"] = root_toml
    for d in ALLOWED_ROOT_DIRS:
        for p in _walk_dir(root / d, SKIP_DIRS):
            if p.name == "Cargo.toml":
                found[p.relative_to(root).as_posix()] = p
    return [found[k] for k in sorted(found)]


def iter_controlled_files(
    root: Path,
    suffixes: frozenset[str] = DEFAULT_CONTROLLED_SUFFIXES,
) -> list[Path]:
    found: dict[str, Path] = {}
    for name in ALLOWED_ROOT_FILES:
        p = root / name
        if p.is_file() and p.suffix.lower() in suffixes:
            found[name] = p
    for d in ALLOWED_ROOT_DIRS:
        for p in _walk_dir(root / d, SKIP_DIRS):
            sfx = p.suffix.lower()
            if sfx not in suffixes:
                continue
            rel = p.relative_to(root)
            if sfx == ".rs" and any(
                part in RUST_NON_PROD_DIRS for part in rel.parts[:-1]
            ):
                continue
            found[rel.as_posix()] = p
    return [found[k] for k in sorted(found)]
