import assert from "node:assert/strict"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import zlib from "node:zlib"
import { PackagingError } from "../lib/cli.mjs"
import { openZip } from "../lib/zip.mjs"

/**
 * Builds a ZIP archive in memory.
 * entries: [{ name, data: Buffer, method?: 0|8|number, csize?, usize?, zip64Extra? }]
 * opts.zip64: write EOCD with 0xFFFF/0xFFFFFFFF sentinels plus ZIP64 EOCD record + locator.
 * opts.omitLocator: with zip64, leave out the locator (and ZIP64 EOCD record).
 * opts.zip64EocdOffset: override the offset stored in the locator.
 */
function buildZip(entries, opts = {}) {
  const locals = []
  const centrals = []
  const layout = []
  let offset = 0
  for (const e of entries) {
    const method = e.method ?? 0
    const payload = method === 8 ? zlib.deflateRawSync(e.data) : e.data
    const csize = e.csize ?? payload.length
    const usize = e.usize ?? e.data.length
    const name = Buffer.from(e.name, "utf8")

    const lh = Buffer.alloc(30)
    lh.writeUInt32LE(0x04034b50, 0)
    lh.writeUInt16LE(20, 4)
    lh.writeUInt16LE(method, 8)
    lh.writeUInt32LE(e.zip64Extra ? 0xffffffff : csize, 18)
    lh.writeUInt32LE(e.zip64Extra ? 0xffffffff : usize, 22)
    lh.writeUInt16LE(name.length, 26)
    lh.writeUInt16LE(0, 28)
    const localHeaderOffset = offset
    locals.push(lh, name, payload)
    layout.push({ name: e.name, localHeaderOffset, dataOffset: offset + 30 + name.length })
    offset += 30 + name.length + payload.length

    let extra = Buffer.alloc(0)
    if (e.zip64Extra) {
      // Unrelated extra field first, to exercise the extra-field walker.
      const junk = Buffer.alloc(4 + 3)
      junk.writeUInt16LE(0xcafe, 0)
      junk.writeUInt16LE(3, 2)
      const z = Buffer.alloc(4 + 24)
      z.writeUInt16LE(0x0001, 0)
      z.writeUInt16LE(24, 2)
      z.writeBigUInt64LE(BigInt(usize), 4)
      z.writeBigUInt64LE(BigInt(csize), 12)
      z.writeBigUInt64LE(BigInt(localHeaderOffset), 20)
      extra = Buffer.concat([junk, z])
    }
    const cd = Buffer.alloc(46)
    cd.writeUInt32LE(0x02014b50, 0)
    cd.writeUInt16LE(45, 4)
    cd.writeUInt16LE(45, 6)
    cd.writeUInt16LE(method, 10)
    cd.writeUInt32LE(e.zip64Extra ? 0xffffffff : csize, 20)
    cd.writeUInt32LE(e.zip64Extra ? 0xffffffff : usize, 24)
    cd.writeUInt16LE(name.length, 28)
    cd.writeUInt16LE(extra.length, 30)
    cd.writeUInt32LE(e.zip64Extra ? 0xffffffff : localHeaderOffset, 42)
    centrals.push(cd, name, extra)
  }

  const cdOffset = offset
  const cdBuf = Buffer.concat(centrals)
  const parts = [...locals, cdBuf]
  let pos = cdOffset + cdBuf.length

  if (opts.zip64 && !opts.omitLocator) {
    const z64 = Buffer.alloc(56)
    z64.writeUInt32LE(0x06064b50, 0)
    z64.writeBigUInt64LE(44n, 4)
    z64.writeUInt16LE(45, 12)
    z64.writeUInt16LE(45, 14)
    z64.writeBigUInt64LE(BigInt(entries.length), 24)
    z64.writeBigUInt64LE(BigInt(entries.length), 32)
    z64.writeBigUInt64LE(BigInt(cdBuf.length), 40)
    z64.writeBigUInt64LE(BigInt(cdOffset), 48)
    const z64Offset = pos
    parts.push(z64)
    pos += 56

    const loc = Buffer.alloc(20)
    loc.writeUInt32LE(0x07064b50, 0)
    loc.writeBigUInt64LE(BigInt(opts.zip64EocdOffset ?? z64Offset), 8)
    loc.writeUInt32LE(1, 16)
    parts.push(loc)
    pos += 20
  }

  const comment = Buffer.from(opts.comment ?? "", "utf8")
  const eocd = Buffer.alloc(22)
  eocd.writeUInt32LE(0x06054b50, 0)
  const count = opts.zip64 ? 0xffff : opts.entryCount ?? entries.length
  eocd.writeUInt16LE(count, 8)
  eocd.writeUInt16LE(count, 10)
  eocd.writeUInt32LE(opts.zip64 ? 0xffffffff : opts.cdSize ?? cdBuf.length, 12)
  eocd.writeUInt32LE(opts.zip64 ? 0xffffffff : cdOffset, 16)
  eocd.writeUInt16LE(comment.length, 20)
  parts.push(eocd, comment)

  return { buf: Buffer.concat(parts), layout, cdOffset, cdSize: cdBuf.length }
}

