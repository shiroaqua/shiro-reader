import { useSyncExternalStore } from "react"
import { readerBridge } from "@shiro/ui-shared/api/reader-bridge"
import { highlightColorMemory } from "@shiro/ui-shared/features/reader/annotations/highlight-color-memory"
import type {
  NavigationLocator,
  RelocationSnapshot,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import { assertBookSupportedInReader } from "@shiro/ui-shared/features/reader/workspace/book-launch"
import {
  InWindowTabStore,
  type NavigationHistoryEntry,
  type ReaderTabSession,
} from "@shiro/ui-shared/features/reader/workspace/tab-session-store"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import type {
  Book,
  BookEvictionNotice,
  ReaderRenderMode,
  TelemetryEpubPointTarget,
  TelemetryEventInput,
  TelemetryNavigationLocator,
  TelemetryPayload,
  TelemetryPdfDestination,
  UUID,
} from "@shiro/ui-shared/lib/types"

export interface MobileReaderState {
  readonly isOpen: boolean
  readonly tabs: readonly ReaderTabSession[]
  readonly activeTabId: string | null
}

let lastClosingMonotonicMs = 0

function nextClosingMonotonicMs(): number {
  const now = Math.round(typeof performance !== "undefined" ? performance.now() : Date.now())
  lastClosingMonotonicMs = Math.max(lastClosingMonotonicMs + 1, now)
  return lastClosingMonotonicMs
}

function clamp01(value: number): number {
  return Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0
}

function toTelemetryNavigationLocator(
  snapshot: RelocationSnapshot
): TelemetryNavigationLocator | null {
  const { locator } = snapshot
  if (locator.kind === "pdf") {
    const t = locator.target
    const destination: TelemetryPdfDestination =
      t.kind === "page_only" || t.kind === "fit_page"
        ? { kind: t.kind, page_index: locator.page_index }
        : t.kind === "fit_h"
          ? { kind: "fit_h", page_index: locator.page_index, top: t.top ?? null }
          : {
              kind: "xyz",
              page_index: locator.page_index,
              left: t.left ?? null,
              top: t.top ?? null,
              zoom: t.zoom ?? null,
            }
    return { format: "pdf", destination }
  }

  const resourcePath = (locator.href.split("#")[0] ?? "").split("?")[0]?.trim().replace(/^\/+/, "") ?? ""
  if (!resourcePath) return null
  const fragment = locator.target.kind === "fragment" ? locator.target.fragment.trim() || null : null
  const target: TelemetryEpubPointTarget =
    locator.target.kind === "cfi" && locator.target.cfi.trim().length > 0
      ? { kind: "cfi", value: locator.target.cfi.trim() }
      : { kind: "unit_offset", value: clamp01(snapshot.unitOffset ?? 0) }
  return { format: "epub", resource_path: resourcePath, fragment, target }
}

export function buildClosingFlushTelemetry(
  tab: ReaderTabSession,
  options?: {
    readonly sessionId?: UUID | undefined
    readonly renderMode?: ReaderRenderMode | undefined
  }
): TelemetryEventInput {
  const snapshot = tab.lastRelocation
  const locator = snapshot ? toTelemetryNavigationLocator(snapshot) : null
  const payload: TelemetryPayload =
    snapshot && locator
      ? {
          stream: "progress_sample",
          data: {
            locator,
            chapter_index:
              Number.isInteger(snapshot.sectionIndex) && snapshot.sectionIndex >= 0
                ? snapshot.sectionIndex
                : null,
            progression: clamp01(snapshot.fraction),
            visible_start_offset:
              snapshot.unitOffset !== undefined && Number.isFinite(snapshot.unitOffset)
                ? clamp01(snapshot.unitOffset)
                : null,
            visible_end_offset: null,
            render_mode:
              options?.renderMode ?? (snapshot.locator.kind === "pdf" ? "fixed_page" : "paginated"),
            is_closing_flush: true,
          },
        }
      : { stream: "interaction_event", data: { kind: { event: "session_close" } } }
  return {
    bookId: tab.bookId,
    sessionId: options?.sessionId ?? createCommandId(),
    monotonicMs: nextClosingMonotonicMs(),
    payload,
  }
}

function closeTabSession(tab: ReaderTabSession): void {
  highlightColorMemory.clearTab(tab.tabId)
  if (!tab.sessionId) return
  void readerBridge.epubClose(tab.sessionId).catch(() => {})
}

class MobileReaderStoreController {
  private readonly tabStore: InWindowTabStore
  private isOpen = false
  private snapshot: MobileReaderState
  private readonly listeners = new Set<() => void>()
  private evictionBound = false
  private evictionGeneration = 0
  private unlistenBookEviction: (() => void) | null = null
  private readonly telemetrySessions = new Map<string, UUID>()
  private readonly flushedTelemetrySessions = new Set<UUID>()

  constructor() {
    this.tabStore = new InWindowTabStore({
      onTabClosed: (tab) => {
        this.telemetrySessions.delete(tab.tabId)
        closeTabSession(tab)
      },
    })
    const initial = this.tabStore.getSnapshot()
    this.snapshot = {
      isOpen: false,
      tabs: initial.tabs,
      activeTabId: initial.activeTabId,
    }
    this.tabStore.subscribe(() => {
      const next = this.tabStore.getSnapshot()
      if (next.tabs.length === 0) {
        this.isOpen = false
      }
      this.commit(next.tabs, next.activeTabId)
    })
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener)
    return () => {
      this.listeners.delete(listener)
    }
  }

  getSnapshot = (): MobileReaderState => {
    return this.snapshot
  }

  bindBookEvictionListener(): void {
    if (this.evictionBound) return
    const listenBookEviction = readerBridge.listenBookEviction
    if (!listenBookEviction) return
    this.evictionBound = true
    const generation = ++this.evictionGeneration
    void listenBookEviction((notice) => {
      if (this.evictionGeneration !== generation) return
      this.handleBookEviction(notice)
    })
      .then((unlisten) => {
        if (this.evictionGeneration !== generation) {
          try {
            unlisten()
          } catch {
            // Ignore stale unlisten errors after reset.
          }
          return
        }
        this.unlistenBookEviction = unlisten
      })
      .catch(() => {
        if (this.evictionGeneration === generation) {
          this.evictionBound = false
        }
      })
  }

  setTelemetrySessionId(tabId: string, sessionId: UUID | null): void {
    if (sessionId === null) {
      this.telemetrySessions.delete(tabId)
    } else {
      this.telemetrySessions.set(tabId, sessionId)
    }
  }

  markTelemetrySessionFlushed(sessionId: UUID): boolean {
    if (this.flushedTelemetrySessions.has(sessionId)) return false
    if (this.flushedTelemetrySessions.size >= 64) {
      this.flushedTelemetrySessions.clear()
    }
    this.flushedTelemetrySessions.add(sessionId)
    return true
  }

  openBook(book: Book): boolean {
    if (!assertBookSupportedInReader(book)) return false
    this.bindBookEvictionListener()
    const result = this.tabStore.openOrActivate(book)
    if (!result.tab) return false
    if (!this.isOpen) {
      this.isOpen = true
      const current = this.tabStore.getSnapshot()
      this.commit(current.tabs, current.activeTabId)
    }
    return true
  }

  reopenOverlay(): void {
    const current = this.tabStore.getSnapshot()
    if (current.tabs.length === 0 || this.isOpen) return
    this.isOpen = true
    this.commit(current.tabs, current.activeTabId)
  }

  closeOverlay(): void {
    if (!this.isOpen) return
    this.isOpen = false
    const current = this.tabStore.getSnapshot()
    highlightColorMemory.clearTabs(current.tabs.map((tab) => tab.tabId))
    this.commit(current.tabs, current.activeTabId)
  }

  activateTab(tabId: string): void {
    this.tabStore.activate(tabId)
  }

  closeTab(tabId: string): void {
    this.tabStore.close(tabId)
  }

  closeAllTabs(): void {
    this.isOpen = false
    const current = this.tabStore.getSnapshot()
    if (current.tabs.length === 0) {
      this.commit(current.tabs, current.activeTabId)
      return
    }
    this.tabStore.closeAll()
  }

  evictBookIds(bookIds: readonly string[]): void {
    this.tabStore.evictBookIds(bookIds)
  }

  updateSessionId(tabId: string, sessionId: string | null): void {
    this.tabStore.updateSessionId(tabId, sessionId)
  }

  updateRelocation(tabId: string, relocation: RelocationSnapshot): void {
    this.tabStore.updateRelocation(tabId, relocation)
  }

  pushHistory(tabId: string, entry: NavigationHistoryEntry): void {
    this.tabStore.pushHistory(tabId, entry)
  }

  popHistory(tabId: string): NavigationHistoryEntry | null {
    return this.tabStore.popHistory(tabId)
  }

  getActiveLocator(tabId: string): NavigationLocator | null {
    const tab = this.snapshot.tabs.find((item) => item.tabId === tabId)
    return tab?.lastRelocation?.locator ?? null
  }

  resetForTest(): void {
    this.evictionGeneration += 1
    this.evictionBound = false
    const unlisten = this.unlistenBookEviction
    this.unlistenBookEviction = null
    if (unlisten) {
      try {
        unlisten()
      } catch {
        // Ignore listener teardown errors during test reset.
      }
    }
    this.telemetrySessions.clear()
    this.flushedTelemetrySessions.clear()
    this.isOpen = false
    const current = this.tabStore.getSnapshot()
    if (current.tabs.length > 0) {
      this.tabStore.closeAll()
    }
    const after = this.tabStore.getSnapshot()
    this.snapshot = {
      isOpen: false,
      tabs: after.tabs,
      activeTabId: after.activeTabId,
    }
    this.listeners.clear()
  }

  private handleBookEviction(notice: BookEvictionNotice): void {
    if (notice.book_ids.length === 0) return
    const evictedIds = new Set(notice.book_ids)
    const current = this.tabStore.getSnapshot()
    const activeTab =
      current.tabs.find((tab) => tab.tabId === current.activeTabId) ?? null
    if (activeTab && evictedIds.has(activeTab.bookId)) {
      const sessionId =
        this.telemetrySessions.get(activeTab.tabId) ?? createCommandId()
      if (this.markTelemetrySessionFlushed(sessionId)) {
        const tail = buildClosingFlushTelemetry(activeTab, { sessionId })
        void readerBridge
          .readerFlushBookClose?.(activeTab.bookId, tail)
          ?.catch(() => {})
      }
    }
    this.evictBookIds([...notice.book_ids])
  }

  private commit(
    tabs: readonly ReaderTabSession[],
    activeTabId: string | null
  ): void {
    this.snapshot = {
      isOpen: this.isOpen,
      tabs,
      activeTabId,
    }
    for (const listener of this.listeners) {
      listener()
    }
  }
}

export const mobileReaderStore = new MobileReaderStoreController()

export function bindBookEvictionListener(): void {
  mobileReaderStore.bindBookEvictionListener()
}

export function useMobileReaderStore(): MobileReaderState {
  return useSyncExternalStore(
    mobileReaderStore.subscribe,
    mobileReaderStore.getSnapshot,
    mobileReaderStore.getSnapshot
  )
}

export function resetMobileReaderStoreForTest(): void {
  mobileReaderStore.resetForTest()
}
