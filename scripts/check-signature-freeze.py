#!/usr/bin/env python3
from __future__ import annotations

import argparse, difflib, hashlib, json, os, re, sys
from pathlib import Path
from typing import Iterator

_SCRIPTS_DIR = str(Path(__file__).resolve().parent)
if _SCRIPTS_DIR not in sys.path:
    sys.path.insert(0, _SCRIPTS_DIR)

from arch_redlines import SKIP_DIRS, scan_balanced, scan_rust_literal, strip_rust_tests_and_comments  # noqa: E402

TS_CONTRACT_FILES: tuple[str, ...] = tuple(f"apps/client/ui/packages/shared/src/{r}" for r in ("lib/types.ts", "lib/group-tree.ts", "lib/tag-value-patterns.ts", "lib/book-search.ts", "api/library.ts", "api/tauri-bridge.ts", "api/reader-bridge.ts", "region/types.ts", "region/index.ts"))

_PUB_RE = re.compile(r"^pub(?!\s*\()\s+")
_PRIV_VIS_RE = re.compile(r"^pub\s*\([^)]*\)\s+")
_RUST_FN_RE = re.compile(r"^(?:default\s+)?(?:const\s+)?(?:async\s+)?(?:unsafe\s+)?(?:extern(?:\s+\"[^\"]*\")?\s+)?fn\b")
_RUST_PRIV_TYPE_RE = re.compile(r"^(?:unsafe\s+)?(?:struct|enum|type|trait)\s+([A-Za-z_]\w*)")
_RUST_SEMI_RE = re.compile(r"^(?:pub(?:\s*\([^)]*\))?\s+)?(?:use|type|static|const\s+(?!(?:unsafe|extern|fn)\b))\b")
_RUST_EXTERN_BLK_RE = re.compile(r"^(?:unsafe\s+)?extern(?:\s+\"[^\"]*\")?\s*\{")
_RUST_IMPL_RE = re.compile(r"^(?:unsafe\s+)?impl(?:\s*<|\s+)")
_TS_CONST_LET_RE = re.compile(r"^export\s+(?:declare\s+)?(const|let)\b")
_TS_STR_RE = re.compile(r"'(?:\\[\s\S]|[^'\\])*'|\"(?:\\[\s\S]|[^\"\\])*\"")
_TS_REGEX_RE = re.compile(r"/(?:\\[^\n]|\[(?:\\[^\n]|[^\]\\\n])*\]|[^/\\[\n])*/[A-Za-z]*")
_TS_TOK_RE = re.compile(r"(?P<ident>[A-Za-z_$][\w$]*)|(?P<num>\d[\w]*(?:\.\d[\w]*)?(?:[eE][+-]?\d+)?)|(?P<punct>===|!==|>>>|\.\.\.|&&=|\|\|=|\?\?=|<<=|>>=|\*\*=|=>|->|<=|>=|<<|>>|==|!=|&&|\|\||\?\?|\+\+|--|\*\*|\?\.|[+\-*/%&|^]=|.)")
_TS_REGEX_KW = frozenset("return case throw typeof void delete await yield in instanceof of new else do export default".split())
_TS_END_CONT = frozenset("= | & : ? , . => extends implements + - * / % || && ?? as satisfies in of typeof keyof readonly infer export default declare async abstract".split())
_TS_START_CONT = frozenset("| & = : ? extends implements . , ?. as satisfies".split())
_TS_RBRACE_CONT = frozenset("; , = | & [ from as satisfies extends".split())
_Tok = tuple[str, str, int, int]
_norm = lambda s: " ".join(s.split())
_ts_angle = lambda t, a: a + 1 if t == "<" else (max(0, a - (3 if t == ">>>" else 2 if t == ">>" else 1)) if t in (">", ">>", ">>>") and (t == ">" or a > 0) else a)

