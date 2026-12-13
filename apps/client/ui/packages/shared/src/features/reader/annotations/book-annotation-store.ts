import { useCallback, useSyncExternalStore } from "react"
import {
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  readerBridge,
  type ReaderBridge,
} from "@shiro/ui-shared/api/reader-bridge"
import { isCommandErrorPayload } from "@shiro/ui-shared/api/tauri-bridge"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { markRustErrorHandled } from "@shiro/ui-shared/lib/error-notifications"
import type { UUID } from "@shiro/ui-shared/lib/types"
import {
  LOADING_REGION_STATE,
  REGION_UNSUBSCRIBE_GRACE_MS,
  subscribeRegion,
  type LibraryRegionActiveState,
} from "@shiro/ui-shared/region"
import type {
  AddBookmarkInput,
  AddHighlightInput,
  BookmarkItem,
  HighlightAppearance,
  HighlightItem,
  SectionFilterParams,
} from "../contracts/annotations"
import type { RelocationSnapshot } from "../contracts/engine"
import {
  filterSectionHighlights,
  findMatchingBookmarks,
  findMatchingHighlight,
  highlightAppearancesEqual,
  highlightLocatorsEqual,
  normalizeEpubHrefKey,
  normalizeHighlightAppearanceValue,
  normalizeHighlightLocatorValue,
  relocationToBookmarkLocator,
} from "./locators"

export interface BookAnnotationsSnapshot {
  readonly bookmarks: readonly BookmarkItem[]
  readonly highlights: readonly HighlightItem[]
}

const EMPTY_SNAPSHOT: BookAnnotationsSnapshot = Object.freeze({
  bookmarks: [],
  highlights: [],
})

const NOOP_UNSUBSCRIBE = (): void => {}
const GET_EMPTY_SNAPSHOT = (): BookAnnotationsSnapshot => EMPTY_SNAPSHOT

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

