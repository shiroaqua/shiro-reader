import assert from "node:assert/strict"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import process from "node:process"
import test from "node:test"
import zlib from "node:zlib"
import * as tar from "tar"
import { PackagingError } from "../lib/cli.mjs"
import { TAURI_DIR } from "../lib/lock.mjs"
import { cmdPrepare, inspectArchiveSafety, swapDirectoryAtomic } from "../lib/prepare.mjs"

const isPkgErr = (re) => (err) => err instanceof PackagingError && re.test(err.message)

let tmpDir
test.before(() => {
  tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "shiro-prepare-unit-"))
})
test.after(() => {
  fs.rmSync(tmpDir, { recursive: true, force: true })
})

let counter = 0
function freshDir(label) {
  counter += 1
  const dir = path.join(tmpDir, `${label}-${counter}`)
  fs.mkdirSync(dir, { recursive: true })
  return dir
}

/** Hand-crafts one 512-byte ustar header block (plus padded body) for `name`. */
function ustarEntry(name, { type = "0", body = Buffer.alloc(0), linkname = "" } = {}) {
  const header = Buffer.alloc(512, 0)
  header.write(name, 0, 100, "utf8")
  header.write("0000644\0", 100, "ascii")
  header.write("0000000\0", 108, "ascii")
  header.write("0000000\0", 116, "ascii")
  header.write(body.length.toString(8).padStart(11, "0") + "\0", 124, "ascii")
  header.write("00000000000\0", 136, "ascii")
  header.write(" ".repeat(8), 148, "ascii")
  header.write(type, 156, "ascii")
  header.write(linkname, 157, 100, "utf8")
  header.write("ustar\0", 257, "ascii")
  header.write("00", 263, "ascii")
  let sum = 0
  for (const b of header) sum += b
  header.write(sum.toString(8).padStart(6, "0") + "\0 ", 148, "ascii")
  const pad = (512 - (body.length % 512)) % 512
  return Buffer.concat([header, body, Buffer.alloc(pad)])
}

function writeTgz(entries) {
  counter += 1
  const p = path.join(tmpDir, `archive-${counter}.tgz`)
  const raw = Buffer.concat([...entries, Buffer.alloc(1024)])
  fs.writeFileSync(p, zlib.gzipSync(raw))
  return p
}

test("inspectArchiveSafety lists regular files and directories of a safe archive", async () => {
  const archive = writeTgz([
    ustarEntry("lib/", { type: "5" }),
    ustarEntry("lib/libpdfium.so", { body: Buffer.from("ELF") }),
    ustarEntry("LICENSE", { body: Buffer.from("BSD") }),
  ])
  assert.deepEqual(await inspectArchiveSafety(archive), ["lib/", "lib/libpdfium.so", "LICENSE"])
})

test("inspectArchiveSafety rejects a symlink entry created by the tar package", async () => {
  const src = freshDir("symlink-src")
  fs.writeFileSync(path.join(src, "LICENSE"), "BSD")
  fs.symlinkSync("/etc/passwd", path.join(src, "evil-link"))
  const archive = path.join(tmpDir, "symlink.tgz")
  await tar.c({ gzip: true, file: archive, cwd: src }, ["LICENSE", "evil-link"])
  await assert.rejects(
    inspectArchiveSafety(archive),
    isPkgErr(/disallowed tar entry type 'SymbolicLink' for evil-link/)
  )
})

test("inspectArchiveSafety rejects hard links, devices, FIFOs and other special entries", async () => {
  const cases = [
    ["1", "Link"],
    ["2", "SymbolicLink"],
    ["3", "CharacterDevice"],
    ["4", "BlockDevice"],
    ["6", "FIFO"],
  ]
  for (const [flag, typeName] of cases) {
    const archive = writeTgz([
      ustarEntry("LICENSE", { body: Buffer.from("BSD") }),
      ustarEntry(`special-${flag}`, { type: flag, linkname: flag === "1" || flag === "2" ? "LICENSE" : "" }),
    ])
    await assert.rejects(
      inspectArchiveSafety(archive),
      isPkgErr(new RegExp(`disallowed tar entry type '${typeName}' for special-${flag}`)),
      `typeflag ${flag}`
    )
  }
})

test("inspectArchiveSafety rejects path traversal and absolute entry names", async () => {
  for (const [name, re] of [
    ["../evil.so", /path traversal/],
    ["lib/../../evil.so", /path traversal/],
    ["/etc/evil.so", /absolute path/],
  ]) {
    const archive = writeTgz([ustarEntry(name, { body: Buffer.from("x") })])
    await assert.rejects(inspectArchiveSafety(archive), isPkgErr(re), name)
  }
})