def _strip_rust_attrs(code: str) -> str:
    out, i, n = [], 0, len(code)
    while i < n:
        if (lit := scan_rust_literal(code, i)) is not None: out.append(code[i:lit]); i = lit
        elif code[i] == "#" and (m := re.match(r"#!?\s*\[", code[i:])): i = scan_balanced(code, i + m.end() - 1, "[", "]"); out.append(" ")
        else: out.append(code[i]); i += 1
    return "".join(out)

def _iter_rust_top(src: str, start: int = 0, *, track_a: bool = True) -> Iterator[tuple[int, str, int]]:
    p = b = a = 0; i, n = start, len(src)
    while i < n:
        if (lit := scan_rust_literal(src, i)) is not None: i = lit; continue
        ch, two = src[i], src[i : i + 2]
        if ch in "()[]": p += (ch == "(") - (ch == ")" and p > 0); b += (ch == "[") - (ch == "]" and b > 0); i += 1
        elif ch == "{":
            if p == b == 0: yield i, "{", a
            i = scan_balanced(src, i, "{", "}")
        elif p == b == 0:
            if track_a and two in ("->", "=>", "<=", ">=", "<<"): i += 2; continue
            if track_a and two == ">>":
                if a > 0: a = max(0, a - 2); yield i + 1, ">", a
                i += 2; continue
            if track_a and ch in "<>": a = a + 1 if ch == "<" else max(0, a - 1)
            yield i, ch, a; i += 1
        else: i += 1

def _split_rust_items(src: str) -> list[str]:
    items, i, n = [], 0, len(src)
    while i < n:
        while i < n and (src[i].isspace() or src[i] == ";"): i += 1
        if i >= n: break
        start, semi_only, end = i, bool(_RUST_SEMI_RE.match(src[i : i + 80])), n
        for pos, ch, a in _iter_rust_top(src, start, track_a=not semi_only):
            if ch == "{" and not semi_only and a == 0: end = scan_balanced(src, pos, "{", "}"); break
            if ch == ";" and (semi_only or a == 0): end = pos + 1; break
        if chunk := src[start:end].strip(): items.append(chunk)
        i = max(end, start + 1)
    return items

def _rust_head_body(item: str) -> tuple[str, str | None]:
    return next(((_norm(item[:i]), item[i + 1 : scan_balanced(item, i, "{", "}") - 1]) for i, ch, a in _iter_rust_top(item) if ch == "{" and a == 0), (_norm(item.rstrip(";")), None))

def _split_rust_commas(body: str) -> list[str]:
    cuts = [i for i, ch, a in _iter_rust_top(body) if ch == "," and a == 0]
    return [seg for s, e in zip([0, *(c + 1 for c in cuts)], [*cuts, len(body)]) if (seg := _norm(body[s:e]))]

def _rust_primary_ident(expr: str) -> str:
    s = re.sub(r"^(?:!\s*|&\s*(?:'[A-Za-z_]\w*\s+)?(?:mut\s+)?|\*\s*(?:const|mut)\s+)+", "", expr.strip())
    return (re.findall(r"[A-Za-z_]\w*", s[: next((i for i, c in enumerate(s) if c in "<([{"), len(s))]) or [""])[-1]

def _parse_rust_impl(header: str) -> tuple[str | None, str]:
    rest = re.sub(r"^(?:unsafe\s+)?impl\b", "", header, count=1).lstrip()
    if rest.startswith("<"):
        rest = next((rest[i + 1 :].lstrip() for i, ch, a in _iter_rust_top(rest) if ch == ">" and a == 0), rest)
    n, for_pos, where_pos, is_id = len(rest), None, len(rest), lambda c: c.isalnum() or c == "_"
    for i, ch, a in _iter_rust_top(rest):
        if a == 0 and (ch.isalpha() or ch == "_") and (i == 0 or not is_id(rest[i - 1])):
            if rest[i : i + 5] == "where" and (i + 5 == n or not is_id(rest[i + 5])): where_pos = i; break
            if rest[i : i + 3] == "for" and (i + 3 == n or not is_id(rest[i + 3])) and rest[i + 3 :].lstrip()[:1] != "<" and rest[:i].strip():
                for_pos = i; break
    if for_pos is None: return None, rest[:where_pos].strip()
    after = rest[for_pos + 3 :]
    return rest[:for_pos].strip(), (after[: m.start()] if (m := re.search(r"\bwhere\b", after)) else after).strip()

