import * as CFI from "foliate-js/epubcfi.js"
import {
  isElementDisplayNone,
  isElementNode,
  normalizeBlockText,
} from "./xhtml-dom"

const VALID_RANGE_SIDE_PREFIX_CHARS = new Set(["/", ":", "[", "@", "~", "!"])

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i)
    if (code <= 0x1f || code === 0x7f) {
      return true
    }
  }
  return false
}

/**
 * Mirrors Rust `parse_cfi_structure` to determine whether a CFI string is a
 * syntactically valid canonical EPUB range CFI (`epubcfi(parent,start,end)`).
 */
export function isCanonicalRangeCfi(cfi: string): boolean {
  if (cfi !== cfi.trim() || hasControlChar(cfi)) {
    return false
  }
  if (!cfi.startsWith("epubcfi(") || !cfi.endsWith(")")) {
    return false
  }
  const body = cfi.slice("epubcfi(".length, -1)
  if (!body || !body.startsWith("/")) {
    return false
  }

  let inBracket = false
  let escaped = false
  let prevNonBracket: string | null = null
  const commas: number[] = []

  for (let i = 0; i < body.length; i++) {
    const ch = body[i]!
    if (escaped) {
      escaped = false
      continue
    }
    if (ch === "^") {
      escaped = true
      continue
    }
    if (ch === "[") {
      if (inBracket) return false
      inBracket = true
      prevNonBracket = null
      continue
    }
    if (ch === "]") {
      if (!inBracket) return false
      inBracket = false
      prevNonBracket = null
      continue
    }
    if (!inBracket) {
      if (/\s/.test(ch)) return false
      if (ch === "-" && prevNonBracket === "/") return false
      if (ch === ",") {
        commas.push(i)
      }
      prevNonBracket = ch
    }
  }

  if (escaped || inBracket || commas.length !== 2) {
    return false
  }

  const c1 = commas[0]!
  const c2 = commas[1]!
  const parent = body.slice(0, c1)
  const start = body.slice(c1 + 1, c2)
  const end = body.slice(c2 + 1)

  if (!parent.startsWith("/") || (start.length === 0 && end.length === 0)) {
    return false
  }
  if (start.length > 0 && !VALID_RANGE_SIDE_PREFIX_CHARS.has(start[0]!)) {
    return false
  }
  if (end.length > 0 && !VALID_RANGE_SIDE_PREFIX_CHARS.has(end[0]!)) {
    return false
  }
  return true
}

interface RangeBoundaryPoint {
  readonly container: Node
  readonly offset: number
}

function isTextOrCdataNode(node: Node): node is Text {
  return node.nodeType === 3 || node.nodeType === 4
}

function findEdgeTextNode(root: Node, edge: "start" | "end"): Text | null {
  const children = Array.from(root.childNodes)
  if (edge === "end") {
    children.reverse()
  }

  for (const child of children) {
    if (isTextOrCdataNode(child)) {
      return child
    }
    if (child.nodeType === 1) {
      const nested = findEdgeTextNode(child, edge)
      if (nested !== null) return nested
    }
  }

  return null
}

function normalizeRootBoundary(
  doc: Document,
  point: RangeBoundaryPoint,
  edge: "start" | "end"
): RangeBoundaryPoint {
  if (point.container !== doc && point.container !== doc.documentElement) {
    return point
  }

  const root = doc.body ?? doc.documentElement
  if (!root) return point

  const edgeText = findEdgeTextNode(root, edge)
  if (edgeText !== null) {
    return {
      container: edgeText,
      offset: edge === "start" ? 0 : (edgeText.nodeValue?.length ?? 0),
    }
  }

  if (doc.body) {
    return {
      container: doc.body,
      offset: edge === "start" ? 0 : doc.body.childNodes.length,
    }
  }

  const firstChildEl =
    edge === "start" ? root.firstElementChild : root.lastElementChild
  if (firstChildEl) {
    return {
      container: firstChildEl,
      offset: edge === "start" ? 0 : firstChildEl.childNodes.length,
    }
  }

  return point
}

