import { describe, expect, it } from "vitest"
import {
  canonicalCfiResolver,
  isCanonicalRangeCfi,
} from "@shiro/ui-shared/features/reader/engine/epub/canonical-cfi"

const SECTION_BASE_CFI = "epubcfi(/6/4[chapter1]!)"

function createStrictXhtmlSectionDoc(): Document {
  const paragraphs = Array.from({ length: 6 }, (_, idx) => {
    const num = idx + 1
    return `<p id="p-${num}">Paragraph ${num} contains enough sample text for canonical CFI verification.</p>`
  }).join("\n")

  const xhtml = `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xml:lang="en">
  <head>
    <title>Chapter 1</title>
  </head>
  <body>
    <h1 id="title">Chapter Title</h1>
    ${paragraphs}
    <p id="hidden-note" style="display: none;">Hidden annotation block</p>
    <p id="p-after-hidden">Visible paragraph after hidden note.</p>
    <table id="toc-table">
      <thead><tr><th id="th-1">Section</th><th id="th-2">Page</th></tr></thead>
      <tbody>
        <tr id="tr-1"><td id="td-1"><a href="ch1.xhtml">Moonlight Chapter</a></td><td id="td-2">12</td></tr>
      </tbody>
    </table>
  </body>
</html>`

  const doc = new DOMParser().parseFromString(xhtml, "application/xhtml+xml")
  const parserError = doc.querySelector("parsererror")
  if (parserError) {
    throw new Error(`Invalid XHTML fixture: ${parserError.textContent ?? ""}`)
  }
  return doc
}

function makeTextRange(
  doc: Document,
  elementId: string,
  startOffset: number,
  endOffset: number
): Range {
  const el = doc.getElementById(elementId)
  if (!el || !el.firstChild) {
    throw new Error(`Missing text node in #${elementId}`)
  }
  const range = doc.createRange()
  range.setStart(el.firstChild, startOffset)
  range.setEnd(el.firstChild, endOffset)
  return range
}