test("swapDirectoryAtomic replaces an existing directory and removes the backup", () => {
  const root = freshDir("swap")
  const target = path.join(root, "linux-x64")
  const next = path.join(root, ".next-linux-x64")
  fs.mkdirSync(target)
  fs.writeFileSync(path.join(target, "old.txt"), "old")
  fs.mkdirSync(next)
  fs.writeFileSync(path.join(next, "new.txt"), "new")

  swapDirectoryAtomic(next, target)

  assert.deepEqual(fs.readdirSync(target), ["new.txt"])
  assert.equal(fs.existsSync(next), false)
  assert.deepEqual(fs.readdirSync(root), ["linux-x64"])
})

test("swapDirectoryAtomic creates the target when it did not exist", () => {
  const root = freshDir("swap-new")
  const target = path.join(root, "linux-x64")
  const next = path.join(root, ".next")
  fs.mkdirSync(next)
  fs.writeFileSync(path.join(next, "manifest.json"), "{}")
  swapDirectoryAtomic(next, target)
  assert.deepEqual(fs.readdirSync(root), ["linux-x64"])
  assert.deepEqual(fs.readdirSync(target), ["manifest.json"])
})

test("swapDirectoryAtomic rolls back the old directory when the rename fails", () => {
  const root = freshDir("swap-fail")
  const target = path.join(root, "linux-x64")
  fs.mkdirSync(target)
  fs.writeFileSync(path.join(target, "old.txt"), "old")
  const missingNext = path.join(root, ".next-does-not-exist")

  assert.throws(() => swapDirectoryAtomic(missingNext, target), (err) => err.code === "ENOENT")

  assert.deepEqual(fs.readdirSync(target), ["old.txt"])
  assert.equal(fs.readFileSync(path.join(target, "old.txt"), "utf8"), "old")
  assert.equal(fs.existsSync(`${target}.old-${process.pid}`), false)
  assert.deepEqual(fs.readdirSync(root), ["linux-x64"])
})

function snapshotStaging() {
  const stagingRoot = path.join(TAURI_DIR, "staging")
  if (!fs.existsSync(stagingRoot)) return null
  return fs
    .readdirSync(stagingRoot, { recursive: true })
    .map(String)
    .sort()
    .map((rel) => {
      const st = fs.lstatSync(path.join(stagingRoot, rel))
      return `${rel}:${st.isDirectory() ? "d" : st.size}:${st.mtimeMs}`
    })
}

test("cmdPrepare --offline fails before touching staging when the cache is empty", async () => {
  const cacheDir = freshDir("empty-cache")
  const saved = process.env.PDFIUM_CACHE_DIR
  const before = snapshotStaging()
  process.env.PDFIUM_CACHE_DIR = cacheDir
  try {
    await assert.rejects(
      cmdPrepare({ target: "linux-x64", offline: true }),
      isPkgErr(/offline mode enabled and cached archive is missing: .*pdfium-linux-x64\.tgz/)
    )
    await assert.rejects(
      cmdPrepare({ target: "macos-arm64", offline: true }),
      isPkgErr(/--target must be one of/)
    )
  } finally {
    if (saved === undefined) delete process.env.PDFIUM_CACHE_DIR
    else process.env.PDFIUM_CACHE_DIR = saved
  }
  assert.deepEqual(fs.readdirSync(cacheDir), [])
  assert.deepEqual(snapshotStaging(), before)
})

test("cmdPrepare rejects a cached archive whose size/digest does not match the lock", async () => {
  const cacheDir = freshDir("bad-cache")
  fs.writeFileSync(path.join(cacheDir, "pdfium-linux-x64.tgz"), "not the real archive")
  const saved = process.env.PDFIUM_CACHE_DIR
  const before = snapshotStaging()
  process.env.PDFIUM_CACHE_DIR = cacheDir
  try {
    await assert.rejects(
      cmdPrepare({ target: "linux-x64", offline: true }),
      isPkgErr(/PDFium archive pdfium-linux-x64\.tgz size mismatch/)
    )
  } finally {
    if (saved === undefined) delete process.env.PDFIUM_CACHE_DIR
    else process.env.PDFIUM_CACHE_DIR = saved
  }
  assert.deepEqual(snapshotStaging(), before)
})
