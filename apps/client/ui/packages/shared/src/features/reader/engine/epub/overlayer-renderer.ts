import { Overlayer, type OverlayerDrawFn, type OverlayerRect } from "foliate-js/overlayer.js"
import {
  HIGHLIGHT_FILL_OPACITY,
  getDefaultHighlightStyleColor,
  toOpaqueHexColor,
} from "../../annotations/palette"
import { normalizeEpubHrefKey } from "../../annotations/locators"
import type { HighlightAppearance, HighlightItem } from "../../contracts/annotations"
import type { CanonicalCfiResolver } from "./canonical-cfi"
import { isElementDisplayNone, isElementNode } from "./xhtml-dom"

export { Overlayer }

const SVG_NS = "http://www.w3.org/2000/svg"
const EXCLUDED_SUBTREE_TAGS = new Set([
  "head",
  "script",
  "style",
  "title",
  "noscript",
  "template",
])
const RUBY_ANNOTATION_TAGS = new Set(["rt", "rp"])
const LINE_CROSS_AXIS_TOLERANCE_PX = 2
const LINE_INLINE_GAP_TOLERANCE_PX = 1.5

export interface HighlightDrawSpec {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  readonly draw: OverlayerDrawFn<any>
  readonly options: Record<string, unknown>
}

/**
 * Group-level translucent fill (`opacity: 0.34`) for `highlight` so all rects
 * in a single highlight composite uniformly before blending with underlying
 * text (avoiding double-darkening where adjacent or padded rects touch), while
 * underline/wavy/strikethrough use 100% opaque `#RRGGBB` strokes.
 */
function drawTranslucentHighlight(
  rects: readonly OverlayerRect[],
  options: {
    readonly color?: string | undefined
    readonly padding?: number | undefined
  } = {}
): SVGElement {
  const color = toOpaqueHexColor(options.color)
  const padding = options.padding ?? 0
  const g = document.createElementNS(SVG_NS, "g")
  g.setAttribute("fill", color)
  g.setAttribute("opacity", String(HIGHLIGHT_FILL_OPACITY))
  g.style.mixBlendMode = "normal"

  for (const { left, top, height, width } of rects) {
    if (
      !Number.isFinite(left) ||
      !Number.isFinite(top) ||
      !Number.isFinite(width) ||
      !Number.isFinite(height) ||
      width <= 0 ||
      height <= 0
    ) {
      continue
    }
    const el = document.createElementNS(SVG_NS, "rect")
    el.setAttribute("x", String(left - padding))
    el.setAttribute("y", String(top - padding))
    el.setAttribute("height", String(height + padding * 2))
    el.setAttribute("width", String(width + padding * 2))
    el.setAttribute("rx", "2")
    g.append(el)
  }
  return g
}

interface MutableRectBox {
  left: number
  top: number
  right: number
  bottom: number
}

function isTextOrCdataNode(node: Node | null): node is Text {
  return node !== null && (node.nodeType === 3 || node.nodeType === 4)
}

function isNodeSelfOrAncestor(candidate: Node, target: Node): boolean {
  return (
    candidate === target ||
    (typeof candidate.contains === "function" && candidate.contains(target))
  )
}

function isNodeInExcludedAncestor(
  doc: Document,
  node: Node,
  rangeRoot: Node
): boolean {
  let current: Node | null = node
  while (current !== null && current !== doc) {
    if (isElementNode(current)) {
      const tag =
        current.localName?.toLowerCase() ?? current.nodeName.toLowerCase()
      if (EXCLUDED_SUBTREE_TAGS.has(tag)) {
        return true
      }
      if (
        RUBY_ANNOTATION_TAGS.has(tag) &&
        !isNodeSelfOrAncestor(current, rangeRoot)
      ) {
        return true
      }
      if (isElementDisplayNone(doc, current)) {
        return true
      }
    }
    current = current.parentNode
  }
  return false
}

function toDomRect(box: {
  readonly left: number
  readonly top: number
  readonly right: number
  readonly bottom: number
}): DOMRect {
  const width = Math.max(0, box.right - box.left)
  const height = Math.max(0, box.bottom - box.top)
  return {
    left: box.left,
    top: box.top,
    right: box.right,
    bottom: box.bottom,
    width,
    height,
    x: box.left,
    y: box.top,
    toJSON: () => ({}),
  }
}

