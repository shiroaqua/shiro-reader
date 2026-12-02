import assert from "node:assert/strict"
import crypto from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { PackagingError } from "../lib/cli.mjs"
import { assertExactFileDigest, sha256File } from "../lib/crypto.mjs"
import { loadLock, resolvePdfiumCacheRoot, resolveTargetSpec, validateLock } from "../lib/lock.mjs"

function withTmpDir(prefix, fn) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix))
  try {
    return fn(dir)
  } finally {
    fs.rmSync(dir, { recursive: true, force: true })
  }
}

const sha = (data) => crypto.createHash("sha256").update(data).digest("hex")

test("sha256File hashes empty and multi-chunk files", () => {
  withTmpDir("shiro-sha-", (dir) => {
    const empty = path.join(dir, "empty")
    fs.writeFileSync(empty, "")
    assert.equal(sha256File(empty), sha(Buffer.alloc(0)))

    // Larger than the 64 KiB read buffer to exercise the chunk loop.
    const big = Buffer.alloc(200 * 1024 + 7)
    for (let i = 0; i < big.length; i += 1) big[i] = i % 251
    const bigPath = path.join(dir, "big")
    fs.writeFileSync(bigPath, big)
    assert.equal(sha256File(bigPath), sha(big))
  })
})

test("assertExactFileDigest returns size/sha on success and rejects missing/size/sha mismatch", () => {
  withTmpDir("shiro-digest-", (dir) => {
    const file = path.join(dir, "blob.bin")
    const data = Buffer.from("shiro-reader digest fixture")
    fs.writeFileSync(file, data)
    const digest = sha(data)

    assert.deepEqual(assertExactFileDigest(file, data.length, digest, "blob"), {
      sizeBytes: data.length,
      sha256: digest,
    })
    // Size check is skipped when expectedSize is not a number.
    assert.deepEqual(assertExactFileDigest(file, undefined, digest, "blob"), {
      sizeBytes: data.length,
      sha256: digest,
    })

    assert.throws(
      () => assertExactFileDigest(path.join(dir, "nope.bin"), 1, digest, "blob"),
      (err) => err instanceof PackagingError && /blob missing: /.test(err.message)
    )
    assert.throws(
      () => assertExactFileDigest(file, data.length + 1, digest, "blob"),
      (err) =>
        err instanceof PackagingError &&
        /blob size mismatch/.test(err.message) &&
        err.message.includes(`expected ${data.length + 1} bytes, got ${data.length} bytes`)
    )
    assert.throws(
      () => assertExactFileDigest(file, data.length, "0".repeat(64), "blob"),
      (err) =>
        err instanceof PackagingError &&
        /blob SHA-256 mismatch/.test(err.message) &&
        err.message.includes(`got ${digest}`)
    )
  })
})

function validTarget(overrides = {}) {
  return {
    rustTarget: "x86_64-unknown-linux-gnu",
    abi: "x86_64",
    assetName: "pdfium-linux-x64.tgz",
    downloadUrl: "https://example.invalid/pdfium-linux-x64.tgz",
    archiveSizeBytes: 10,
    archiveSha256: "a".repeat(64),
    binaryMember: "lib/libpdfium.so",
    extractedBinarySizeBytes: 20,
    extractedBinarySha256: "b".repeat(64),
    licenseMember: "LICENSE",
    licenseSha256: "c".repeat(64),
    requiredLicenseMembers: ["LICENSE"],
    stagedBinaryRelativePath: "native/libpdfium.so",
    stagedLicenseRelativePath: "native/PDFIUM-LICENSE.txt",
    ...overrides,
  }
}

function validLock(targetOverrides = {}) {
  return {
    schemaVersion: 2,
    pdfium: {
      upstreamReleaseTag: "chromium/1234",
      targets: { "linux-x64": validTarget(targetOverrides) },
    },
  }
}

const rejects = (lock, re) =>
  assert.throws(
    () => validateLock(lock),
    (err) => err instanceof PackagingError && re.test(err.message)
  )

test("validateLock accepts a minimal valid lock", () => {
  const lock = validLock()
  assert.equal(validateLock(lock), lock)
})