def _extract_rust_scope(src: str, prefix: str = "") -> list[str]:
    items = _split_rust_items(src)
    priv = {m.group(1) for it in items if not _PUB_RE.match(it) and (m := _RUST_PRIV_TYPE_RE.match(_PRIV_VIS_RE.sub("", it, count=1)))}
    sigs: list[str] = []
    for item in items:
        if _RUST_IMPL_RE.match(item):
            head, body = _rust_head_body(item)
            if body is None: continue
            trait_p, target_t = _parse_rust_impl(head)
            if _rust_primary_ident(target_t) in priv or (trait_p is not None and _rust_primary_ident(trait_p) in priv): continue
            if trait_p is not None:
                sigs.append(f"{prefix}{head}")
                sigs.extend(f"{prefix}{head} :: {_norm(m.rstrip(';'))}" for m in _split_rust_items(body) if re.match(r"^(?:type|const)\s+(?!(?:unsafe|extern|fn)\b)", m))
            else:
                for m in _split_rust_items(body):
                    if _PUB_RE.match(m):
                        ap = _PUB_RE.sub("", m, count=1)
                        if _RUST_FN_RE.match(ap): sigs.append(f"{prefix}{head} :: {_rust_head_body(m)[0]}")
                        elif re.match(r"^(?:const|type)\b", ap): sigs.append(f"{prefix}{head} :: {_norm(m.rstrip(';'))}")
        elif _RUST_EXTERN_BLK_RE.match(item):
            head, body = _rust_head_body(item)
            sigs.extend(f"{prefix}{head} :: {_rust_head_body(m)[0]}" for m in _split_rust_items(body or "") if _PUB_RE.match(m))
        elif _PUB_RE.match(item):
            ap, (head, body) = _PUB_RE.sub("", item, count=1), _rust_head_body(item)
            if _RUST_FN_RE.match(ap): sigs.append(f"{prefix}{head}")
            elif re.match(r"^struct\b", ap):
                if body is not None:
                    flds = [f for f in _split_rust_commas(body) if _PUB_RE.match(f)]
                    sigs.append(f"{prefix}{head} {{ {', '.join(flds)} }}" if flds else f"{prefix}{head} {{}}")
                elif "(" in head and "where" not in head[: head.index("(")].split():
                    pi = head.index("("); pe = scan_balanced(head, pi, "(", ")")
                    flds = [f"{k}: {f}" for k, f in enumerate(_split_rust_commas(head[pi + 1 : pe - 1])) if _PUB_RE.match(f)]
                    sigs.append(f"{prefix}{head[:pi].strip()}({', '.join(flds)})" + (f" {head[pe:].strip()}" if head[pe:].strip() else ""))
                else: sigs.append(f"{prefix}{head}")
            elif re.match(r"^enum\b", ap): sigs.append(f"{prefix}{head} {{ {', '.join(_split_rust_commas(body or ''))} }}")
            elif re.match(r"^(?:unsafe\s+)?trait\b", ap):
                sigs.append(f"{prefix}{head}")
                sigs.extend(f"{prefix}{head} :: {_rust_head_body(m)[0] if _RUST_FN_RE.match(m) else _norm(m.rstrip(';'))}" for m in _split_rust_items(body or ""))
            elif mm := re.match(r"^mod\s+([A-Za-z_]\w*)", ap):
                sigs.append(f"{prefix}{head}")
                if body is not None: sigs.extend(_extract_rust_scope(body, f"{prefix}mod {mm.group(1)} :: "))
            elif re.match(r"^(?:type|const|static|use)\b", ap): sigs.append(f"{prefix}{_norm(item.rstrip(';'))}")
    return sigs

