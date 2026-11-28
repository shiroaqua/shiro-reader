import { useEffect, useSyncExternalStore } from "react"
import {
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  readerBridge,
  type ReaderBridge,
} from "@shiro/ui-shared/api/reader-bridge"
import { isCommandErrorPayload } from "@shiro/ui-shared/api/tauri-bridge"
import type {
  BookmarkItem,
  CreateHighlightInput,
  HighlightAppearance,
  HighlightItem,
} from "../contracts/annotations"
import type { RelocationSnapshot } from "../contracts/engine"
import {
  findMatchingBookmark,
  normalizeEpubHrefKey,
  relocationToBookmarkLocator,
} from "./locators"

export interface BookAnnotationsSnapshot {
  readonly bookmarks: readonly BookmarkItem[]
  readonly highlights: readonly HighlightItem[]
}

const EMPTY_SNAPSHOT: BookAnnotationsSnapshot = {
  bookmarks: [],
  highlights: [],
}

function getErrorCode(err: unknown): number | null {
  if (isCommandErrorPayload(err)) return err.code
  if (typeof err === "object" && err !== null && "payload" in err) {
    const payload = (err as { readonly payload?: unknown }).payload
    if (isCommandErrorPayload(payload)) return payload.code
  }
  if (typeof err === "object" && err !== null && "code" in err) {
    const code = (err as { readonly code?: unknown }).code
    return typeof code === "number" ? code : null
  }
  return null
}

function sortByProgressionThenCreated<
  T extends { readonly progression: number | null; readonly created_at: string },
>(items: readonly T[]): T[] {
  return [...items].sort((a, b) => {
    const pa = a.progression ?? Number.POSITIVE_INFINITY
    const pb = b.progression ?? Number.POSITIVE_INFINITY
    if (pa !== pb) return pa - pb
    return a.created_at.localeCompare(b.created_at)
  })
}

class BookAnnotationStoreController {
  private readonly snapshots = new Map<string, BookAnnotationsSnapshot>()
  private readonly listeners = new Map<string, Set<() => void>>()
  private readonly inflightBookmarks = new Map<string, Promise<readonly BookmarkItem[]>>()
  private readonly inflightHighlights = new Map<string, Promise<readonly HighlightItem[]>>()

  getSnapshot = (bookId: string): BookAnnotationsSnapshot => {
    return this.snapshots.get(bookId) ?? EMPTY_SNAPSHOT
  }

