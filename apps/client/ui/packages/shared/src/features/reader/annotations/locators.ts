import type { BookmarkItem } from "../contracts/annotations"
import type {
  BookNavigationData,
  BookmarkLocator,
  HighlightLocator,
  NavigationLocator,
  PdfDest,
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
  const withoutFragment = trimmed.split("#")[0]?.split("?")[0] ?? ""
  const segments: string[] = []
  for (const seg of withoutFragment.split("/")) {
    if (seg === "" || seg === ".") continue
    if (seg === "..") {
      segments.pop()
      continue
    }
    segments.push(seg)
  }
  return segments.join("/")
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

export function findMatchingBookmark(
  bookmarks: readonly BookmarkItem[],
  relocation: RelocationSnapshot | null | undefined
): BookmarkItem | null {
  if (!relocation) return null
  const candidate = relocationToBookmarkLocator(relocation)
  if (!candidate) return null
  return (
    bookmarks.find((item) => bookmarkLocatorsEqual(item.locator, candidate)) ??
    null
  )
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