def extract_rust_public_signatures(source: str) -> list[str]:
    return _extract_rust_scope(_strip_rust_attrs("\n".join(line for _, line in strip_rust_tests_and_comments(source))))

def _lex_ts(src: str, i: int, stop_rbrace: bool) -> tuple[str, list[_Tok], int]:
    n, clean, clen, toks, pk, pt, pcond, lcond, bdepth = len(src), [], 0, [], "", "", [], False, 0
    def push(kind: str, txt: str, cond: bool = False) -> None:
        nonlocal clen, pk, pt, lcond
        st = clen; clean.append(txt); clen += len(txt); toks.append((kind, txt, st, clen))
        if kind != "nl": pk, pt, lcond = kind, txt, cond
    while i < n:
        ch, two = src[i], src[i : i + 2]
        if ch == "\n": push("nl", "\n"); i += 1
        elif ch.isspace(): clean.append(ch); clen += 1; i += 1
        elif two == "//": j = src.find("\n", i + 2); i = n if j == -1 else j
        elif two == "/*":
            j = src.find("*/", i + 2); seg, i = (src[i:], n) if j == -1 else (src[i : j + 2], j + 2)
            if "\n" in seg: push("nl", "\n")
            else: clean.append(" "); clen += 1
        elif ch in ("'", '"') and (ms := _TS_STR_RE.match(src, i)): push("str", ms.group(0)); i = ms.end()
        elif ch == "`":
            j, parts = i + 1, ["`"]
            while j < n:
                if src[j] == "\\": parts.append(src[j : j + 2]); j += 2
                elif src[j] == "`": parts.append("`"); j += 1; break
                elif src[j : j + 2] == "${": inner, _, j = _lex_ts(src, j + 2, True); parts.append("${" + inner + "}")
                else: parts.append(src[j]); j += 1
            push("tmpl", "".join(parts)); i = j
        elif ch == "/" and (not pk or (pk == "ident" and pt in _TS_REGEX_KW) or (pk == "punct" and (pt not in (")", "]", "++", "--") or lcond))) and (mr := _TS_REGEX_RE.match(src, i)):
            push("regex", mr.group(0)); i = mr.end()
        elif ch == "}" and stop_rbrace and bdepth == 0: return "".join(clean), toks, i + 1
        else:
            m = _TS_TOK_RE.match(src, i); assert m is not None
            kind, txt = m.lastgroup or "punct", m.group(0)
            bdepth += (txt == "{") - (txt == "}" and bdepth > 0)
            if txt == "(": pcond.append(pk == "ident" and pt in ("if", "while", "for", "with"))
            push(kind, txt, pcond.pop() if txt == ")" and pcond else False); i = m.end()
    return "".join(clean), toks, i

def _ts_kind(stmt: list[_Tok]) -> str:
    ws = [t for k, t, _, _ in stmt[:5] if k == "ident"]
    idx = 1 if ws and ws[0] == "export" else 0
    while idx < len(ws) and ws[idx] in ("declare", "abstract", "async", "default"): idx += 1
    kw = ws[idx] if idx < len(ws) else ""
    return "enum" if kw == "const" and idx + 1 < len(ws) and ws[idx + 1] == "enum" else kw

