import { Overlayer, type OverlayerDrawFn, type OverlayerRect } from "foliate-js/overlayer.js"
import {
  HIGHLIGHT_FILL_OPACITY,
  getDefaultHighlightStyleColor,
  toOpaqueHexColor,
} from "../../annotations/palette"
import { normalizeEpubHrefKey } from "../../annotations/locators"
import type { HighlightAppearance, HighlightItem } from "../../contracts/annotations"
import type { CanonicalCfiResolver } from "./canonical-cfi"

export { Overlayer }

const SVG_NS = "http://www.w3.org/2000/svg"

export interface HighlightDrawSpec {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  readonly draw: OverlayerDrawFn<any>
  readonly options: Record<string, unknown>
}

/**
 * Translucent fill (`fill-opacity: 0.34`) for `highlight` so underlying text
 * remains crisp on light and dark surfaces, while underline/wavy/strikethrough
 * use 100% opaque `#RRGGBB` strokes.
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
  g.setAttribute("fill-opacity", String(HIGHLIGHT_FILL_OPACITY))
  g.style.mixBlendMode = "normal"

  for (const { left, top, height, width } of rects) {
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

      const { draw, options } = resolveHighlightDrawSpec(
        item.appearance,
        writingMode
      )
      try {
        overlayer.add(item.id, range, draw, options)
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
