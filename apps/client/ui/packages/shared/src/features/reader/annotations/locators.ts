import type {
  ReaderRenderMode,
  TelemetryEpubPointTarget,
  TelemetryNavigationLocator,
  TelemetryPayload,
  TelemetryPdfDestination,
} from "@shiro/ui-shared/lib/types"
import type {
  BookmarkItem,
  HighlightAppearance,
  HighlightItem,
  SectionFilterParams,
} from "../contracts/annotations"
import type {
  BookNavigationData,
  BookmarkLocator,
  HighlightLocator,
  NavigationLocator,
  NormalizedRect,
  PdfDest,
  PdfSelectionTarget,
  RelocationSnapshot,
} from "../contracts/engine"

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.min(1, Math.max(0, value))
}

/**
 * Mirrors backend `EpubResourcePath::normalize` for consistent section key matching
 * between runtime spine hrefs and persisted EPUB bookmark/highlight locators.
 */
export function normalizeEpubHrefKey(rawHref: string): string {
  const trimmed = rawHref.trim().replace(/\\/g, "/")
  if (trimmed.length === 0) return ""
  const withoutFragment = (trimmed.split("#")[0]?.split("?")[0] ?? "").trim()
  const segments: string[] = []
  for (const seg of withoutFragment.split("/")) {
    if (seg === "" || seg === ".") continue
    if (seg === "..") {
      segments.pop()
      continue
    }
    segments.push(seg)
  }
  return segments.join("/").trim()
}

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    const code = value.charCodeAt(i)
    if (code <= 0x1f || (code >= 0x7f && code <= 0x9f)) {
      return true
    }
  }
  return false
}

function findUnescapedCommas(input: string): number[] {
  const indices: number[] = []
  let escaped = false
  for (let i = 0; i < input.length; i += 1) {
    const ch = input[i]
    if (escaped) {
      escaped = false
    } else if (ch === "^") {
      escaped = true
    } else if (ch === ",") {
      indices.push(i)
    }
  }
  return indices
}

function normalizeTelemetryPointCfi(rawCfi: string): string | null {
  const trimmed = rawCfi.trim()
  let inner: string
  if (trimmed.startsWith("epubcfi(") && trimmed.endsWith(")")) {
    inner = trimmed.slice("epubcfi(".length, -1)
  } else if (trimmed.startsWith("/")) {
    inner = trimmed
  } else {
    return null
  }

  if (
    !inner.startsWith("/") ||
    inner.length < 2 ||
    inner.trim() !== inner ||
    hasControlChars(inner)
  ) {
    return null
  }

  const commas = findUnescapedCommas(inner)
  if (commas.length === 0) {
    return trimmed
  }
  if (commas.length === 2) {
    const parent = inner.slice(0, commas[0]!)
    const start = inner.slice(commas[0]! + 1, commas[1]!)
    const end = inner.slice(commas[1]! + 1)
    if (
      parent.startsWith("/") &&
      parent.length >= 2 &&
      start.length > 0 &&
      end.length > 0
    ) {
      const collapsedInner = `${parent}${start}`
      if (
        collapsedInner.startsWith("/") &&
        collapsedInner.length >= 2 &&
        collapsedInner.trim() === collapsedInner &&
        !hasControlChars(collapsedInner) &&
        findUnescapedCommas(collapsedInner).length === 0
      ) {
        return `epubcfi(${collapsedInner})`
      }
    }
  }
  return null
}

function finiteOrNull(value: number | null | undefined): number | null {
  return typeof value === "number" && Number.isFinite(value) ? value : null
}