function toDomRectList(rects: readonly DOMRect[]): DOMRectList {
  const list = [...rects] as DOMRect[] & {
    item(index: number): DOMRect | null
  }
  list.item = (index: number) => list[index] ?? null
  return list as unknown as DOMRectList
}

function shouldMergeBoxesOnSameLine(
  a: MutableRectBox,
  b: MutableRectBox,
  isVertical: boolean
): boolean {
  if (isVertical) {
    return (
      Math.abs(a.left - b.left) <= LINE_CROSS_AXIS_TOLERANCE_PX &&
      Math.abs(a.right - b.right) <= LINE_CROSS_AXIS_TOLERANCE_PX &&
      Math.max(a.top, b.top) <=
        Math.min(a.bottom, b.bottom) + LINE_INLINE_GAP_TOLERANCE_PX
    )
  }
  return (
    Math.abs(a.top - b.top) <= LINE_CROSS_AXIS_TOLERANCE_PX &&
    Math.abs(a.bottom - b.bottom) <= LINE_CROSS_AXIS_TOLERANCE_PX &&
    Math.max(a.left, b.left) <=
      Math.min(a.right, b.right) + LINE_INLINE_GAP_TOLERANCE_PX
  )
}

export function mergeHighlightLineRects(
  rawRects: readonly DOMRectReadOnly[],
  writingMode?: string
): DOMRect[] {
  const boxes: MutableRectBox[] = []
  for (const rect of rawRects) {
    if (
      !Number.isFinite(rect.left) ||
      !Number.isFinite(rect.top) ||
      !Number.isFinite(rect.width) ||
      !Number.isFinite(rect.height) ||
      rect.width <= 0 ||
      rect.height <= 0
    ) {
      continue
    }
    const right = Number.isFinite(rect.right)
      ? rect.right
      : rect.left + rect.width
    const bottom = Number.isFinite(rect.bottom)
      ? rect.bottom
      : rect.top + rect.height
    boxes.push({
      left: rect.left,
      top: rect.top,
      right,
      bottom,
    })
  }

  if (boxes.length === 0) return []

  const isVertical =
    writingMode === "vertical-rl" || writingMode === "vertical-lr"

  const merged: MutableRectBox[] = []
  for (const candidate of boxes) {
    let combined: MutableRectBox = { ...candidate }
    for (let i = merged.length - 1; i >= 0; i--) {
      const existing = merged[i]!
      if (shouldMergeBoxesOnSameLine(combined, existing, isVertical)) {
        combined = {
          left: Math.min(combined.left, existing.left),
          top: Math.min(combined.top, existing.top),
          right: Math.max(combined.right, existing.right),
          bottom: Math.max(combined.bottom, existing.bottom),
        }
        merged.splice(i, 1)
      }
    }
    merged.push(combined)
  }

  return merged.map((box) => toDomRect(box))
}

/**
 * Collects client rects across text/CDATA nodes inside `range` rather than
 * calling `range.getClientRects()` directly on element boundaries or letting
 * `foliate-js`'s `#splitRangeByParagraph` filter to `<p>` tags only.
 *
 * This avoids two bugs on multi-block EPUB selections:
 * 1. Non-`<p>` blocks (e.g. `<aside>`, `<li>`, `<blockquote>`, headings) are
 *    preserved alongside `<p>` blocks.
 * 2. Fully selected inline wrappers (e.g. `<p><span class="calibre10">...</span></p>`)
 *    do not emit duplicate element + text rects.
 */