def _split_ts_stmts(toks: list[_Tok]) -> list[tuple[list[_Tok], list[_Tok]]]:
    stmts, cur, raw, p, b, br, a, seen_eq, n = [], [], [], 0, 0, 0, 0, False, len(toks)
    nxt_nn = lambda pos: next((toks[k] for k in range(pos, n) if toks[k][0] != "nl"), None)
    def flush() -> None:
        nonlocal cur, raw, a, seen_eq
        if cur: stmts.append((cur, raw)); cur, raw = [], []
        a, seen_eq = 0, False
    for idx, tok in enumerate(toks):
        k, t, _, _ = tok
        if k == "nl":
            if cur: raw.append(tok)
            if cur and p == b == br == a == 0:
                nxt, kw = nxt_nn(idx + 1), _ts_kind(cur)
                if cur[-1][1] not in _TS_END_CONT and (nxt is None or nxt[1] not in _TS_START_CONT) and not (nxt and (nxt[1] == ";" or (nxt[1] == "{" and kw in ("function", "interface", "class", "enum")))): flush()
            continue
        cur.append(tok); raw.append(tok); kw, top = _ts_kind(cur), (p == b == br == 0)
        if k == "punct":
            if t in "()[]{}":
                p += (t == "(") - (t == ")" and p > 0); br += (t == "[") - (t == "]" and br > 0); b += (t == "{") - (t == "}" and b > 0)
                if t == "}" and p == b == br == a == 0 and not ((nxt := nxt_nn(idx + 1)) and (nxt[1] in _TS_RBRACE_CONT or (kw == "function" and nxt[1] == "{"))): flush()
            elif t == ";" and p == b == br == a == 0: flush()
            elif t == "=" and top and a == 0 and kw in ("const", "let"): seen_eq = True
            elif top and (kw in ("type", "function", "class", "interface", "enum") or (kw in ("const", "let") and not seen_eq)): a = _ts_angle(t, a)
    flush()
    return stmts

def _strip_ts_body(stmt: list[_Tok]) -> list[_Tok]:
    if not stmt or stmt[-1][1] != "}": return stmt
    d = 0
    for i in range(len(stmt) - 1, -1, -1):
        d += (stmt[i][1] == "}") - (stmt[i][1] == "{")
        if d == 0: return stmt if i > 0 and stmt[i - 1][1] in (":", "|", "&", "=>", "?") else stmt[:i]
    return stmt

def extract_ts_public_signatures(source: str) -> list[str]:
    clean, toks, _ = _lex_ts(source.replace("\r\n", "\n"), 0, False)
    sl, sigs = (lambda ts: _norm(clean[ts[0][2] : ts[-1][3]]) if ts else ""), []
    for stmt, raw in _split_ts_stmts(toks):
        while stmt and stmt[-1][1] == ";": stmt = stmt[:-1]
        if not stmt or stmt[0][1] != "export": continue
        kw, is_decl = _ts_kind(stmt), "declare" in [t for k, t, _, _ in stmt[:4] if k == "ident"]
        if kw == "function": sigs.append(sl(stmt if is_decl else _strip_ts_body(stmt)))
        elif kw == "class" and not is_decl and stmt[-1][1] == "}":
            bi, ri = next(i for i, t in enumerate(raw) if t[1] == "{"), next(i for i in range(len(raw) - 1, -1, -1) if raw[i][1] == "}")
            head = sl([t for t in raw[:bi] if t[0] != "nl"]); sigs.append(head)
            for m, _ in _split_ts_stmts(raw[bi + 1 : ri]):
                while m and m[-1][1] == ";": m = m[:-1]
                if m and m[0][1] not in ("private", "#"): sigs.append(f"{head} :: {sl(_strip_ts_body(m))}")
        elif _TS_CONST_LET_RE.match(sl(stmt[:3])) and kw in ("const", "let"):
            p = b = br = a = 0; eq_idx, has_colon = -1, False
            for i, (k, t, _, _) in enumerate(stmt):
                if k == "punct":
                    if t in "()[]{}": p += (t == "(") - (t == ")" and p > 0); br += (t == "[") - (t == "]" and br > 0); b += (t == "{") - (t == "}" and b > 0)
                    elif p == b == br == 0:
                        a = _ts_angle(t, a); has_colon = has_colon or (a == 0 and t == ":")
                        if a == 0 and t == "=": eq_idx = i; break
            is_rt = eq_idx != -1 and any((k == "punct" and t in ("=>", "(")) or (k == "ident" and t in ("function", "new", "class")) or (k == "tmpl" and "${" in t) for k, t, _, _ in stmt[eq_idx + 1 :])
            sigs.append(sl(stmt[:eq_idx] if eq_idx != -1 and (has_colon or is_rt) else stmt))
        else: sigs.append(sl(stmt))
    return sigs