export function toTelemetryNavigationLocator(
  locator: NavigationLocator,
  unitOffset?: number
): TelemetryNavigationLocator | null {
  if (locator.kind === "pdf") {
    if (!Number.isFinite(locator.page_index) || locator.page_index < 0) {
      return null
    }
    const page_index = Math.min(0xffffffff, Math.trunc(locator.page_index))
    const t = locator.target
    let destination: TelemetryPdfDestination
    if (t.kind === "page_only" || t.kind === "fit_page") {
      destination = { kind: t.kind, page_index }
    } else if (t.kind === "fit_h") {
      destination = {
        kind: "fit_h",
        page_index,
        top: finiteOrNull(t.top),
      }
    } else {
      destination = {
        kind: "xyz",
        page_index,
        left: finiteOrNull(t.left),
        top: finiteOrNull(t.top),
        zoom: finiteOrNull(t.zoom),
      }
    }
    return { format: "pdf", destination }
  }

  const resourcePath = normalizeEpubHrefKey(locator.href)
  if (!resourcePath || hasControlChars(resourcePath)) {
    return null
  }

  let fragment: string | null = null
  if (locator.target.kind === "fragment") {
    const candidate = locator.target.fragment.trim().replace(/^#+/, "").trim()
    if (
      candidate.length > 0 &&
      !candidate.includes("#") &&
      !hasControlChars(candidate)
    ) {
      fragment = candidate
    }
  }

  let target: TelemetryEpubPointTarget = {
    kind: "unit_offset",
    value: clamp01(unitOffset ?? 0),
  }
  if (locator.target.kind === "cfi") {
    const pointCfi = normalizeTelemetryPointCfi(locator.target.cfi)
    if (pointCfi !== null) {
      target = { kind: "cfi", value: pointCfi }
    }
  }

  return {
    format: "epub",
    resource_path: resourcePath,
    fragment,
    target,
  }
}

export function buildProgressSamplePayload(params: {
  readonly locator: NavigationLocator
  readonly sectionIndex?: number | null | undefined
  readonly progression: number
  readonly unitOffset?: number | undefined
  readonly renderMode: ReaderRenderMode
  readonly isClosingFlush: boolean
}): TelemetryPayload | null {
  const locator = toTelemetryNavigationLocator(params.locator, params.unitOffset)
  if (!locator) return null
  const chapter_index =
    typeof params.sectionIndex === "number" &&
    Number.isInteger(params.sectionIndex) &&
    params.sectionIndex >= 0 &&
    params.sectionIndex <= 0xffffffff
      ? params.sectionIndex
      : null
  return {
    stream: "progress_sample",
    data: {
      locator,
      chapter_index,
      progression: clamp01(params.progression),
      visible_start_offset: null,
      visible_end_offset: null,
      render_mode: params.renderMode,
      is_closing_flush: params.isClosingFlush,
    },
  }
}

export function relocationToBookmarkLocator(
  relocation: RelocationSnapshot
): BookmarkLocator | null {
  const { locator } = relocation
  if (locator.kind === "pdf") {
    return {
      kind: "pdf",
      page_index: locator.page_index,
      target: locator.target,
    }
  }
  const href = normalizeEpubHrefKey(locator.href)
  if (!href) return null

  if (locator.target.kind === "cfi") {
    return {
      kind: "epub",
      spine_index: locator.spine_index,
      href,
      target: { kind: "cfi", cfi: locator.target.cfi },
    }
  }
  return {
    kind: "epub",
    spine_index: locator.spine_index,
    href,
    target: { kind: "unit_offset", offset: clamp01(relocation.unitOffset ?? 0) },
  }
}

function pdfDestEqual(a: PdfDest, b: PdfDest): boolean {
  if (a.kind !== b.kind) return false
  if (a.kind === "page_only" || a.kind === "fit_page") return true
  if (a.kind === "fit_h" && b.kind === "fit_h") {
    return a.top === b.top && a.normalized_top === b.normalized_top
  }
  if (a.kind === "xyz" && b.kind === "xyz") {
    return (
      a.left === b.left &&
      a.top === b.top &&
      a.zoom === b.zoom &&
      a.normalized_top === b.normalized_top
    )
  }
  return false
}

export function bookmarkLocatorsEqual(
  a: BookmarkLocator,
  b: BookmarkLocator
): boolean {
  if (a.kind !== b.kind) return false
  if (a.kind === "pdf" && b.kind === "pdf") {
    return a.page_index === b.page_index && pdfDestEqual(a.target, b.target)
  }
  if (a.kind === "epub" && b.kind === "epub") {
    if (normalizeEpubHrefKey(a.href) !== normalizeEpubHrefKey(b.href)) {
      return false
    }
    if (a.target.kind !== b.target.kind) return false
    if (a.target.kind === "cfi" && b.target.kind === "cfi") {
      return a.target.cfi.trim() === b.target.cfi.trim()
    }
    if (a.target.kind === "unit_offset" && b.target.kind === "unit_offset") {
      return Math.abs(a.target.offset - b.target.offset) <= 1e-6
    }
  }
  return false
}

export function findMatchingBookmarks(
  bookmarks: readonly BookmarkItem[],
  target: BookmarkLocator
): readonly BookmarkItem[] {
  return bookmarks.filter((item) =>
    bookmarkLocatorsEqual(item.locator, target)
  )
}

export function findMatchingBookmark(
  bookmarks: readonly BookmarkItem[],
  relocation: RelocationSnapshot | null | undefined
): BookmarkItem | null {
  if (!relocation) return null
  const candidate = relocationToBookmarkLocator(relocation)
  if (!candidate) return null
  return findMatchingBookmarks(bookmarks, candidate)[0] ?? null
}

export function isSameRelocationPosition(
  prev: RelocationSnapshot | null | undefined,
  next: RelocationSnapshot
): boolean {
  if (!prev) return false
  if (prev.sectionIndex !== next.sectionIndex) return false
  if (
    (prev.pageStats?.current ?? null) !== (next.pageStats?.current ?? null) ||
    (prev.pageStats?.total ?? null) !== (next.pageStats?.total ?? null)
  ) {
    return false
  }
  if (Math.abs(prev.fraction - next.fraction) > 0.002) {
    return false
  }
  if (
    prev.unitOffset !== undefined &&
    next.unitOffset !== undefined &&
    Math.abs(prev.unitOffset - next.unitOffset) > 0.002
  ) {
    return false
  }
  return true
}

export function highlightLocatorToNavigationLocator(
  locator: HighlightLocator
): NavigationLocator {
  if (locator.kind === "pdf") {
    return {
      kind: "pdf",
      page_index: locator.page_index,
      target: { kind: "page_only" },
    }
  }
  return {
    kind: "epub",
    spine_index: locator.spine_index,
    href: locator.href,
    target: { kind: "cfi", cfi: locator.target.cfi },
  }
}

export function resolveChapterTitleForLocator(
  navigation: BookNavigationData | null | undefined,
  locator: BookmarkLocator | HighlightLocator
): string | null {
  if (!navigation || navigation.toc.length === 0) return null
  if (locator.kind === "pdf") {
    let matched: string | null = null
    for (const node of navigation.toc) {
      if (node.unit_index === locator.page_index) {
        matched = node.title
      }
    }
    return matched
  }
  const targetHref = normalizeEpubHrefKey(locator.href)
  let matchedByHref: string | null = null
  let matchedByIndex: string | null = null
  for (const node of navigation.toc) {
    if (
      node.locator?.kind === "epub" &&
      normalizeEpubHrefKey(node.locator.href) === targetHref
    ) {
      matchedByHref = node.title
    }
    if (locator.spine_index !== null && node.unit_index === locator.spine_index) {
      matchedByIndex = node.title
    }
  }
  return matchedByHref ?? matchedByIndex
}

function normalizedRectsEqual(
  a: readonly NormalizedRect[],
  b: readonly NormalizedRect[]
): boolean {
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    const ra = a[i]
    const rb = b[i]
    if (!ra || !rb) return false
    if (
      ra.left !== rb.left ||
      ra.top !== rb.top ||
      ra.width !== rb.width ||
      ra.height !== rb.height
    ) {
      return false
    }
  }
  return true
}