export function collectHighlightRangeRects(
  doc: Document,
  range: Range,
  writingMode?: string
): DOMRect[] {
  if (range.collapsed) return []

  const startContainer = range.startContainer
  const endContainer = range.endContainer
  const root = range.commonAncestorContainer
  if (!startContainer || !endContainer || !root) return []
  if (!doc.contains(startContainer) || !doc.contains(endContainer)) {
    return []
  }

  if (startContainer === endContainer && isTextOrCdataNode(startContainer)) {
    if (isNodeInExcludedAncestor(doc, startContainer, root)) {
      return []
    }
    const rawRects = Array.from(range.getClientRects?.() ?? [])
    return mergeHighlightLineRects(rawRects, writingMode)
  }

  if (isNodeInExcludedAncestor(doc, root, root)) {
    return []
  }

  const rawRects: DOMRectReadOnly[] = []
  const walker = doc.createTreeWalker(
    root,
    NodeFilter.SHOW_ELEMENT |
      NodeFilter.SHOW_TEXT |
      NodeFilter.SHOW_CDATA_SECTION,
    {
      acceptNode(node: Node): number {
        if (isElementNode(node)) {
          const tag =
            node.localName?.toLowerCase() ?? node.nodeName.toLowerCase()
          if (EXCLUDED_SUBTREE_TAGS.has(tag)) {
            return NodeFilter.FILTER_REJECT
          }
          if (
            RUBY_ANNOTATION_TAGS.has(tag) &&
            !isNodeSelfOrAncestor(node, root)
          ) {
            return NodeFilter.FILTER_REJECT
          }
          if (isElementDisplayNone(doc, node)) {
            return NodeFilter.FILTER_REJECT
          }
          return NodeFilter.FILTER_SKIP
        }
        return NodeFilter.FILTER_ACCEPT
      },
    }
  )

  for (
    let node = walker.nextNode();
    node !== null;
    node = walker.nextNode()
  ) {
    if (!isTextOrCdataNode(node)) continue
    if (typeof range.comparePoint === "function") {
      try {
        if (range.comparePoint(node, 0) > 0) {
          break
        }
      } catch {
        // Ignore detached node comparisons.
      }
    }
    if (!range.intersectsNode(node)) continue

    const len = node.nodeValue?.length ?? 0
    if (len === 0) continue

    const startOffset =
      node === startContainer
        ? Math.min(Math.max(0, range.startOffset), len)
        : 0
    const endOffset =
      node === endContainer ? Math.min(Math.max(0, range.endOffset), len) : len
    if (endOffset <= startOffset) continue

    const subRange = doc.createRange()
    subRange.setStart(node, startOffset)
    subRange.setEnd(node, endOffset)
    for (const rect of Array.from(subRange.getClientRects())) {
      rawRects.push(rect)
    }
  }

  return mergeHighlightLineRects(rawRects, writingMode)
}

function computeBoundingRectFromList(
  rects: readonly DOMRect[],
  fallbackRange: Range
): DOMRect {
  if (rects.length === 0) {
    try {
      return fallbackRange.getBoundingClientRect()
    } catch {
      return toDomRect({ left: 0, top: 0, right: 0, bottom: 0 })
    }
  }
  let left = Infinity
  let top = Infinity
  let right = -Infinity
  let bottom = -Infinity
  for (const rect of rects) {
    if (rect.left < left) left = rect.left
    if (rect.top < top) top = rect.top
    if (rect.right > right) right = rect.right
    if (rect.bottom > bottom) bottom = rect.bottom
  }
  return toDomRect({ left, top, right, bottom })
}

/**
 * Wraps a DOM `Range` for `foliate-js`'s `Overlayer` so `#splitRangeByParagraph`
 * sees a leaf `Text` sentinel as `commonAncestorContainer` (no `querySelectorAll`)
 * and delegates rect computation to `collectHighlightRangeRects` on both `add`
 * and `redraw` (including resize/reflow redraws initiated inside `foliate-js`).
 */
function createOverlayRangeTarget(
  doc: Document,
  range: Range,
  leafAncestorSentinel: Text
): Range {
  const readRects = (): DOMRect[] =>
    collectHighlightRangeRects(doc, range, detectHighlightWritingMode(doc))

  const target = {
    commonAncestorContainer: leafAncestorSentinel,
    getClientRects: (): DOMRectList => toDomRectList(readRects()),
    getBoundingClientRect: (): DOMRect =>
      computeBoundingRectFromList(readRects(), range),
  }
  return target as unknown as Range
}

export function measureTargetVerticalBounds(
  target: Range | Element
): { readonly top: number; readonly bottom: number } | null {
  const rects = target.getClientRects?.()
  let minTop = Infinity
  let maxBottom = -Infinity
  if (rects && rects.length > 0) {
    for (const rect of Array.from(rects)) {
      if (rect.width <= 0 && rect.height <= 0) continue
      if (rect.top < minTop) minTop = rect.top
      if (rect.bottom > maxBottom) maxBottom = rect.bottom
    }
  }
  if (!Number.isFinite(minTop) || !Number.isFinite(maxBottom)) {
    const bounding = target.getBoundingClientRect?.()
    if (!bounding || (bounding.width <= 0 && bounding.height <= 0)) {
      return null
    }
    return { top: bounding.top, bottom: bounding.bottom }
  }
  return { top: minTop, bottom: maxBottom }
}

function parseTimestampMs(raw: string): number {
  const parsed = Date.parse(raw)
  return Number.isFinite(parsed) ? parsed : Number.NaN
}