let tmpDir
test.before(() => {
  tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "shiro-zip-unit-"))
})
test.after(() => {
  fs.rmSync(tmpDir, { recursive: true, force: true })
})

let counter = 0
function writeZip(buf) {
  counter += 1
  const p = path.join(tmpDir, `case-${counter}.zip`)
  fs.writeFileSync(p, buf)
  return p
}

const isPkgErr = (re) => (err) => err instanceof PackagingError && re.test(err.message)

const HELLO = Buffer.from("hello, shiro")
const TEXT = Buffer.from("deflate me ".repeat(64))

test("openZip reads stored and deflated members, with a trailing archive comment", () => {
  const { buf } = buildZip(
    [
      { name: "a.txt", data: HELLO },
      { name: "dir/b.txt", data: TEXT, method: 8 },
    ],
    { comment: "archive comment" }
  )
  const zip = openZip(writeZip(buf))
  assert.deepEqual(
    zip.entries.map((e) => [e.name, e.compressMethod]),
    [
      ["a.txt", 0],
      ["dir/b.txt", 8],
    ]
  )
  assert.deepEqual(zip.readMember("a.txt"), HELLO)
  assert.deepEqual(zip.readMember("dir/b.txt"), TEXT)
  assert.throws(() => zip.readMember("missing.txt"), isPkgErr(/missing ZIP member 'missing.txt'/))
})

test("openZip parses ZIP64 EOCD + locator when EOCD fields hold 0xFFFF/0xFFFFFFFF sentinels", () => {
  const { buf, cdOffset, cdSize } = buildZip(
    [
      { name: "one.txt", data: HELLO },
      { name: "two.txt", data: TEXT, method: 8, zip64Extra: true },
    ],
    { zip64: true }
  )
  // Sanity: the classic EOCD really carries the sentinels.
  const eocd = buf.length - 22
  assert.equal(buf.readUInt16LE(eocd + 10), 0xffff)
  assert.equal(buf.readUInt32LE(eocd + 12), 0xffffffff)
  assert.equal(buf.readUInt32LE(eocd + 16), 0xffffffff)
  assert.ok(cdSize > 0 && cdOffset > 0)

  const zip = openZip(writeZip(buf))
  assert.equal(zip.entries.length, 2)
  const two = zip.byName.get("two.txt")
  // ZIP64 extended info resolved the 0xFFFFFFFF sizes/offset in the central directory.
  assert.equal(two.uncompressedSize, TEXT.length)
  assert.equal(two.compressedSize, zlib.deflateRawSync(TEXT).length)
  assert.notEqual(two.localHeaderOffset, 0xffffffff)
  assert.deepEqual(zip.readMember("one.txt"), HELLO)
  assert.deepEqual(zip.readMember("two.txt"), TEXT)
})

test("openZip rejects ZIP64 sentinels without a locator, and a locator pointing at garbage", () => {
  const noLoc = buildZip([{ name: "a.txt", data: HELLO }], { zip64: true, omitLocator: true })
  assert.throws(() => openZip(writeZip(noLoc.buf)), isPkgErr(/ZIP64 sentinels without a ZIP64 EOCD locator/))

  const badLoc = buildZip([{ name: "a.txt", data: HELLO }], { zip64: true, zip64EocdOffset: 0 })
  assert.throws(() => openZip(writeZip(badLoc.buf)), isPkgErr(/invalid ZIP64 EOCD record/))

  const pastEof = buildZip([{ name: "a.txt", data: HELLO }], { zip64: true, zip64EocdOffset: 1 << 20 })
  assert.throws(() => openZip(writeZip(pastEof.buf)), isPkgErr(/invalid ZIP64 EOCD record/))
})