function pdfSelectionTargetsEqual(
  a: PdfSelectionTarget,
  b: PdfSelectionTarget
): boolean {
  if (!normalizedRectsEqual(a.rects, b.rects)) return false
  if (a.extra_pages.length !== b.extra_pages.length) return false
  for (let i = 0; i < a.extra_pages.length; i++) {
    const ea = a.extra_pages[i]
    const eb = b.extra_pages[i]
    if (!ea || !eb) return false
    if (
      ea.page_index !== eb.page_index ||
      !normalizedRectsEqual(ea.rects, eb.rects)
    ) {
      return false
    }
  }
  return true
}

export function normalizeHighlightLocatorValue(
  locator: HighlightLocator
): HighlightLocator {
  if (locator.kind === "epub") {
    const href = normalizeEpubHrefKey(locator.href)
    return {
      kind: "epub",
      spine_index: locator.spine_index,
      href: href || locator.href,
      target: { cfi: locator.target.cfi.trim() },
    }
  }
  return locator
}

export function highlightLocatorsEqual(
  a: HighlightLocator,
  b: HighlightLocator
): boolean {
  if (a.kind !== b.kind) return false
  if (a.kind === "pdf" && b.kind === "pdf") {
    return (
      a.page_index === b.page_index &&
      pdfSelectionTargetsEqual(a.target, b.target)
    )
  }
  if (a.kind === "epub" && b.kind === "epub") {
    return (
      (a.spine_index ?? null) === (b.spine_index ?? null) &&
      normalizeEpubHrefKey(a.href) === normalizeEpubHrefKey(b.href) &&
      a.target.cfi.trim() === b.target.cfi.trim()
    )
  }
  return false
}