function getErrorId(err: unknown): string | null {
  if (isCommandErrorPayload(err)) return err.errorId
  if (typeof err === "object" && err !== null && "payload" in err) {
    const payload = (err as { readonly payload?: unknown }).payload
    if (isCommandErrorPayload(payload)) return payload.errorId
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

function arraysShallowEqual<T>(a: readonly T[], b: readonly T[]): boolean {
  if (a === b) return true
  if (a.length !== b.length) return false
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false
  }
  return true
}

async function flushMicrotasks(ticks: number): Promise<void> {
  for (let i = 0; i < ticks; i++) {
    await Promise.resolve()
  }
}

interface PendingAdd<T> {
  item: T
  settled: boolean
}

interface PendingBookmarkPatch {
  readonly opId: number
  readonly label: string | null
  readonly updatedAt: string
  baseServerItem: BookmarkItem | undefined
  settled: boolean
  interveningMismatchSeen: boolean
}

interface PendingHighlightPatch {
  readonly opId: number
  readonly appearance: HighlightAppearance
  readonly updatedAt: string
  baseServerItem: HighlightItem | undefined
  settled: boolean
  interveningMismatchSeen: boolean
}

interface PendingRemoval<T> {
  readonly opIds: Set<number>
  baseServerItem: T | undefined
  settled: boolean
}

interface BookAnnotationEntry {
  readonly bookId: string
  readonly listeners: Set<() => void>
  activeOperationCount: number
  evictTimer: ReturnType<typeof setTimeout> | null
  unsubscribeBookmarksRegion: (() => void) | null
  unsubscribeHighlightsRegion: (() => void) | null
  bookmarksState: LibraryRegionActiveState<BookmarkItem[]>
  highlightsState: LibraryRegionActiveState<HighlightItem[]>
  bookmarksWasReady: boolean
  highlightsWasReady: boolean
  cachedServerBookmarks: readonly BookmarkItem[]
  cachedServerHighlights: readonly HighlightItem[]
  readonly bookmarksReadyResolvers: Set<() => void>
  readonly highlightsReadyResolvers: Set<() => void>
  readonly pendingBookmarkAdds: Map<string, PendingAdd<BookmarkItem>>
  readonly pendingBookmarkPatches: Map<string, PendingBookmarkPatch>
  readonly pendingBookmarkRemovals: Map<string, PendingRemoval<BookmarkItem>>
  readonly pendingHighlightAdds: Map<string, PendingAdd<HighlightItem>>
  readonly pendingHighlightPatches: Map<string, PendingHighlightPatch>
  readonly pendingHighlightRemovals: Map<string, PendingRemoval<HighlightItem>>
  snapshot: BookAnnotationsSnapshot
}

class BookAnnotationStoreController {
  private readonly entries = new Map<string, BookAnnotationEntry>()
  private nextOpId = 0

  getSnapshot = (bookId: string): BookAnnotationsSnapshot => {
    return this.entries.get(bookId)?.snapshot ?? EMPTY_SNAPSHOT
  }

  getSectionHighlights(
    bookId: string,
    section: SectionFilterParams
  ): HighlightItem[] {
    return filterSectionHighlights(this.getSnapshot(bookId).highlights, section)
  }

  subscribe = (bookId: string, listener: () => void): (() => void) => {
    const entry = this.getOrCreateEntry(bookId)
    this.cancelEvictTimer(entry)
    entry.listeners.add(listener)
    this.ensureRegionsSubscribed(entry)

    let subscribed = true
    return () => {
      if (!subscribed) return
      subscribed = false
      const current = this.entries.get(bookId)
      if (!current || current !== entry) return
      current.listeners.delete(listener)
      this.maybeReleaseRegions(current)
    }
  }

  async addBookmark(
    input: AddBookmarkInput,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<BookmarkItem> {
    const id = input.id
    const entry = this.beginOperation(input.bookId)
    const now = new Date().toISOString()
    const normalizedLocator =
      input.locator.kind === "epub"
        ? {
            ...input.locator,
            href:
              normalizeEpubHrefKey(input.locator.href) || input.locator.href,
          }
        : input.locator
    const trimmedLabel =
      input.label === undefined || input.label === null
        ? null
        : input.label.trim() || null
    const optimistic: BookmarkItem = {
      id,
      book_id: input.bookId,
      locator: normalizedLocator,
      progression: input.progression ?? null,
      label: trimmedLabel,
      created_at: now,
      updated_at: now,
    }

    entry.pendingBookmarkAdds.set(id, { item: optimistic, settled: false })
    this.recomputeSnapshot(entry, true)

    try {
      await bridge.bookBookmarkAdd(input, commandId)
      if (entry.bookmarksState.status !== "ready") {
        await this.waitForBookmarksReady(entry)
      }
      const serverMatch = entry.cachedServerBookmarks.find(
        (item) => item.id === id
      )
      if (serverMatch) {
        entry.pendingBookmarkAdds.delete(id)
        this.recomputeSnapshot(entry, true)
        return serverMatch
      }
      const pending = entry.pendingBookmarkAdds.get(id)
      if (pending) {
        pending.settled = true
      }
      this.recomputeSnapshot(entry, true)
      return (
        entry.snapshot.bookmarks.find((item) => item.id === id) ?? optimistic
      )
    } catch (err) {
      entry.pendingBookmarkAdds.delete(id)
      this.recomputeSnapshot(entry, true)
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async toggleBookmark(
    bookId: string,
    relocation: RelocationSnapshot,
    bridge: ReaderBridge = readerBridge
  ): Promise<BookmarkItem | null> {
    const locator = relocationToBookmarkLocator(relocation)
    if (!locator) return null
    const current = this.getSnapshot(bookId)
    const matched = findMatchingBookmarks(current.bookmarks, locator)
    if (matched.length > 0) {
      const entry = this.beginOperation(bookId)
      try {
        for (const bookmark of matched) {
          await this.removeBookmark(
            bookId,
            bookmark.id,
            bridge,
            createCommandId()
          )
        }
      } finally {
        this.endOperation(entry)
      }
      return null
    }

    const entry = this.beginOperation(bookId)
    const bookmarkId = createCommandId()
    const commandId = createCommandId()
    const now = new Date().toISOString()
    const optimistic: BookmarkItem = {
      id: bookmarkId,
      book_id: bookId,
      locator,
      progression: relocation.fraction,
      label: null,
      created_at: now,
      updated_at: now,
    }

    entry.pendingBookmarkAdds.set(bookmarkId, {
      item: optimistic,
      settled: false,
    })
    this.recomputeSnapshot(entry, true)

    try {
      await bridge.bookBookmarkAdd(
        {
          id: bookmarkId,
          bookId,
          locator,
          progression: relocation.fraction,
          label: null,
        },
        commandId
      )
      if (entry.bookmarksState.status !== "ready") {
        await this.waitForBookmarksReady(entry)
      }
      const serverMatch = entry.cachedServerBookmarks.find(
        (item) => item.id === bookmarkId
      )
      if (serverMatch) {
        entry.pendingBookmarkAdds.delete(bookmarkId)
        this.recomputeSnapshot(entry, true)
        return serverMatch
      }
      const pending = entry.pendingBookmarkAdds.get(bookmarkId)
      if (pending) {
        pending.settled = true
      }
      this.recomputeSnapshot(entry, true)
      return (
        entry.snapshot.bookmarks.find((item) => item.id === bookmarkId) ??
        optimistic
      )
    } catch (err) {
      entry.pendingBookmarkAdds.delete(bookmarkId)
      if (getErrorCode(err) === BOOKMARK_ERROR_CODES.ALREADY_EXISTS) {
        if (entry.bookmarksState.status !== "ready") {
          await this.waitForBookmarksReady(entry)
        }
        this.recomputeSnapshot(entry, true)
        return (
          findMatchingBookmarks(entry.snapshot.bookmarks, locator)[0] ?? null
        )
      }
      this.recomputeSnapshot(entry, true)
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async updateBookmarkLabel(
    bookId: string,
    bookmarkId: string,
    rawLabel: string,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<BookmarkItem | null> {
    const trimmed = rawLabel.trim()
    const nextLabel = trimmed.length === 0 ? null : trimmed
    const entry = this.beginOperation(bookId)
    const opId = ++this.nextOpId
    const now = new Date().toISOString()
    const baseServerItem = entry.cachedServerBookmarks.find(
      (item) => item.id === bookmarkId
    )

    entry.pendingBookmarkPatches.set(bookmarkId, {
      opId,
      label: nextLabel,
      updatedAt: now,
      baseServerItem,
      settled: false,
      interveningMismatchSeen: false,
    })
    this.recomputeSnapshot(entry, true)

    try {
      if (trimmed.length === 0) {
        await bridge.bookBookmarkLabelClear(bookId, bookmarkId, commandId)
      } else {
        await bridge.bookBookmarkLabelChange(
          bookId,
          bookmarkId,
          trimmed,
          commandId
        )
      }
      if (entry.bookmarksState.status !== "ready") {
        await this.waitForBookmarksReady(entry)
      }
      const currentPatch = entry.pendingBookmarkPatches.get(bookmarkId)
      if (currentPatch?.opId === opId) {
        const latestServerItem = entry.cachedServerBookmarks.find(
          (item) => item.id === bookmarkId
        )
        if (
          latestServerItem &&
          latestServerItem !== baseServerItem &&
          latestServerItem.label === nextLabel
        ) {
          entry.pendingBookmarkPatches.delete(bookmarkId)
        } else {
          currentPatch.settled = true
          const pendingAdd = entry.pendingBookmarkAdds.get(bookmarkId)
          if (pendingAdd) {
            pendingAdd.item = {
              ...pendingAdd.item,
              label: nextLabel,
              updated_at: now,
            }
          }
        }
      }
      this.recomputeSnapshot(entry, true)
      return (
        entry.snapshot.bookmarks.find((item) => item.id === bookmarkId) ?? null
      )
    } catch (err) {
      if (entry.pendingBookmarkPatches.get(bookmarkId)?.opId === opId) {
        entry.pendingBookmarkPatches.delete(bookmarkId)
      }
      this.recomputeSnapshot(entry, true)
      if (getErrorCode(err) === BOOKMARK_ERROR_CODES.LABEL_UNCHANGED) {
        return (
          entry.snapshot.bookmarks.find((item) => item.id === bookmarkId) ??
          null
        )
      }
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async removeBookmark(
    bookId: string,
    bookmarkId: string,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<void> {
    const entry = this.beginOperation(bookId)
    const opId = ++this.nextOpId
    const baseServerItem = entry.cachedServerBookmarks.find(
      (item) => item.id === bookmarkId
    )
    let removal = entry.pendingBookmarkRemovals.get(bookmarkId)
    if (!removal) {
      removal = { opIds: new Set([opId]), baseServerItem, settled: false }
      entry.pendingBookmarkRemovals.set(bookmarkId, removal)
    } else {
      removal.opIds.add(opId)
    }
    this.recomputeSnapshot(entry, true)

    try {
      try {
        await bridge.bookBookmarkRemove(bookId, bookmarkId, commandId)
      } catch (err) {
        if (getErrorCode(err) !== BOOKMARK_ERROR_CODES.NOT_FOUND) {
          throw err
        }
      }
      if (entry.bookmarksState.status !== "ready") {
        await this.waitForBookmarksReady(entry)
      }
      entry.pendingBookmarkAdds.delete(bookmarkId)
      entry.pendingBookmarkPatches.delete(bookmarkId)
      const activeRemoval = entry.pendingBookmarkRemovals.get(bookmarkId)
      if (activeRemoval) {
        activeRemoval.opIds.delete(opId)
        const stillOnServer = entry.cachedServerBookmarks.find(
          (item) => item.id === bookmarkId
        )
        if (!stillOnServer) {
          if (activeRemoval.opIds.size === 0) {
            entry.pendingBookmarkRemovals.delete(bookmarkId)
          }
        } else {
          activeRemoval.baseServerItem = stillOnServer
          activeRemoval.settled = true
        }
      }
      this.recomputeSnapshot(entry, true)
    } catch (err) {
      const activeRemoval = entry.pendingBookmarkRemovals.get(bookmarkId)
      if (activeRemoval) {
        activeRemoval.opIds.delete(opId)
        if (activeRemoval.opIds.size === 0 && !activeRemoval.settled) {
          entry.pendingBookmarkRemovals.delete(bookmarkId)
        }
      }
      this.recomputeSnapshot(entry, true)
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async addHighlight(
    input: AddHighlightInput,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<HighlightItem> {
    const id = input.id
    const entry = this.beginOperation(input.bookId)
    const normalizedLocator = normalizeHighlightLocatorValue(input.locator)
    const normalizedAppearance = normalizeHighlightAppearanceValue(
      input.appearance
    )
    const now = new Date().toISOString()
    const optimistic: HighlightItem = {
      id,
      book_id: input.bookId,
      locator: normalizedLocator,
      progression: input.progression ?? null,
      quote: input.quote,
      appearance: normalizedAppearance,
      created_at: now,
      updated_at: now,
    }

    const preExisting = findMatchingHighlight(
      entry.snapshot.highlights,
      normalizedLocator,
      normalizedAppearance
    )
    if (!preExisting) {
      entry.pendingHighlightAdds.set(id, { item: optimistic, settled: false })
      this.recomputeSnapshot(entry, true)
    }

    try {
      await bridge.bookHighlightAdd(input, commandId)
      const activeServerHighlights = entry.cachedServerHighlights.filter(
        (item) => !entry.pendingHighlightRemovals.has(item.id)
      )
      const exactServerMatch = activeServerHighlights.find(
        (item) => item.id === id
      )
      if (exactServerMatch) {
        entry.pendingHighlightAdds.delete(id)
        this.recomputeSnapshot(entry, true)
        return (
          entry.snapshot.highlights.find((item) => item.id === id) ??
          exactServerMatch
        )
      }
      const pending = entry.pendingHighlightAdds.get(id)
      if (pending) {
        pending.settled = true
      } else {
        entry.pendingHighlightAdds.set(id, { item: optimistic, settled: true })
      }
      this.recomputeSnapshot(entry, true)
      return (
        entry.snapshot.highlights.find((item) => item.id === id) ?? optimistic
      )
    } catch (err) {
      entry.pendingHighlightAdds.delete(id)
      if (getErrorCode(err) === HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS) {
        if (entry.highlightsState.status !== "ready") {
          await this.waitForHighlightsReady(entry)
        }
        this.recomputeSnapshot(entry, true)
        const activeServerHighlights = entry.cachedServerHighlights.filter(
          (item) => !entry.pendingHighlightRemovals.has(item.id)
        )
        const existingMatch =
          findMatchingHighlight(
            activeServerHighlights,
            normalizedLocator,
            normalizedAppearance
          ) ??
          findMatchingHighlight(
            entry.snapshot.highlights,
            normalizedLocator,
            normalizedAppearance
          )
        if (existingMatch) {
          const errorId = getErrorId(err)
          if (errorId !== null) {
            markRustErrorHandled(errorId)
          }
          return (
            entry.snapshot.highlights.find(
              (item) => item.id === existingMatch.id
            ) ?? existingMatch
          )
        }
      }
      this.recomputeSnapshot(entry, true)
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async restyleHighlight(
    bookId: string,
    highlightId: string,
    appearance: HighlightAppearance,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<HighlightItem | null> {
    const normalizedAppearance = normalizeHighlightAppearanceValue(appearance)
    const entry = this.beginOperation(bookId)
    const opId = ++this.nextOpId
    const now = new Date().toISOString()
    const baseServerItem = entry.cachedServerHighlights.find(
      (item) => item.id === highlightId
    )

    entry.pendingHighlightPatches.set(highlightId, {
      opId,
      appearance: normalizedAppearance,
      updatedAt: now,
      baseServerItem,
      settled: false,
      interveningMismatchSeen: false,
    })
    this.recomputeSnapshot(entry, true)

    try {
      await bridge.bookHighlightRestyle(
        bookId,
        highlightId,
        appearance,
        commandId
      )
      if (entry.highlightsState.status !== "ready") {
        await this.waitForHighlightsReady(entry)
      }
      const currentPatch = entry.pendingHighlightPatches.get(highlightId)
      if (currentPatch?.opId === opId) {
        const latestServerItem = entry.cachedServerHighlights.find(
          (item) => item.id === highlightId
        )
        if (
          latestServerItem &&
          latestServerItem !== baseServerItem &&
          highlightAppearancesEqual(
            latestServerItem.appearance,
            normalizedAppearance
          )
        ) {
          entry.pendingHighlightPatches.delete(highlightId)
        } else {
          currentPatch.settled = true
          const pendingAdd = entry.pendingHighlightAdds.get(highlightId)
          if (pendingAdd) {
            pendingAdd.item = {
              ...pendingAdd.item,
              appearance: normalizedAppearance,
              updated_at: now,
            }
          }
        }
      }
      this.recomputeSnapshot(entry, true)
      return (
        entry.snapshot.highlights.find((item) => item.id === highlightId) ??
        null
      )
    } catch (err) {
      if (entry.pendingHighlightPatches.get(highlightId)?.opId === opId) {
        entry.pendingHighlightPatches.delete(highlightId)
      }
      this.recomputeSnapshot(entry, true)
      if (getErrorCode(err) === HIGHLIGHT_ERROR_CODES.APPEARANCE_UNCHANGED) {
        return (
          entry.snapshot.highlights.find((item) => item.id === highlightId) ??
          null
        )
      }
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  async removeHighlight(
    bookId: string,
    highlightId: string,
    bridge: ReaderBridge = readerBridge,
    commandId: UUID = createCommandId()
  ): Promise<void> {
    const entry = this.beginOperation(bookId)
    const opId = ++this.nextOpId
    const baseServerItem = entry.cachedServerHighlights.find(
      (item) => item.id === highlightId
    )
    let removal = entry.pendingHighlightRemovals.get(highlightId)
    if (!removal) {
      removal = { opIds: new Set([opId]), baseServerItem, settled: false }
      entry.pendingHighlightRemovals.set(highlightId, removal)
    } else {
      removal.opIds.add(opId)
    }
    this.recomputeSnapshot(entry, true)

    try {
      try {
        await bridge.bookHighlightRemove(bookId, highlightId, commandId)
      } catch (err) {
        if (getErrorCode(err) !== HIGHLIGHT_ERROR_CODES.NOT_FOUND) {
          throw err
        }
      }
      if (entry.highlightsState.status !== "ready") {
        await this.waitForHighlightsReady(entry)
      }
      entry.pendingHighlightAdds.delete(highlightId)
      entry.pendingHighlightPatches.delete(highlightId)
      const activeRemoval = entry.pendingHighlightRemovals.get(highlightId)
      if (activeRemoval) {
        activeRemoval.opIds.delete(opId)
        const stillOnServer = entry.cachedServerHighlights.find(
          (item) => item.id === highlightId
        )
        if (!stillOnServer) {
          if (activeRemoval.opIds.size === 0) {
            entry.pendingHighlightRemovals.delete(highlightId)
          }
        } else {
          activeRemoval.baseServerItem = stillOnServer
          activeRemoval.settled = true
        }
      }
      this.recomputeSnapshot(entry, true)
    } catch (err) {
      const activeRemoval = entry.pendingHighlightRemovals.get(highlightId)
      if (activeRemoval) {
        activeRemoval.opIds.delete(opId)
        if (activeRemoval.opIds.size === 0 && !activeRemoval.settled) {
          entry.pendingHighlightRemovals.delete(highlightId)
        }
      }
      this.recomputeSnapshot(entry, true)
      throw err
    } finally {
      this.endOperation(entry)
    }
  }

  resetForTest(): void {
    for (const entry of this.entries.values()) {
      this.cancelEvictTimer(entry)
      entry.unsubscribeBookmarksRegion?.()
      entry.unsubscribeBookmarksRegion = null
      entry.unsubscribeHighlightsRegion?.()
      entry.unsubscribeHighlightsRegion = null
      entry.listeners.clear()
      for (const resolve of entry.bookmarksReadyResolvers) {
        resolve()
      }
      entry.bookmarksReadyResolvers.clear()
      for (const resolve of entry.highlightsReadyResolvers) {
        resolve()
      }
      entry.highlightsReadyResolvers.clear()
    }
    this.entries.clear()
  }

  private getOrCreateEntry(bookId: string): BookAnnotationEntry {
    let entry = this.entries.get(bookId)
    if (!entry) {
      entry = {
        bookId,
        listeners: new Set(),
        activeOperationCount: 0,
        evictTimer: null,
        unsubscribeBookmarksRegion: null,
        unsubscribeHighlightsRegion: null,
        bookmarksState: LOADING_REGION_STATE,
        highlightsState: LOADING_REGION_STATE,
        bookmarksWasReady: false,
        highlightsWasReady: false,
        cachedServerBookmarks: [],
        cachedServerHighlights: [],
        bookmarksReadyResolvers: new Set(),
        highlightsReadyResolvers: new Set(),
        pendingBookmarkAdds: new Map(),
        pendingBookmarkPatches: new Map(),
        pendingBookmarkRemovals: new Map(),
        pendingHighlightAdds: new Map(),
        pendingHighlightPatches: new Map(),
        pendingHighlightRemovals: new Map(),
        snapshot: EMPTY_SNAPSHOT,
      }
      this.entries.set(bookId, entry)
    }
    return entry
  }

  private beginOperation(bookId: string): BookAnnotationEntry {
    const entry = this.getOrCreateEntry(bookId)
    this.cancelEvictTimer(entry)
    entry.activeOperationCount += 1
    this.ensureRegionsSubscribed(entry)
    return entry
  }

  private endOperation(entry: BookAnnotationEntry): void {
    if (entry.activeOperationCount > 0) {
      entry.activeOperationCount -= 1
    }
    this.maybeReleaseRegions(entry)
  }

  private cancelEvictTimer(entry: BookAnnotationEntry): void {
    if (entry.evictTimer !== null) {
      clearTimeout(entry.evictTimer)
      entry.evictTimer = null
    }
  }

  private ensureRegionsSubscribed(entry: BookAnnotationEntry): void {
    if (entry.unsubscribeBookmarksRegion === null) {
      entry.unsubscribeBookmarksRegion = subscribeRegion(
        { kind: "book_bookmarks", bookId: entry.bookId },
        (state) => {
          this.handleBookmarksRegionState(entry, state)
        },
        { immediate: true }
      )
    }
    if (entry.unsubscribeHighlightsRegion === null) {
      entry.unsubscribeHighlightsRegion = subscribeRegion(
        { kind: "book_highlights", bookId: entry.bookId },
        (state) => {
          this.handleHighlightsRegionState(entry, state)
        },
        { immediate: true }
      )
    }
  }

  private maybeReleaseRegions(entry: BookAnnotationEntry): void {
    if (entry.listeners.size > 0 || entry.activeOperationCount > 0) {
      return
    }
    if (entry.unsubscribeBookmarksRegion !== null) {
      const unsub = entry.unsubscribeBookmarksRegion
      entry.unsubscribeBookmarksRegion = null
      entry.bookmarksState = LOADING_REGION_STATE
      unsub()
    }
    if (entry.unsubscribeHighlightsRegion !== null) {
      const unsub = entry.unsubscribeHighlightsRegion
      entry.unsubscribeHighlightsRegion = null
      entry.highlightsState = LOADING_REGION_STATE
      unsub()
    }
    this.cancelEvictTimer(entry)
    entry.evictTimer = setTimeout(() => {
      entry.evictTimer = null
      if (
        this.entries.get(entry.bookId) === entry &&
        entry.listeners.size === 0 &&
        entry.activeOperationCount === 0
      ) {
        this.entries.delete(entry.bookId)
      }
    }, REGION_UNSUBSCRIBE_GRACE_MS)
  }

  private async waitForBookmarksReady(
    entry: BookAnnotationEntry
  ): Promise<void> {
    if (entry.bookmarksState.status === "ready") return
    let resolver: (() => void) | null = null
    const readyPromise = new Promise<void>((resolve) => {
      resolver = resolve
      entry.bookmarksReadyResolvers.add(resolve)
    })
    try {
      await Promise.race([readyPromise, flushMicrotasks(16)])
    } finally {
      if (resolver !== null) {
        entry.bookmarksReadyResolvers.delete(resolver)
      }
    }
  }

  private async waitForHighlightsReady(
    entry: BookAnnotationEntry
  ): Promise<void> {
    if (entry.highlightsState.status === "ready") return
    let resolver: (() => void) | null = null
    const readyPromise = new Promise<void>((resolve) => {
      resolver = resolve
      entry.highlightsReadyResolvers.add(resolve)
    })
    try {
      await Promise.race([readyPromise, flushMicrotasks(16)])
    } finally {
      if (resolver !== null) {
        entry.highlightsReadyResolvers.delete(resolver)
      }
    }
  }

  private handleBookmarksRegionState(
    entry: BookAnnotationEntry,
    state: LibraryRegionActiveState<BookmarkItem[]>
  ): void {
    if (this.entries.get(entry.bookId) !== entry) return
    entry.bookmarksState = state

    if (state.status !== "ready") {
      if (entry.bookmarksWasReady) {
        entry.bookmarksWasReady = false
        entry.cachedServerBookmarks = []
        this.recomputeSnapshot(entry, true)
      }
      return
    }

    entry.bookmarksWasReady = true
    entry.cachedServerBookmarks = state.data
    this.reconcileBookmarksWithServer(entry, state.data)
    this.recomputeSnapshot(entry, true)

    if (entry.bookmarksReadyResolvers.size > 0) {
      const resolvers = [...entry.bookmarksReadyResolvers]
      entry.bookmarksReadyResolvers.clear()
      for (const resolve of resolvers) {
        resolve()
      }
    }
  }

  private handleHighlightsRegionState(
    entry: BookAnnotationEntry,
    state: LibraryRegionActiveState<HighlightItem[]>
  ): void {
    if (this.entries.get(entry.bookId) !== entry) return
    entry.highlightsState = state

    if (state.status !== "ready") {
      if (entry.highlightsWasReady) {
        entry.highlightsWasReady = false
        entry.cachedServerHighlights = []
        this.recomputeSnapshot(entry, true)
      }
      return
    }

    entry.highlightsWasReady = true
    entry.cachedServerHighlights = state.data
    this.reconcileHighlightsWithServer(entry, state.data)
    this.recomputeSnapshot(entry, true)

    if (entry.highlightsReadyResolvers.size > 0) {
      const resolvers = [...entry.highlightsReadyResolvers]
      entry.highlightsReadyResolvers.clear()
      for (const resolve of resolvers) {
        resolve()
      }
    }
  }

  private reconcileBookmarksWithServer(
    entry: BookAnnotationEntry,
    serverItems: readonly BookmarkItem[]
  ): void {
    const serverById = new Map<string, BookmarkItem>()
    for (const item of serverItems) {
      serverById.set(item.id, item)
    }

    for (const [id, removal] of [...entry.pendingBookmarkRemovals.entries()]) {
      if (!removal.settled) continue
      const serverItem = serverById.get(id)
      if (!serverItem || serverItem !== removal.baseServerItem) {
        if (removal.opIds.size === 0) {
          entry.pendingBookmarkRemovals.delete(id)
        }
      }
    }

    for (const [id] of [...entry.pendingBookmarkAdds.entries()]) {
      if (serverById.has(id)) {
        entry.pendingBookmarkAdds.delete(id)
      }
    }

    for (const [id, patch] of [...entry.pendingBookmarkPatches.entries()]) {
      if (!patch.settled) continue
      const serverItem = serverById.get(id)
      if (!serverItem || serverItem.label === patch.label) {
        entry.pendingBookmarkPatches.delete(id)
        continue
      }
      if (serverItem !== patch.baseServerItem) {
        if (patch.interveningMismatchSeen) {
          entry.pendingBookmarkPatches.delete(id)
        } else {
          patch.interveningMismatchSeen = true
          patch.baseServerItem = serverItem
        }
      }
    }
  }

  private reconcileHighlightsWithServer(
    entry: BookAnnotationEntry,
    serverItems: readonly HighlightItem[]
  ): void {
    const serverById = new Map<string, HighlightItem>()
    for (const item of serverItems) {
      serverById.set(item.id, item)
    }

    for (const [id, removal] of [...entry.pendingHighlightRemovals.entries()]) {
      if (!removal.settled) continue
      const serverItem = serverById.get(id)
      if (!serverItem || serverItem !== removal.baseServerItem) {
        if (removal.opIds.size === 0) {
          entry.pendingHighlightRemovals.delete(id)
        }
      }
    }

    for (const [id] of [...entry.pendingHighlightAdds.entries()]) {
      if (serverById.has(id)) {
        entry.pendingHighlightAdds.delete(id)
      }
    }

    for (const [id, patch] of [...entry.pendingHighlightPatches.entries()]) {
      if (!patch.settled) continue
      const serverItem = serverById.get(id)
      if (
        !serverItem ||
        highlightAppearancesEqual(serverItem.appearance, patch.appearance)
      ) {
        entry.pendingHighlightPatches.delete(id)
        continue
      }
      if (serverItem !== patch.baseServerItem) {
        if (patch.interveningMismatchSeen) {
          entry.pendingHighlightPatches.delete(id)
        } else {
          patch.interveningMismatchSeen = true
          patch.baseServerItem = serverItem
        }
      }
    }
  }

  private recomputeSnapshot(
    entry: BookAnnotationEntry,
    notify: boolean
  ): void {
    const nextBookmarks = this.buildMergedBookmarks(entry)
    const nextHighlights = this.buildMergedHighlights(entry)
    const prev = entry.snapshot
    if (
      arraysShallowEqual(prev.bookmarks, nextBookmarks) &&
      arraysShallowEqual(prev.highlights, nextHighlights)
    ) {
      return
    }
    entry.snapshot = Object.freeze({
      bookmarks: nextBookmarks,
      highlights: nextHighlights,
    })
    if (!notify || entry.listeners.size === 0) return
    for (const listener of [...entry.listeners]) {
      listener()
    }
  }

  private buildMergedBookmarks(entry: BookAnnotationEntry): BookmarkItem[] {
    const byId = new Map<string, BookmarkItem>()
    for (const item of entry.cachedServerBookmarks) {
      if (entry.pendingBookmarkRemovals.has(item.id)) continue
      const patch = entry.pendingBookmarkPatches.get(item.id)
      if (patch) {
        byId.set(item.id, {
          ...item,
          label: patch.label,
          updated_at: patch.updatedAt,
        })
      } else {
        byId.set(item.id, item)
      }
    }

    for (const [id, add] of entry.pendingBookmarkAdds.entries()) {
      if (entry.pendingBookmarkRemovals.has(id) || byId.has(id)) continue
      const patch = entry.pendingBookmarkPatches.get(id)
      byId.set(
        id,
        patch
          ? {
              ...add.item,
              label: patch.label,
              updated_at: patch.updatedAt,
            }
          : add.item
      )
    }

    return sortByProgressionThenCreated([...byId.values()])
  }

  private buildMergedHighlights(entry: BookAnnotationEntry): HighlightItem[] {
    const byId = new Map<string, HighlightItem>()
    for (const item of entry.cachedServerHighlights) {
      if (entry.pendingHighlightRemovals.has(item.id)) continue
      const patch = entry.pendingHighlightPatches.get(item.id)
      if (patch) {
        byId.set(item.id, {
          ...item,
          appearance: patch.appearance,
          updated_at: patch.updatedAt,
        })
      } else {
        byId.set(item.id, item)
      }
    }

    for (const [id, add] of entry.pendingHighlightAdds.entries()) {
      if (entry.pendingHighlightRemovals.has(id) || byId.has(id)) continue
      if (
        findMatchingHighlight(
          [...byId.values()],
          add.item.locator,
          add.item.appearance
        ) !== null
      ) {
        continue
      }
      const patch = entry.pendingHighlightPatches.get(id)
      byId.set(
        id,
        patch
          ? {
              ...add.item,
              appearance: patch.appearance,
              updated_at: patch.updatedAt,
            }
          : add.item
      )
    }

    if (entry.pendingHighlightPatches.size > 0) {
      for (const patchedId of entry.pendingHighlightPatches.keys()) {
        const patchedItem = byId.get(patchedId)
        if (!patchedItem) continue
        for (const [otherId, otherItem] of [...byId.entries()]) {
          if (
            otherId !== patchedId &&
            highlightLocatorsEqual(otherItem.locator, patchedItem.locator) &&
            highlightAppearancesEqual(
              otherItem.appearance,
              patchedItem.appearance
            )
          ) {
            byId.delete(otherId)
          }
        }
      }
    }

    return sortByProgressionThenCreated([...byId.values()])
  }
}

export const bookAnnotationStore = new BookAnnotationStoreController()

export function useBookAnnotations(
  bookId: string | null | undefined
): BookAnnotationsSnapshot {
  const subscribe = useCallback(
    (listener: () => void) =>
      bookId ? bookAnnotationStore.subscribe(bookId, listener) : NOOP_UNSUBSCRIBE,
    [bookId]
  )
  const getSnapshot = useCallback(
    () => (bookId ? bookAnnotationStore.getSnapshot(bookId) : EMPTY_SNAPSHOT),
    [bookId]
  )
  return useSyncExternalStore(subscribe, getSnapshot, GET_EMPTY_SNAPSHOT)
}

export function resetBookAnnotationStoreForTest(): void {
  bookAnnotationStore.resetForTest()
}