test("openZip rejects files without an EOCD record", () => {
  for (const buf of [
    Buffer.alloc(0),
    Buffer.alloc(21),
    Buffer.from("this is definitely not a zip archive, just text padding"),
  ]) {
    assert.throws(() => openZip(writeZip(buf)), isPkgErr(/EOCD not found/))
  }
  // EOCD signature present but the comment length does not reach EOF exactly.
  const { buf } = buildZip([{ name: "a.txt", data: HELLO }])
  assert.throws(() => openZip(writeZip(Buffer.concat([buf, Buffer.from("junk")]))), isPkgErr(/EOCD not found/))
})

test("openZip rejects truncated or corrupt central directories", () => {
  const big = buildZip([{ name: "a.txt", data: HELLO }], { cdSize: 1 << 20 })
  assert.throws(() => openZip(writeZip(big.buf)), isPkgErr(/central directory extends past end of file/))

  const extraCount = buildZip([{ name: "a.txt", data: HELLO }], { entryCount: 2 })
  assert.throws(() => openZip(writeZip(extraCount.buf)), isPkgErr(/corrupt central directory entry #1/))

  const badSig = buildZip([{ name: "a.txt", data: HELLO }])
  badSig.buf.writeUInt32LE(0xdeadbeef, badSig.cdOffset)
  assert.throws(() => openZip(writeZip(badSig.buf)), isPkgErr(/corrupt central directory entry #0/))

  const overflow = buildZip([{ name: "a.txt", data: HELLO }])
  overflow.buf.writeUInt16LE(500, overflow.cdOffset + 28) // name length runs past the CD
  assert.throws(() => openZip(writeZip(overflow.buf)), isPkgErr(/entry #0 overflows central directory/))
})

test("readMember rejects a corrupt local file header", () => {
  const { buf, layout } = buildZip([{ name: "a.txt", data: HELLO }])
  buf.writeUInt32LE(0, layout[0].localHeaderOffset)
  const zip = openZip(writeZip(buf))
  assert.throws(() => zip.readMember("a.txt"), isPkgErr(/invalid local file header for 'a.txt'/))
})

test("readMember rejects compressed data running past EOF", () => {
  const { buf } = buildZip([{ name: "a.txt", data: HELLO, csize: 1_000_000 }])
  const zip = openZip(writeZip(buf))
  assert.throws(() => zip.readMember("a.txt"), isPkgErr(/compressed data truncated for 'a.txt'/))
})

test("readMember rejects unsupported compression methods", () => {
  const { buf } = buildZip([{ name: "a.bz2", data: HELLO, method: 12 }])
  const zip = openZip(writeZip(buf))
  assert.throws(() => zip.readMember("a.bz2"), isPkgErr(/unsupported compression method 12/))
})

test("readMember rejects uncompressed size mismatches (stored and deflated)", () => {
  const stored = buildZip([{ name: "s.txt", data: HELLO, usize: HELLO.length + 1 }])
  assert.throws(
    () => openZip(writeZip(stored.buf)).readMember("s.txt"),
    isPkgErr(new RegExp(`size mismatch: expected ${HELLO.length + 1}, got ${HELLO.length}`))
  )
  const deflated = buildZip([{ name: "d.txt", data: TEXT, method: 8, usize: 3 }])
  assert.throws(() => openZip(writeZip(deflated.buf)).readMember("d.txt"), isPkgErr(/size mismatch/))
})

test("extractMember writes the member into a nested destination", () => {
  const { buf } = buildZip([{ name: "a.txt", data: HELLO }])
  const dest = path.join(tmpDir, "out/nested/a.txt")
  const data = openZip(writeZip(buf)).extractMember("a.txt", dest)
  assert.deepEqual(data, HELLO)
  assert.deepEqual(fs.readFileSync(dest), HELLO)
})
