import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import fs from "node:fs"
import path from "node:path"
import test from "node:test"
import { REPO_ROOT } from "../lib/lock.mjs"

const CLEAN_SH = path.join(REPO_ROOT, "scripts/clean.sh")
const BUILD_COMMON_SH = path.join(REPO_ROOT, "scripts/lib/build-common.sh")

test("scripts/clean.sh --dry-run exits 0, emits [dry-run] lines, and removes nothing", () => {
  // Record existing top-level clean targets before running --dry-run so we can prove nothing was deleted.
  const preExisting = ["scripts/packaging/node_modules", "apps/client/ui/node_modules", "target", ".cache"]
    .filter((rel) => fs.existsSync(path.join(REPO_ROOT, rel)))

  const res = spawnSync("bash", [CLEAN_SH, "--dry-run"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  })

  assert.equal(res.status, 0, `stderr: ${res.stderr}`)
  assert.match(res.stdout, /\[dry-run\]/)
  assert.match(res.stdout, /Dry run complete/)

  const wouldRemoveLines = res.stdout
    .split(/\r?\n/)
    .filter((line) => line.includes("[dry-run] Would remove "))
  // At least scripts/packaging/node_modules exists while packaging tests are running.
  assert.ok(wouldRemoveLines.length >= 1, `expected at least 1 matched path in:\n${res.stdout}`)

  for (const line of wouldRemoveLines) {
    const match = /\[dry-run\] Would remove (.+)$/.exec(line)
    assert.ok(match, `unexpected dry-run remove line: ${line}`)
    const rel = match[1]
    assert.ok(rel.length > 0 && rel !== "." && rel !== "/", `unsafe rel path: ${rel}`)
    assert.equal(path.isAbsolute(rel), false, `expected repo-relative path, got: ${rel}`)
    const segments = rel.split(/[\\/]+/)
    assert.equal(segments.includes(".."), false, `path contains '..': ${rel}`)
    // Every path listed as "Would remove" must still exist on disk after --dry-run.
    assert.equal(
      fs.existsSync(path.join(REPO_ROOT, rel)),
      true,
      `--dry-run removed or listed non-existent path: ${rel}`
    )
  }

  for (const rel of preExisting) {
    assert.equal(fs.existsSync(path.join(REPO_ROOT, rel)), true, `${rel} disappeared during --dry-run`)
  }
})

test("scripts/clean.sh --help exits 0 and unknown options fail with Unknown option", () => {
  const helpRes = spawnSync("bash", [CLEAN_SH, "--help"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  })
  assert.equal(helpRes.status, 0)
  assert.match(helpRes.stdout, /Usage: scripts\/clean\.sh/)

  const badRes = spawnSync("bash", [CLEAN_SH, "--bogus"], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  })
  assert.notEqual(badRes.status, 0)
  assert.match(badRes.stderr, /Unknown option: --bogus/)
})

test("assert_safe_rel_path in scripts/lib/build-common.sh rejects unsafe paths and accepts safe relative paths", () => {
  const runGuard = (candidate) =>
    spawnSync(
      "bash",
      ["-c", 'source "$1" && assert_safe_rel_path "$2"', "bash", BUILD_COMMON_SH, candidate],
      { cwd: REPO_ROOT, encoding: "utf8" }
    )

  for (const unsafe of ["", "/", ".", "..", "/etc/passwd", "../outside", "a/../b", "target/..", "a\nb"]) {
    const res = runGuard(unsafe)
    assert.notEqual(res.status, 0, `expected '${JSON.stringify(unsafe)}' to be rejected`)
    assert.match(res.stderr, /Unsafe clean path/)
  }

  for (const safe of ["target", ".cache", "scripts/packaging/node_modules", "apps/client/src-tauri/staging"]) {
    const res = runGuard(safe)
    assert.equal(res.status, 0, `expected '${safe}' to pass, stderr: ${res.stderr}`)
  }
})

test("resolve_host_os in scripts/lib/build-common.sh does not map Darwin to a supported macos target", () => {
  const res = spawnSync(
    "bash",
    [
      "-c",
      'source "$1"; uname() { printf "Darwin\\n"; }; resolve_host_os',
      "bash",
      BUILD_COMMON_SH,
    ],
    { cwd: REPO_ROOT, encoding: "utf8" }
  )
  assert.equal(res.status, 0)
  assert.notEqual(res.stdout.trim(), "macos")
  assert.equal(res.stdout.trim(), "darwin")
})