/**
 * Ascending by `updated_at` so the most recently modified highlight is added to
 * `Overlayer` last (renders on top and wins `Overlayer.hitTest` reverse scan).
 */
export function compareHighlightRecencyAsc(
  a: HighlightItem,
  b: HighlightItem
): number {
  const updatedA = parseTimestampMs(a.updated_at)
  const updatedB = parseTimestampMs(b.updated_at)
  if (
    Number.isFinite(updatedA) &&
    Number.isFinite(updatedB) &&
    updatedA !== updatedB
  ) {
    return updatedA - updatedB
  }
  const updatedCmp = a.updated_at.localeCompare(b.updated_at)
  if (updatedCmp !== 0) return updatedCmp

  const createdA = parseTimestampMs(a.created_at)
  const createdB = parseTimestampMs(b.created_at)
  if (
    Number.isFinite(createdA) &&
    Number.isFinite(createdB) &&
    createdA !== createdB
  ) {
    return createdA - createdB
  }
  const createdCmp = a.created_at.localeCompare(b.created_at)
  if (createdCmp !== 0) return createdCmp

  return a.id.localeCompare(b.id)
}

export function detectHighlightWritingMode(doc: Document): string | undefined {
  const targets = [doc.body, doc.documentElement].filter(
    (el): el is HTMLElement => el !== null
  )
  for (const target of targets) {
    const mode = doc.defaultView?.getComputedStyle?.(target)?.writingMode
    if (mode === "vertical-rl" || mode === "vertical-lr") {
      return mode
    }
  }
  return undefined
}

export function resolveHighlightDrawSpec(
  appearance: HighlightAppearance,
  writingMode?: string
): HighlightDrawSpec {
  const color = toOpaqueHexColor(
    appearance.color,
    getDefaultHighlightStyleColor(appearance.style)
  )
  switch (appearance.style) {
    case "highlight":
      return {
        draw: drawTranslucentHighlight,
        options: { color, padding: 1 },
      }
    case "underline":
      return {
        draw: Overlayer.underline,
        options: { color, width: 2, padding: 1, writingMode },
      }
    case "wavy_underline":
      return {
        draw: Overlayer.squiggly,
        options: { color, width: 1.75, padding: 1, writingMode },
      }
    case "strikethrough":
      return {
        draw: Overlayer.strikethrough,
        options: { color, width: 2, writingMode },
      }
  }
}

export interface OverlayerLike {
  readonly element?: SVGSVGElement | undefined
  add<TOptions = Record<string, unknown>>(
    key: string,
    range: Range | ((root: Node) => Range),
    draw: OverlayerDrawFn<TOptions>,
    options?: TOptions | undefined
  ): void
  remove(key: string): void
  redraw(): void
  hitTest(point: { x: number; y: number }): [string, Range] | []
}

export function isOverlayerLike(value: unknown): value is OverlayerLike {
  if (typeof value !== "object" || value === null) return false
  const candidate = value as Partial<OverlayerLike>
  return (
    typeof candidate.add === "function" &&
    typeof candidate.remove === "function" &&
    typeof candidate.redraw === "function" &&
    typeof candidate.hitTest === "function"
  )
}

interface MountedSectionOverlay {
  readonly index: number
  readonly hrefKey: string
  readonly doc: Document
  readonly leafAncestorSentinel: Text
  overlayer: OverlayerLike | null
  ownsOverlayerElement: boolean
  readonly renderedKeys: Set<string>
}

export class SectionHighlightOverlayRegistry {
  private readonly sections = new Map<number, MountedSectionOverlay>()
  private readonly resolver: CanonicalCfiResolver

  constructor(resolver: CanonicalCfiResolver) {
    this.resolver = resolver
  }

  mountSection(index: number, rawHref: string, doc: Document): void {
    const existing = this.sections.get(index)
    if (existing && existing.doc === doc) return
    if (existing) {
      this.unmountSection(index)
    }
    this.sections.set(index, {
      index,
      hrefKey: normalizeEpubHrefKey(rawHref),
      doc,
      leafAncestorSentinel: doc.createTextNode(""),
      overlayer: null,
      ownsOverlayerElement: false,
      renderedKeys: new Set(),
    })
  }