def build_freeze_manifest(root: Path) -> dict[str, object]:
    root, fmap = root.resolve(), {}
    bases = ([e / "src" for e in sorted((root / "crates").iterdir()) if e.is_dir() and (e / "src").is_dir()] if (root / "crates").is_dir() else []) + [root / r for r in ("apps/client/src-tauri/src", "apps/server/src") if (root / r).is_dir()]
    rs_files = sorted([Path(c) / f for b in bases for c, ds, fs in os.walk(b) if not ds.__setitem__(slice(None), sorted(d for d in ds if d not in SKIP_DIRS)) for f in sorted(fs) if f.endswith(".rs")], key=lambda p: p.relative_to(root).as_posix())
    for p in rs_files:
        if sigs := extract_rust_public_signatures(p.read_text(encoding="utf-8")):
            fmap[p.relative_to(root).as_posix()] = {"sha256": hashlib.sha256("\n".join(sigs).encode()).hexdigest(), "signatures": sigs}
    for rel in TS_CONTRACT_FILES:
        if (p := root / rel).is_file():
            sigs = extract_ts_public_signatures(p.read_text(encoding="utf-8"))
            fmap[rel] = {"sha256": hashlib.sha256("\n".join(sigs).encode()).hexdigest(), "signatures": sigs}
    ordered = {k: fmap[k] for k in sorted(fmap)}
    return {"schema_version": 1, "global_sha256": hashlib.sha256(json.dumps(ordered, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()).hexdigest(), "files": ordered}

def verify_freeze_manifest(root: Path, baseline_path: Path) -> tuple[bool, list[str]]:
    if not baseline_path.is_file(): return False, [f"Baseline file not found: {baseline_path}"]
    exp, act, diffs = json.loads(baseline_path.read_text(encoding="utf-8")), build_freeze_manifest(root), []
    ef, af = exp.get("files", {}), act["files"]
    for rel in sorted(set(ef) | set(af)):
        es, acs = (ef[rel]["signatures"] if rel in ef else None), (af[rel]["signatures"] if rel in af else None)
        if es != acs:
            ud = list(difflib.unified_diff(es or [], acs or [], fromfile=f"baseline/{rel}", tofile=f"current/{rel}", lineterm=""))
            diffs.extend(ud or [f"--- baseline/{rel}", f"+++ current/{rel}", "@@ file presence changed @@"])
    if not diffs and (exp.get("schema_version") != act["schema_version"] or exp.get("global_sha256") != act["global_sha256"]):
        diffs.append("Baseline metadata mismatch (schema_version or global_sha256).")
    return not diffs, diffs

def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="ShiroReader L0-L6 Rust and shared TS public signature freeze checker.")
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--generate", action="store_true"); mode.add_argument("--verify", action="store_true")
    ap.add_argument("--root", type=Path, default=Path(__file__).resolve().parent.parent)
    ap.add_argument("--baseline", type=Path, default=None)
    args = ap.parse_args(argv)
    root, baseline = args.root.resolve(), (args.baseline if args.baseline is not None else args.root.resolve() / "scripts/signature-freeze-baseline.json")
    if args.generate:
        m = build_freeze_manifest(root); baseline.parent.mkdir(parents=True, exist_ok=True)
        baseline.write_text(json.dumps(m, indent=2, sort_keys=True, ensure_ascii=False) + "\n", encoding="utf-8", newline="\n")
        print(f"[OK] Generated signature freeze baseline: {baseline} ({len(m['files'])} files)"); return 0
    ok, diffs = verify_freeze_manifest(root, baseline)
    if ok: print(f"[OK] Signature freeze check PASSED against {baseline}"); return 0
    print("\n".join(diffs), file=sys.stderr); print(f"[FAIL] Signature freeze check FAILED ({len(diffs)} diff line(s)).", file=sys.stderr); return 1

if __name__ == "__main__":
    raise SystemExit(main())