export function normalizeHighlightAppearanceValue(
  appearance: HighlightAppearance
): HighlightAppearance {
  const rawColor = appearance.color ?? null
  if (rawColor === null) {
    return { style: appearance.style, color: null }
  }
  const trimmed = rawColor.trim()
  if (/^#[0-9A-Fa-f]{6}$/.test(trimmed)) {
    return { style: appearance.style, color: `${trimmed.toUpperCase()}FF` }
  }
  if (/^#[0-9A-Fa-f]{8}$/.test(trimmed)) {
    return { style: appearance.style, color: trimmed.toUpperCase() }
  }
  return { style: appearance.style, color: trimmed }
}

export function highlightAppearancesEqual(
  a: HighlightAppearance,
  b: HighlightAppearance
): boolean {
  if (a.style !== b.style) return false
  const na = normalizeHighlightAppearanceValue(a)
  const nb = normalizeHighlightAppearanceValue(b)
  return (na.color ?? null) === (nb.color ?? null)
}

export function findMatchingHighlight(
  highlights: readonly HighlightItem[],
  locator: HighlightLocator,
  appearance: HighlightAppearance
): HighlightItem | null {
  return (
    highlights.find(
      (item) =>
        highlightLocatorsEqual(item.locator, locator) &&
        highlightAppearancesEqual(item.appearance, appearance)
    ) ?? null
  )
}

export function aggregateOverlappingSpansByStyle(
  highlights: readonly HighlightItem[]
): readonly HighlightItem[] {
  const aggregated: HighlightItem[] = []
  for (const item of highlights) {
    const alreadyRepresented = aggregated.some(
      (existing) =>
        existing.id === item.id ||
        (highlightLocatorsEqual(existing.locator, item.locator) &&
          highlightAppearancesEqual(existing.appearance, item.appearance))
    )
    if (!alreadyRepresented) {
      aggregated.push(item)
    }
  }
  return aggregated
}

export function filterSectionHighlights(
  highlights: readonly HighlightItem[],
  section: SectionFilterParams
): HighlightItem[] {
  if (section.href !== undefined) {
    const hrefKey = normalizeEpubHrefKey(section.href)
    if (!hrefKey) return []
    return highlights.filter(
      (item) =>
        item.locator.kind === "epub" &&
        normalizeEpubHrefKey(item.locator.href) === hrefKey
    )
  }
  if (section.pageIndex !== undefined) {
    const pageIndex = section.pageIndex
    return highlights.filter(
      (item) =>
        item.locator.kind === "pdf" &&
        (item.locator.page_index === pageIndex ||
          item.locator.target.extra_pages.some(
            (extra) => extra.page_index === pageIndex
          ))
    )
  }
  return [...highlights]
}