  attachOverlayer(
    index: number,
    overlayer: OverlayerLike,
    ownsOverlayerElement: boolean,
    items: readonly HighlightItem[]
  ): void {
    const entry = this.sections.get(index)
    if (!entry) return
    if (entry.overlayer === overlayer) {
      this.syncEntry(entry, items)
      return
    }
    if (entry.overlayer && entry.ownsOverlayerElement) {
      entry.overlayer.element?.remove()
    }
    entry.overlayer = overlayer
    entry.ownsOverlayerElement = ownsOverlayerElement
    entry.renderedKeys.clear()
    this.syncEntry(entry, items)
  }

  hasOverlayer(index: number): boolean {
    return this.sections.get(index)?.overlayer != null
  }

  hasSection(index: number, doc: Document): boolean {
    const entry = this.sections.get(index)
    return entry !== undefined && entry.doc === doc
  }

  unmountSection(index: number): void {
    const entry = this.sections.get(index)
    if (!entry) return
    if (entry.overlayer) {
      for (const key of entry.renderedKeys) {
        try {
          entry.overlayer.remove(key)
        } catch {
          // Ignore teardown removal error.
        }
      }
      if (entry.ownsOverlayerElement) {
        entry.overlayer.element?.remove()
      }
    }
    entry.renderedKeys.clear()
    this.sections.delete(index)
  }

  syncAll(items: readonly HighlightItem[]): void {
    for (const entry of this.sections.values()) {
      if (entry.overlayer) {
        this.syncEntry(entry, items)
      }
    }
  }

  syncSection(index: number, items: readonly HighlightItem[]): void {
    const entry = this.sections.get(index)
    if (!entry || !entry.overlayer) return
    this.syncEntry(entry, items)
  }

  redrawFallbackOverlayers(): void {
    for (const entry of this.sections.values()) {
      if (entry.overlayer && entry.ownsOverlayerElement) {
        try {
          entry.overlayer.redraw()
        } catch {
          // Ignore layout redraw errors on detached frames.
        }
      }
    }
  }

  hitTest(
    index: number,
    point: { readonly x: number; readonly y: number }
  ): { readonly highlightId: string; readonly range: Range } | null {
    const entry = this.sections.get(index)
    if (!entry?.overlayer) return null
    const hit = entry.overlayer.hitTest({ x: point.x, y: point.y })
    if (!Array.isArray(hit) || hit.length < 2) return null
    const [key, range] = hit
    if (typeof key !== "string" || !range) return null
    return { highlightId: key, range }
  }

  clear(): void {
    for (const index of [...this.sections.keys()]) {
      this.unmountSection(index)
    }
  }

  private syncEntry(
    entry: MountedSectionOverlay,
    allHighlights: readonly HighlightItem[]
  ): void {
    const overlayer = entry.overlayer
    if (!overlayer) return

    for (const key of entry.renderedKeys) {
      try {
        overlayer.remove(key)
      } catch {
        // Ignore removal error if DOM was recycled.
      }
    }
    entry.renderedKeys.clear()

    if (!entry.hrefKey) return
    const writingMode = detectHighlightWritingMode(entry.doc)
    const sectionItems = allHighlights
      .filter(
        (item) =>
          item.locator.kind === "epub" &&
          normalizeEpubHrefKey(item.locator.href) === entry.hrefKey
      )
      .sort(compareHighlightRecencyAsc)

    for (const item of sectionItems) {
      if (item.locator.kind !== "epub") continue
      const range = this.resolver.canonicalCfiToRange(
        entry.doc,
        item.locator.target.cfi
      )
      if (!range) continue

      const rangeTarget = createOverlayRangeTarget(
        entry.doc,
        range,
        entry.leafAncestorSentinel
      )
      const { draw, options } = resolveHighlightDrawSpec(
        item.appearance,
        writingMode
      )
      try {
        overlayer.add(item.id, rangeTarget, draw, options)
        entry.renderedKeys.add(item.id)
      } catch {
        // Ignore transient range measurement errors during layout transitions.
      }
    }
  }
}

export function createDocumentFallbackOverlayer(doc: Document): Overlayer {
  const overlayer = new Overlayer(doc)
  const host = doc.body ?? doc.documentElement
  if (host) {
    if (
      host instanceof HTMLElement &&
      doc.defaultView?.getComputedStyle?.(host)?.position === "static"
    ) {
      host.style.position = "relative"
    }
    Object.assign(overlayer.element.style, {
      position: "absolute",
      inset: "0",
      width: "100%",
      height: "100%",
      pointerEvents: "none",
      zIndex: "2",
    })
    host.appendChild(overlayer.element)
  }
  return overlayer
}