describe("CanonicalCfiResolver (application/xhtml+xml)", () => {
  it("roundtrips OPF-indirected, local, and cross-block CFIs and rejects malformed inputs", () => {
    const doc = createStrictXhtmlSectionDoc()

    const expectedRange = makeTextRange(doc, "p-5", 5, 12)
    const expectedText = expectedRange.toString()
    const fullCfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      SECTION_BASE_CFI,
      expectedRange
    )
    expect(fullCfi).toMatch(/^epubcfi\(\/6\/4\[chapter1\]!\/.+\)$/)

    const resolved = canonicalCfiResolver.canonicalCfiToRange(doc, fullCfi!)
    expect(resolved?.toString()).toBe(expectedText)
    expect(resolved?.startContainer).toBe(doc.getElementById("p-5")?.firstChild)
    expect(resolved?.startOffset).toBe(5)
    expect(resolved?.endOffset).toBe(12)

    // Local CFI without OPF indirection also resolves cleanly
    const localOnlyCfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      "",
      expectedRange
    )
    expect(localOnlyCfi).toMatch(/^epubcfi\(\/[^!]+\)$/)
    expect(
      canonicalCfiResolver.canonicalCfiToRange(doc, localOnlyCfi!)?.toString()
    ).toBe(expectedText)

    // Cross-block selection spanning <th> to <td> yields a canonical range CFI
    const th1 = doc.getElementById("th-1")!
    const td1Link = doc.getElementById("td-1")!.querySelector("a")!
    const crossRange = doc.createRange()
    crossRange.setStart(th1.firstChild!, 0)
    crossRange.setEnd(td1Link.firstChild!, 5)
    const crossCfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      SECTION_BASE_CFI,
      crossRange
    )
    expect(crossCfi).not.toBeNull()
    expect(isCanonicalRangeCfi(crossCfi!)).toBe(true)

    // Invalid or OPF-only CFIs return null instead of throwing
    expect(canonicalCfiResolver.canonicalCfiToRange(doc, "")).toBeNull()
    expect(canonicalCfiResolver.canonicalCfiToRange(doc, "invalid")).toBeNull()
    expect(canonicalCfiResolver.canonicalCfiToRange(doc, "epubcfi(/6/4!)")).toBeNull()
    expect(canonicalCfiResolver.canonicalCfiToRange(doc, "epubcfi(/6/4)")).toBeNull()
  })

  it("clamps triple-click trailing endOffset=0 boundaries (skipping display:none siblings) and preserves Element-container ranges", () => {
    const doc = createStrictXhtmlSectionDoc()
    const p6 = doc.getElementById("p-6")!
    const pAfterHidden = doc.getElementById("p-after-hidden")!

    // Triple-clicking p-6 ending at (p-after-hidden.firstChild, 0) skips hidden #hidden-note and clamps to p-6
    const tripleClick = doc.createRange()
    tripleClick.setStart(p6.firstChild!, 0)
    tripleClick.setEnd(pAfterHidden.firstChild!, 0)
    const tripleCfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      SECTION_BASE_CFI,
      tripleClick
    )
    expect(tripleCfi).not.toBeNull()
    const resolvedTriple = canonicalCfiResolver.canonicalCfiToRange(
      doc,
      tripleCfi!
    )
    expect(resolvedTriple?.toString()).toBe(p6.textContent)

    // Element-container Range (e.g. range.selectNode(p-5)) resolves to p-5's exact text rather than collapsing onto <body>
    const p5 = doc.getElementById("p-5")!
    const elementRange = doc.createRange()
    elementRange.selectNode(p5)
    const elementCfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      SECTION_BASE_CFI,
      elementRange
    )
    expect(elementCfi).not.toBeNull()
    expect(
      canonicalCfiResolver.canonicalCfiToRange(doc, elementCfi!)?.toString()
    ).toBe(p5.textContent)
  })

  it("isCanonicalRangeCfi mirrors Rust CFI range validation including escaped bracket commas", () => {
    expect(isCanonicalRangeCfi("epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)")).toBe(true)
    expect(isCanonicalRangeCfi("epubcfi(/6/4!/4/2/1,:2,:9)")).toBe(true)
    expect(isCanonicalRangeCfi("epubcfi(/6/4!/4,,/2:5)")).toBe(true)
    expect(isCanonicalRangeCfi("epubcfi(/6/4[a,b^,c]!/4/2,/1:0,/1:5)")).toBe(true)

    expect(isCanonicalRangeCfi("epubcfi(/6/4[ch1]!)")).toBe(false)
    expect(isCanonicalRangeCfi("epubcfi(/6/4[ch1]!/4/2/1:12[a,b^,c])")).toBe(false)
    expect(isCanonicalRangeCfi("epubcfi(/6/4!/4/-1,/1:0,/1:2)")).toBe(false)
    expect(isCanonicalRangeCfi("epubcfi(/6/4!/4,bad,/2)")).toBe(false)
    expect(isCanonicalRangeCfi("epubcfi(/6/4!/4,,)")).toBe(false)
    expect(isCanonicalRangeCfi(" epubcfi(/6/4!/4/2,/1:0,/1:5)")).toBe(false)
    expect(isCanonicalRangeCfi("invalid")).toBe(false)
  })

  it("keeps collapsed root-boundary ranges as point CFIs without unescaped commas", () => {
    const doc = createStrictXhtmlSectionDoc()
    const collapsedRootRange = doc.createRange()
    collapsedRootRange.setStart(doc.documentElement, 0)
    collapsedRootRange.collapse(true)

    const cfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      SECTION_BASE_CFI,
      collapsedRootRange
    )
    expect(cfi).not.toBeNull()
    expect(isCanonicalRangeCfi(cfi!)).toBe(false)
    expect(cfi).not.toContain(",")
  })
})
