import assert from "node:assert/strict"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import process from "node:process"
import test from "node:test"
import { PackagingError } from "../lib/cli.mjs"
import {
  assertAllowedDtNeeded,
  inspectElfAarch64Buffer,
  inspectElfX86_64,
  inspectElfX86_64Buffer,
  inspectPe64,
  inspectPeBuffer,
  inspectPeHeader,
} from "../lib/binary-inspect.mjs"

const isPkgErr = (re) => (err) => err instanceof PackagingError && re.test(err.message)

function makePeBuffer({ machine = 0x8664, optMagic = 0x020b, peOffset = 64 } = {}) {
  const buf = Buffer.alloc(Math.max(128, peOffset + 32), 0)
  buf[0] = 0x4d // 'M'
  buf[1] = 0x5a // 'Z'
  buf.writeUInt32LE(peOffset, 0x3c)
  buf.write("PE\0\0", peOffset, "ascii")
  buf.writeUInt16LE(machine, peOffset + 4)
  buf.writeUInt16LE(optMagic, peOffset + 24)
  return buf
}

function makeElf64Buffer({
  elfClass = 2,
  dataEncoding = 1,
  eType = 3,
  eMachine = 62,
  phoff = 64n,
  phentsize = 56,
  segments = [{ pType: 1, pAlign: 4096n }],
  totalSize,
} = {}) {
  const computedSize = Number(phoff) + phentsize * segments.length
  const buf = Buffer.alloc(totalSize ?? Math.max(128, computedSize), 0)
  buf[0] = 0x7f
  buf[1] = 0x45 // 'E'
  buf[2] = 0x4c // 'L'
  buf[3] = 0x46 // 'F'
  buf[4] = elfClass
  buf[5] = dataEncoding
  buf.writeUInt16LE(eType, 16)
  buf.writeUInt16LE(eMachine, 18)
  buf.writeBigUInt64LE(phoff, 32)
  buf.writeUInt16LE(phentsize, 54)
  buf.writeUInt16LE(segments.length, 56)
  for (let i = 0; i < segments.length; i += 1) {
    const off = Number(phoff) + i * phentsize
    if (off + 56 <= buf.length) {
      buf.writeUInt32LE(segments[i].pType, off)
      buf.writeBigUInt64LE(segments[i].pAlign, off + 48)
    }
  }
  return buf
}

let tmpDir
test.before(() => {
  tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "shiro-bin-inspect-"))
})
test.after(() => {
  fs.rmSync(tmpDir, { recursive: true, force: true })
})

test("inspectPeBuffer accepts 32-bit NSIS stub when require64Bit is false", () => {
  const nsisStub = makePeBuffer({ machine: 0x014c, optMagic: 0x010b })
  assert.deepEqual(inspectPeBuffer(nsisStub, "setup.exe", { require64Bit: false }), {
    arch: "x86 (NSIS installer stub)",
    format: "PE32",
  })

  const pe64Installer = makePeBuffer({ machine: 0x8664, optMagic: 0x020b })
  assert.deepEqual(inspectPeBuffer(pe64Installer, "setup64.exe", { require64Bit: false }), {
    arch: "x86_64",
    format: "PE32+",
  })
})

test("inspectPeBuffer rejects missing MZ header, missing PE signature, unknown machine, and PE32 magic in 64-bit mode", () => {
  assert.throws(
    () => inspectPeBuffer(Buffer.alloc(32), "tiny.exe"),
    isPkgErr(/missing MZ header/)
  )
  const noMz = makePeBuffer()
  noMz[0] = 0x00
  assert.throws(() => inspectPeBuffer(noMz, "nomz.exe"), isPkgErr(/missing MZ header/))

  const badPeSig = makePeBuffer()
  badPeSig.write("NOPE", 64, "ascii")
  assert.throws(() => inspectPeBuffer(badPeSig, "nope.exe"), isPkgErr(/missing PE signature/))

  const pePastEof = makePeBuffer()
  pePastEof.writeUInt32LE(200, 0x3c)
  assert.throws(() => inspectPeBuffer(pePastEof, "trunc.exe"), isPkgErr(/missing PE signature/))

  const arm64Pe = makePeBuffer({ machine: 0xaa64, optMagic: 0x020b })
  assert.throws(
    () => inspectPeBuffer(arm64Pe, "arm64.dll", { require64Bit: true }),
    isPkgErr(/COFF machine is 0xaa64, expected 0x8664/)
  )
  assert.throws(
    () => inspectPeBuffer(arm64Pe, "arm64-setup.exe", { require64Bit: false }),
    isPkgErr(/COFF machine is 0xaa64, expected x86\/x86_64 PE installer/)
  )

  const wrongOptMagic = makePeBuffer({ machine: 0x8664, optMagic: 0x010b })
  assert.throws(
    () => inspectPeBuffer(wrongOptMagic, "weird.dll", { require64Bit: true }),
    isPkgErr(/optional header magic is 0x10b, expected 0x020b/)
  )
})

test("inspectPeHeader and inspectPe64 inspect PE files on disk", () => {
  const dllPath = path.join(tmpDir, "pdfium.dll")
  fs.writeFileSync(dllPath, makePeBuffer({ machine: 0x8664, optMagic: 0x020b }))
  assert.deepEqual(inspectPe64(dllPath), { arch: "x86_64", format: "PE32+" })

  const stubPath = path.join(tmpDir, "installer.exe")
  fs.writeFileSync(stubPath, makePeBuffer({ machine: 0x014c, optMagic: 0x010b }))
  assert.deepEqual(inspectPeHeader(stubPath, { require64Bit: false }), {
    arch: "x86 (NSIS installer stub)",
    format: "PE32",
  })
  assert.throws(() => inspectPe64(stubPath), isPkgErr(/expected 0x8664/))
})