function normalizeElementBoundary(
  point: RangeBoundaryPoint,
  edge: "start" | "end"
): RangeBoundaryPoint {
  if (point.container.nodeType !== 1) {
    return point
  }
  const children = point.container.childNodes
  if (children.length === 0) {
    return point
  }

  if (edge === "start") {
    for (let i = Math.max(0, point.offset); i < children.length; i++) {
      const child = children.item(i)
      if (!child) continue
      if (isTextOrCdataNode(child)) {
        return { container: child, offset: 0 }
      }
      if (child.nodeType === 1) {
        const edgeText = findEdgeTextNode(child, "start")
        if (edgeText !== null) {
          return { container: edgeText, offset: 0 }
        }
        return { container: child, offset: 0 }
      }
    }
    return point
  }

  for (
    let i = Math.min(point.offset - 1, children.length - 1);
    i >= 0;
    i--
  ) {
    const child = children.item(i)
    if (!child) continue
    if (isTextOrCdataNode(child)) {
      return { container: child, offset: child.nodeValue?.length ?? 0 }
    }
    if (child.nodeType === 1) {
      const edgeText = findEdgeTextNode(child, "end")
      if (edgeText !== null) {
        return { container: edgeText, offset: edgeText.nodeValue?.length ?? 0 }
      }
      return { container: child, offset: child.childNodes.length }
    }
  }

  return point
}

function isNodeVisuallyHiddenForSelection(
  doc: Document,
  node: Node | null
): boolean {
  if (!node) return false
  let current: Node | null = node
  while (current !== null) {
    if (isElementNode(current) && isElementDisplayNone(doc, current)) {
      return true
    }
    current = current.parentNode
  }
  return false
}

function comparePoints(
  doc: Document,
  a: RangeBoundaryPoint,
  b: RangeBoundaryPoint
): number {
  const ra = doc.createRange()
  ra.setStart(a.container, a.offset)
  ra.collapse(true)

  const rb = doc.createRange()
  rb.setStart(b.container, b.offset)
  rb.collapse(true)

  return ra.compareBoundaryPoints(Range.START_TO_START, rb)
}

function clampTrailingZeroOffsetRange(doc: Document, range: Range): Range {
  if (range.collapsed || range.endOffset !== 0) {
    return range
  }

  const root = doc.body ?? doc.documentElement
  if (!root || !root.contains(range.endContainer)) {
    return range
  }

  const startPoint: RangeBoundaryPoint = {
    container: range.startContainer,
    offset: range.startOffset,
  }

  const walker = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  walker.currentNode = range.endContainer

  let fallbackWhitespacePoint: RangeBoundaryPoint | null = null
  let prevText = walker.previousNode() as Text | null
  while (prevText !== null) {
    if (isNodeVisuallyHiddenForSelection(doc, prevText)) {
      prevText = walker.previousNode() as Text | null
      continue
    }
    const len = prevText.nodeValue?.length ?? 0
    if (len > 0) {
      const candidate: RangeBoundaryPoint = {
        container: prevText,
        offset: len,
      }
      if (comparePoints(doc, candidate, startPoint) < 0) {
        break
      }
      if (
        normalizeBlockText(prevText.nodeValue ?? "").length > 0 ||
        prevText === range.startContainer
      ) {
        const clamped = doc.createRange()
        clamped.setStart(range.startContainer, range.startOffset)
        clamped.setEnd(candidate.container, candidate.offset)
        return clamped
      }
      if (fallbackWhitespacePoint === null) {
        fallbackWhitespacePoint = candidate
      }
    }
    prevText = walker.previousNode() as Text | null
  }

  if (fallbackWhitespacePoint !== null) {
    const clamped = doc.createRange()
    clamped.setStart(range.startContainer, range.startOffset)
    clamped.setEnd(
      fallbackWhitespacePoint.container,
      fallbackWhitespacePoint.offset
    )
    return clamped
  }

  // Fallback for non-text blocks (e.g. an image element immediately before next block).
  let cursor: Node | null = range.endContainer
  let prevSibling: Node | null = null
  while (cursor && cursor !== root) {
    let candidate = cursor.previousSibling
    while (candidate && isNodeVisuallyHiddenForSelection(doc, candidate)) {
      candidate = candidate.previousSibling
    }
    if (candidate) {
      prevSibling = candidate
      break
    }
    cursor = cursor.parentNode
  }
  if (prevSibling) {
    const candidate: RangeBoundaryPoint = {
      container: prevSibling,
      offset: prevSibling.childNodes.length,
    }
    if (comparePoints(doc, candidate, startPoint) >= 0) {
      const clamped = doc.createRange()
      clamped.setStart(range.startContainer, range.startOffset)
      clamped.setEnd(candidate.container, candidate.offset)
      return clamped
    }
  }

  return range
}