test("validateLock rejects wrong schemaVersion and non-object input", () => {
  for (const bad of [null, undefined, "x", 2, {}, { ...validLock(), schemaVersion: 1 }, { ...validLock(), schemaVersion: "2" }]) {
    rejects(bad, /schemaVersion: 2/)
  }
})

test("validateLock rejects missing pdfium metadata", () => {
  rejects({ schemaVersion: 2 }, /missing pdfium metadata/)
  rejects({ schemaVersion: 2, pdfium: { targets: {} } }, /missing pdfium metadata/)
  rejects({ schemaVersion: 2, pdfium: { upstreamReleaseTag: 7, targets: {} } }, /missing pdfium metadata/)
  rejects({ schemaVersion: 2, pdfium: { upstreamReleaseTag: "chromium/1" } }, /missing pdfium metadata/)
})

test("validateLock rejects missing or empty string fields", () => {
  for (const key of ["rustTarget", "assetName", "downloadUrl", "binaryMember", "stagedLicenseRelativePath"]) {
    rejects(validLock({ [key]: undefined }), new RegExp(`missing string field '${key}'`))
    rejects(validLock({ [key]: "" }), new RegExp(`missing string field '${key}'`))
    rejects(validLock({ [key]: 42 }), new RegExp(`missing string field '${key}'`))
  }
})

test("validateLock rejects non-positive or non-integer sizes", () => {
  for (const key of ["archiveSizeBytes", "extractedBinarySizeBytes"]) {
    for (const bad of [0, -1, 1.5, "10", undefined, Number.NaN]) {
      rejects(validLock({ [key]: bad }), new RegExp(`missing positive integer '${key}'`))
    }
  }
})

test("validateLock rejects malformed SHA-256 values", () => {
  for (const key of ["archiveSha256", "extractedBinarySha256", "licenseSha256"]) {
    for (const bad of ["a".repeat(63), "a".repeat(65), "A".repeat(64), "g".repeat(64), undefined, 1]) {
      rejects(validLock({ [key]: bad }), new RegExp(`invalid SHA-256 for '${key}'`))
    }
  }
})

test("validateLock rejects empty or missing requiredLicenseMembers", () => {
  rejects(validLock({ requiredLicenseMembers: [] }), /missing requiredLicenseMembers/)
  rejects(validLock({ requiredLicenseMembers: undefined }), /missing requiredLicenseMembers/)
  rejects(validLock({ requiredLicenseMembers: "LICENSE" }), /missing requiredLicenseMembers/)
})

test("resolveTargetSpec returns known targets and rejects unknown ones", () => {
  const lock = validLock()
  assert.equal(resolveTargetSpec(lock, "linux-x64"), lock.pdfium.targets["linux-x64"])
  for (const bad of ["macos-arm64", "", undefined, "__proto__", "constructor", "toString"]) {
    assert.throws(
      () => resolveTargetSpec(lock, bad),
      (err) => err instanceof PackagingError && /--target must be one of linux-x64/.test(err.message)
    )
  }
})

test("loadLock reads a valid custom path and rejects invalid JSON / schema", () => {
  withTmpDir("shiro-lock-", (dir) => {
    const good = path.join(dir, "good.json")
    fs.writeFileSync(good, JSON.stringify(validLock()))
    assert.equal(loadLock(good).pdfium.upstreamReleaseTag, "chromium/1234")

    const badJson = path.join(dir, "bad.json")
    fs.writeFileSync(badJson, "{ not json")
    assert.throws(() => loadLock(badJson), SyntaxError)

    const badSchema = path.join(dir, "schema.json")
    fs.writeFileSync(badSchema, JSON.stringify({ schemaVersion: 3 }))
    assert.throws(() => loadLock(badSchema), PackagingError)

    assert.throws(() => loadLock(path.join(dir, "missing.json")), /ENOENT/)
  })
})

test("resolvePdfiumCacheRoot honors PDFIUM_CACHE_DIR and slugifies the release tag", () => {
  const lock = validLock()
  assert.equal(resolvePdfiumCacheRoot(lock, { PDFIUM_CACHE_DIR: "/tmp/x/../pdfium" }), "/tmp/pdfium")
  const fallback = resolvePdfiumCacheRoot(lock, {})
  assert.ok(fallback.endsWith(path.join(".cache/packaging/pdfium", "chromium-1234")), fallback)
})