  subscribe = (bookId: string, listener: () => void): (() => void) => {
    let set = this.listeners.get(bookId)
    if (!set) {
      set = new Set()
      this.listeners.set(bookId, set)
    }
    set.add(listener)
    return () => {
      const current = this.listeners.get(bookId)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) {
        this.listeners.delete(bookId)
      }
    }
  }

  async loadBookBookmarks(
    bookId: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<readonly BookmarkItem[]> {
    const existing = this.inflightBookmarks.get(bookId)
    if (existing) return existing

    const task = bridge
      .bookBookmarksList(bookId)
      .then((list) => {
        const sorted = sortByProgressionThenCreated(list)
        this.updateBookSnapshot(bookId, (prev) => ({
          ...prev,
          bookmarks: sorted,
        }))
        return sorted
      })
      .finally(() => {
        this.inflightBookmarks.delete(bookId)
      })
    this.inflightBookmarks.set(bookId, task)
    return task
  }

  async loadBookHighlights(
    bookId: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<readonly HighlightItem[]> {
    const existing = this.inflightHighlights.get(bookId)
    if (existing) return existing

    const task = bridge
      .bookHighlightsList(bookId)
      .then((list) => {
        const sorted = sortByProgressionThenCreated(list)
        this.updateBookSnapshot(bookId, (prev) => ({
          ...prev,
          highlights: sorted,
        }))
        return sorted
      })
      .finally(() => {
        this.inflightHighlights.delete(bookId)
      })
    this.inflightHighlights.set(bookId, task)
    return task
  }

  async loadSectionHighlights(
    bookId: string,
    rawHref: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<readonly HighlightItem[]> {
    const hrefKey = normalizeEpubHrefKey(rawHref)
    if (!hrefKey) return []
    const items = await bridge.bookHighlightsList(bookId, { href: hrefKey })
    this.updateBookSnapshot(bookId, (prev) => {
      const remaining = prev.highlights.filter(
        (item) =>
          item.locator.kind !== "epub" ||
          normalizeEpubHrefKey(item.locator.href) !== hrefKey
      )
      return {
        ...prev,
        highlights: sortByProgressionThenCreated([...remaining, ...items]),
      }
    })
    return items
  }

  async toggleBookmark(
    bookId: string,
    relocation: RelocationSnapshot,
    bridge: ReaderBridge = readerBridge
  ): Promise<BookmarkItem | null> {
    const current = this.getSnapshot(bookId)
    const matched = findMatchingBookmark(current.bookmarks, relocation)
    if (matched) {
      await this.deleteBookmark(bookId, matched.id, bridge)
      return null
    }
    const locator = relocationToBookmarkLocator(relocation)
    if (!locator) return null

    try {
      const created = await bridge.bookBookmarkCreate({
        bookId,
        locator,
        progression: relocation.fraction,
        label: null,
      })
      this.updateBookSnapshot(bookId, (prev) => ({
        ...prev,
        bookmarks: sortByProgressionThenCreated([
          ...prev.bookmarks.filter((item) => item.id !== created.id),
          created,
        ]),
      }))
      return created
    } catch (err) {
      if (getErrorCode(err) === BOOKMARK_ERROR_CODES.ALREADY_EXISTS) {
        const latest = await this.loadBookBookmarks(bookId, bridge)
        return findMatchingBookmark(latest, relocation)
      }
      throw err
    }
  }

  async updateBookmarkLabel(
    bookId: string,
    bookmarkId: string,
    rawLabel: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<BookmarkItem | null> {
    const trimmed = rawLabel.trim()
    try {
      const updated =
        trimmed.length === 0
          ? await bridge.bookBookmarkLabelClear(bookId, bookmarkId)
          : await bridge.bookBookmarkLabelChange(bookId, bookmarkId, trimmed)
      this.updateBookSnapshot(bookId, (prev) => ({
        ...prev,
        bookmarks: sortByProgressionThenCreated(
          prev.bookmarks.map((item) => (item.id === updated.id ? updated : item))
        ),
      }))
      return updated
    } catch (err) {
      if (getErrorCode(err) === BOOKMARK_ERROR_CODES.LABEL_UNCHANGED) {
        return (
          this.getSnapshot(bookId).bookmarks.find((item) => item.id === bookmarkId) ??
          null
        )
      }
      throw err
    }
  }

  async deleteBookmark(
    bookId: string,
    bookmarkId: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<void> {
    try {
      await bridge.bookBookmarkDelete(bookId, bookmarkId)
    } catch (err) {
      if (getErrorCode(err) !== BOOKMARK_ERROR_CODES.NOT_FOUND) {
        throw err
      }
    }
    this.updateBookSnapshot(bookId, (prev) => ({
      ...prev,
      bookmarks: prev.bookmarks.filter((item) => item.id !== bookmarkId),
    }))
  }

  async createHighlight(
    input: CreateHighlightInput,
    bridge: ReaderBridge = readerBridge
  ): Promise<HighlightItem> {
    const created = await bridge.bookHighlightCreate(input)
    this.updateBookSnapshot(input.bookId, (prev) => ({
      ...prev,
      highlights: sortByProgressionThenCreated([
        ...prev.highlights.filter((item) => item.id !== created.id),
        created,
      ]),
    }))
    return created
  }

  async changeHighlightAppearance(
    bookId: string,
    highlightId: string,
    appearance: HighlightAppearance,
    bridge: ReaderBridge = readerBridge
  ): Promise<HighlightItem | null> {
    try {
      const updated = await bridge.bookHighlightAppearanceChange(
        bookId,
        highlightId,
        appearance
      )
      this.updateBookSnapshot(bookId, (prev) => ({
        ...prev,
        highlights: sortByProgressionThenCreated([
          ...prev.highlights.filter(
            (item) => item.id !== highlightId && item.id !== updated.id
          ),
          updated,
        ]),
      }))
      return updated
    } catch (err) {
      if (getErrorCode(err) === HIGHLIGHT_ERROR_CODES.APPEARANCE_UNCHANGED) {
        return (
          this.getSnapshot(bookId).highlights.find((item) => item.id === highlightId) ??
          null
        )
      }
      throw err
    }
  }

  async deleteHighlight(
    bookId: string,
    highlightId: string,
    bridge: ReaderBridge = readerBridge
  ): Promise<void> {
    try {
      await bridge.bookHighlightDelete(bookId, highlightId)
    } catch (err) {
      if (getErrorCode(err) !== HIGHLIGHT_ERROR_CODES.NOT_FOUND) {
        throw err
      }
    }
    this.updateBookSnapshot(bookId, (prev) => ({
      ...prev,
      highlights: prev.highlights.filter((item) => item.id !== highlightId),
    }))
  }

  resetForTest(): void {
    this.snapshots.clear()
    this.listeners.clear()
    this.inflightBookmarks.clear()
    this.inflightHighlights.clear()
  }

  private updateBookSnapshot(
    bookId: string,
    updater: (prev: BookAnnotationsSnapshot) => BookAnnotationsSnapshot
  ): void {
    const prev = this.snapshots.get(bookId) ?? EMPTY_SNAPSHOT
    const next = updater(prev)
    this.snapshots.set(bookId, next)
    const set = this.listeners.get(bookId)
    if (!set) return
    for (const listener of set) {
      listener()
    }
  }
}

export const bookAnnotationStore = new BookAnnotationStoreController()

export function useBookAnnotations(
  bookId: string | null | undefined,
  bridge: ReaderBridge = readerBridge
): BookAnnotationsSnapshot {
  const snapshot = useSyncExternalStore(
    (listener) =>
      bookId ? bookAnnotationStore.subscribe(bookId, listener) : () => {},
    () => (bookId ? bookAnnotationStore.getSnapshot(bookId) : EMPTY_SNAPSHOT),
    () => EMPTY_SNAPSHOT
  )

  useEffect(() => {
    if (!bookId) return
    void bookAnnotationStore.loadBookBookmarks(bookId, bridge).catch(() => {})
    void bookAnnotationStore.loadBookHighlights(bookId, bridge).catch(() => {})
  }, [bookId, bridge])

  return snapshot
}

export function resetBookAnnotationStoreForTest(): void {
  bookAnnotationStore.resetForTest()
}