test("ELF buffer inspectors reject invalid magic, 32-bit class, big-endian, bad e_type, header past EOF, and missing PT_LOAD", () => {
  assert.throws(
    () => inspectElfX86_64Buffer(Buffer.from("not an elf"), "short.so"),
    isPkgErr(/not a valid ELF binary/)
  )
  const badMagic = makeElf64Buffer()
  badMagic[0] = 0x00
  assert.throws(() => inspectElfX86_64Buffer(badMagic, "badmagic.so"), isPkgErr(/not a valid ELF binary/))

  const elf32 = makeElf64Buffer({ elfClass: 1 })
  assert.throws(
    () => inspectElfX86_64Buffer(elf32, "elf32.so"),
    isPkgErr(/must be 64-bit little-endian ELF \(got class=1, data=1\)/)
  )
  assert.throws(
    () => inspectElfAarch64Buffer(makeElf64Buffer({ elfClass: 1, eMachine: 183 }), "elf32-arm.so"),
    isPkgErr(/must be 64-bit little-endian ELF/)
  )

  const bigEndian = makeElf64Buffer({ dataEncoding: 2 })
  assert.throws(
    () => inspectElfX86_64Buffer(bigEndian, "be.so"),
    isPkgErr(/must be 64-bit little-endian ELF \(got class=2, data=2\)/)
  )

  const reloc = makeElf64Buffer({ eType: 1 }) // ET_REL
  assert.throws(
    () => inspectElfX86_64Buffer(reloc, "reloc.o"),
    isPkgErr(/ELF e_type=1, expected one of \[2, 3\]/)
  )

  const phPastEof = makeElf64Buffer({
    phoff: 64n,
    segments: [
      { pType: 1, pAlign: 4096n },
      { pType: 1, pAlign: 4096n },
    ],
    totalSize: 100, // 64 + 2 * 56 = 176 > 100
  })
  assert.throws(
    () => inspectElfX86_64Buffer(phPastEof, "truncated.so"),
    isPkgErr(/program header table extends past EOF/)
  )

  const zeroPh = makeElf64Buffer({ segments: [] })
  assert.throws(
    () => inspectElfX86_64Buffer(zeroPh, "noph.so"),
    isPkgErr(/has no PT_LOAD segments/)
  )

  const onlyDynamic = makeElf64Buffer({ segments: [{ pType: 2, pAlign: 8n }] })
  assert.throws(
    () => inspectElfX86_64Buffer(onlyDynamic, "noload.so"),
    isPkgErr(/has no PT_LOAD segments/)
  )
})

test("assertAllowedDtNeeded permits allowlisted libraries and throws on unexpected ones", () => {
  assert.doesNotThrow(() =>
    assertAllowedDtNeeded(["libc.so.6", "libm.so.6"], ["libc.so.6", "libm.so.6", "libdl.so.2"], "ok.so")
  )
  assert.doesNotThrow(() => assertAllowedDtNeeded(["libanything.so"], undefined, "unchecked.so"))
  assert.throws(
    () => assertAllowedDtNeeded(["libc.so.6", "libevil.so", "libcrypto.so"], ["libc.so.6"], "bad.so"),
    isPkgErr(/bad\.so has unexpected DT_NEEDED libraries: libevil\.so, libcrypto\.so/)
  )
})

test("inspectElfX86_64 invokes readelf from PATH and rejects disallowed DT_NEEDED libraries", { skip: process.platform === "win32" }, () => {
  const elfPath = path.join(tmpDir, "libtest.so")
  fs.writeFileSync(
    elfPath,
    makeElf64Buffer({ eType: 3, eMachine: 62, segments: [{ pType: 1, pAlign: 4096n }] })
  )

  const stubBinDir = path.join(tmpDir, "stub-bin")
  fs.mkdirSync(stubBinDir, { recursive: true })
  const stubReadelf = path.join(stubBinDir, "readelf")

  const savedPath = process.env.PATH
  try {
    process.env.PATH = `${stubBinDir}${path.delimiter}${savedPath ?? ""}`

    // Disallowed DT_NEEDED library -> PackagingError
    fs.writeFileSync(
      stubReadelf,
      "#!/usr/bin/env bash\nprintf ' 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\\n'\nprintf ' 0x0000000000000001 (NEEDED)             Shared library: [libevil.so]\\n'\n",
      { mode: 0o755 }
    )
    assert.throws(
      () => inspectElfX86_64(elfPath),
      isPkgErr(/unexpected DT_NEEDED libraries: libevil\.so/)
    )

    // Allowed DT_NEEDED libraries -> returns parsed dtNeeded list
    fs.writeFileSync(
      stubReadelf,
      "#!/usr/bin/env bash\nprintf ' 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\\n'\nprintf ' 0x0000000000000001 (NEEDED)             Shared library: [libm.so.6]\\n'\n",
      { mode: 0o755 }
    )
    const info = inspectElfX86_64(elfPath, { allowedTypes: [3] })
    assert.deepEqual(info, {
      arch: "x86_64",
      format: "ELF64",
      elfType: "ET_DYN",
      ptLoadAlignments: [4096],
      dtNeeded: ["libc.so.6", "libm.so.6"],
    })
  } finally {
    if (savedPath === undefined) delete process.env.PATH
    else process.env.PATH = savedPath
  }
})