function joinSectionCfi(sectionBaseCfi: string, localCfi: string): string {
  const trimmedBase = sectionBaseCfi.trim()
  if (trimmedBase.length === 0) return localCfi

  const match = CFI.isCFI.exec(trimmedBase)
  const inner = (match?.[1] ?? trimmedBase).replace(/!+$/, "")
  if (inner.length === 0) return localCfi

  return CFI.joinIndir(inner, localCfi)
}

export class CanonicalCfiResolver {
  rangeToCanonicalCfi(
    doc: Document,
    sectionBaseCfi: string,
    range: Range
  ): string | null {
    if (!doc.documentElement) return null
    if (
      !doc.contains(range.startContainer) ||
      !doc.contains(range.endContainer)
    ) {
      return null
    }

    const normalizedRange = clampTrailingZeroOffsetRange(doc, range)
    const inputWasCollapsed =
      normalizedRange.startContainer === normalizedRange.endContainer &&
      normalizedRange.startOffset === normalizedRange.endOffset

    let cleanStart = normalizeRootBoundary(
      doc,
      {
        container: normalizedRange.startContainer,
        offset: normalizedRange.startOffset,
      },
      "start"
    )
    let cleanEnd = inputWasCollapsed
      ? cleanStart
      : normalizeRootBoundary(
          doc,
          {
            container: normalizedRange.endContainer,
            offset: normalizedRange.endOffset,
          },
          "end"
        )

    const wasCollapsed =
      inputWasCollapsed ||
      (cleanStart.container === cleanEnd.container &&
        cleanStart.offset === cleanEnd.offset)
    cleanStart = normalizeElementBoundary(cleanStart, "start")
    cleanEnd = wasCollapsed
      ? cleanStart
      : normalizeElementBoundary(cleanEnd, "end")

    if (
      cleanStart.container === doc ||
      cleanStart.container === doc.documentElement ||
      cleanEnd.container === doc ||
      cleanEnd.container === doc.documentElement
    ) {
      return null
    }

    if (comparePoints(doc, cleanStart, cleanEnd) > 0) {
      cleanEnd = cleanStart
    }

    const cleanRange = doc.createRange()
    cleanRange.setStart(cleanStart.container, cleanStart.offset)
    cleanRange.setEnd(cleanEnd.container, cleanEnd.offset)

    try {
      const localCfi = CFI.fromRange(cleanRange)
      if (!localCfi || localCfi.includes("/-1")) {
        return null
      }
      return joinSectionCfi(sectionBaseCfi, localCfi)
    } catch {
      return null
    }
  }

  canonicalCfiToRange(doc: Document, cfi: string): Range | null {
    const trimmed = cfi.trim()
    if (trimmed.length === 0 || !doc.documentElement) return null
    if (!CFI.isCFI.test(trimmed)) return null

    try {
      const parsed = CFI.parse(trimmed)
      const segments = Array.isArray(parsed) ? parsed : parsed.parent
      if (segments.length > 1) {
        segments.shift()
      } else if (segments.length === 1 && segments[0]?.[0]?.index === 6) {
        return null
      }

      const startHead = CFI.collapse(parsed)[0]
      const endHead = CFI.collapse(parsed, true)[0]
      if (!startHead || startHead.length === 0 || !endHead || endHead.length === 0) {
        return null
      }

      const range = CFI.toRange(doc, parsed)
      if (range.startContainer === doc || range.endContainer === doc) {
        return null
      }
      return range
    } catch {
      return null
    }
  }
}

export const canonicalCfiResolver = new CanonicalCfiResolver()
