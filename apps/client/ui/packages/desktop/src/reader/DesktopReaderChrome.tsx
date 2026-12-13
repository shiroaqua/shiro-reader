import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react"
import { getCurrentWindow } from "@tauri-apps/api/window"
import { X } from "lucide-react"
import {
  readerBridge,
  type ReaderWindowSnapshot,
  type ReaderWindowTabDto,
  type TabDropPreviewEvent,
} from "@shiro/ui-shared/api/reader-bridge"
import { ApiErrorAlerts } from "@shiro/ui-shared/components/api-error-alerts"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  bookAnnotationStore,
  useBookAnnotations,
} from "@shiro/ui-shared/features/reader/annotations/book-annotation-store"
import { highlightColorMemory } from "@shiro/ui-shared/features/reader/annotations/highlight-color-memory"
import {
  findMatchingBookmark,
  highlightLocatorToNavigationLocator,
  normalizeEpubHrefKey,
} from "@shiro/ui-shared/features/reader/annotations/locators"
import {
  ExternalLinkConfirmDialog,
  type PendingExternalLink,
} from "@shiro/ui-shared/features/reader/components/external-link-confirm-dialog"
import { ProgressScrubber } from "@shiro/ui-shared/features/reader/components/progress-scrubber"
import {
  ReaderNavigationPanel,
  type ReaderNavigationTab,
} from "@shiro/ui-shared/features/reader/components/reader-navigation-panel"
import { ReaderViewport } from "@shiro/ui-shared/features/reader/components/reader-viewport"
import { ReaderSettingsPanel } from "@shiro/ui-shared/features/reader/components/settings-panel/ReaderSettingsPanel"
import type {
  EngineCapabilities,
  NavigationLocator,
  ReaderDocumentInstance,
  RelocationSnapshot,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"
import {
  shouldUseFontFaceFallback,
  useEffectiveReaderProfile,
} from "@shiro/ui-shared/features/reader/settings/reader-settings-store"
import {
  MAX_NAVIGATION_HISTORY,
  type NavigationHistoryEntry,
} from "@shiro/ui-shared/features/reader/workspace/tab-session-store"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type {
  BookLatestPosition,
  CrossDeviceProgressPrompt,
  DeviceBookProgress,
  ReaderRenderMode,
  TelemetryEventInput,
  TelemetryNavigationLocator,
  UUID,
} from "@shiro/ui-shared/lib/types"
import {
  dismissCrossDeviceProgress,
  useCrossDeviceProgress,
} from "@shiro/ui-shared/region"
import { cn } from "cn"
import { ReaderTabStrip } from "./ReaderTabStrip"

const REFLOW_DEFAULT_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
}

const STATE_SYNC_THROTTLE_MS = 250

const clamp01 = (v: number): number =>
  Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0

function nextMonotonicMs(lastRef: { current: number }): number {
  const raw =
    typeof performance !== "undefined" && Number.isFinite(performance.now())
      ? Math.round(performance.now())
      : Date.now()
  const next = Math.max(lastRef.current, Math.max(0, raw))
  lastRef.current = next
  return next
}

function toTelemetryLocator(
  locator: NavigationLocator,
  unitOffset?: number
): TelemetryNavigationLocator | null {
  if (locator.kind === "pdf") {
    const t = locator.target
    const destination =
      t.kind === "page_only" || t.kind === "fit_page"
        ? { kind: t.kind, page_index: locator.page_index }
        : t.kind === "fit_h"
          ? { kind: "fit_h" as const, page_index: locator.page_index, top: t.top ?? null }
          : {
              kind: "xyz" as const,
              page_index: locator.page_index,
              left: t.left ?? null,
              top: t.top ?? null,
              zoom: t.zoom ?? null,
            }
    return { format: "pdf", destination }
  }
  const resourcePath = normalizeEpubHrefKey(locator.href)
  if (!resourcePath) return null
  const fragment =
    locator.target.kind === "fragment" ? locator.target.fragment.trim() || null : null
  const target =
    locator.target.kind === "cfi" && locator.target.cfi.trim().length > 0
      ? ({ kind: "cfi", value: locator.target.cfi.trim() } as const)
      : ({ kind: "unit_offset", value: clamp01(unitOffset ?? 0) } as const)
  return { format: "epub", resource_path: resourcePath, fragment, target }
}

function pickLatestRemoteDevice(
  prompt: CrossDeviceProgressPrompt | null
): DeviceBookProgress | null {
  if (!prompt || prompt.newerRemoteDevices.length === 0) return null
  return prompt.newerRemoteDevices.reduce((best, cur) =>
    cur.updatedAt > best.updatedAt ? cur : best
  )
}

export interface DesktopReaderChromeProps {
  readonly windowId: string
}

export function DesktopReaderChrome({ windowId }: DesktopReaderChromeProps) {
  const { t } = useTranslation()

  const [snapshot, setSnapshot] = useState<ReaderWindowSnapshot | null>(null)
  const [dropPreview, setDropPreview] = useState<TabDropPreviewEvent | null>(
    null
  )
  const [tocOpen, setTocOpen] = useState(false)
  const [navPanelTab, setNavPanelTab] = useState<ReaderNavigationTab>("toc")
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [zenMode, setZenMode] = useState(false)
  const [zenTopHover, setZenTopHover] = useState(false)
  const [zenBottomHover, setZenBottomHover] = useState(false)
  const [tabContextMenuOpen, setTabContextMenuOpen] = useState(false)
  const [pendingExternalLink, setPendingExternalLink] =
    useState<PendingExternalLink | null>(null)
  const [viewportSize, setViewportSize] = useState<{
    readonly widthPx: number
    readonly heightPx: number
  }>({ widthPx: 1120, heightPx: 760 })

  const [instanceEntry, setInstanceEntry] = useState<{
    readonly tabId: string
    readonly instance: ReaderDocumentInstance
  } | null>(null)
  const [relocationByTab, setRelocationByTab] = useState<
    Readonly<Record<string, RelocationSnapshot>>
  >({})
  const [localResumeByTab, setLocalResumeByTab] = useState<
    Readonly<Record<string, BookLatestPosition>>
  >({})
  const [queriedCrossDeviceByBook, setQueriedCrossDeviceByBook] = useState<
    Readonly<Record<string, CrossDeviceProgressPrompt | null>>
  >({})
  const [dismissedPromptKeyByBook, setDismissedPromptKeyByBook] = useState<
    Readonly<Record<string, string>>
  >({})
  const [historyByTab, setHistoryByTab] = useState<
    Readonly<Record<string, readonly NavigationHistoryEntry[]>>
  >({})

  const syncTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const pendingStateSyncMapRef = useRef<Map<string, RelocationSnapshot>>(
    new Map()
  )
  const zenModeRef = useRef(zenMode)
  const topBarHoveredRef = useRef(false)
  const topBarRef = useRef<HTMLDivElement | null>(null)
  const snapshotRef = useRef<ReaderWindowSnapshot | null>(snapshot)
  const trackedTabIdsRef = useRef<Set<string>>(new Set())
  const relocationByTabRef = useRef(relocationByTab)
  const localResumeByTabRef = useRef(localResumeByTab)
  const instanceRef = useRef<ReaderDocumentInstance | null>(null)
  const appliedResumeTabsRef = useRef<Set<string>>(new Set())
  const fallbackSessionsRef = useRef<Map<string, UUID>>(new Map())
  const lastTelemetryMsRef = useRef(0)

  useLayoutEffect(() => {
    zenModeRef.current = zenMode
    snapshotRef.current = snapshot
    relocationByTabRef.current = relocationByTab
    localResumeByTabRef.current = localResumeByTab
  }, [zenMode, snapshot, relocationByTab, localResumeByTab])

  const applyWindowSnapshot = useCallback((next: ReaderWindowSnapshot) => {
    setSnapshot(next)
    const liveIds = new Set(next.tabs.map((tab) => tab.tabId))
    for (const trackedTabId of [...trackedTabIdsRef.current]) {
      if (!liveIds.has(trackedTabId)) {
        trackedTabIdsRef.current.delete(trackedTabId)
        appliedResumeTabsRef.current.delete(trackedTabId)
        fallbackSessionsRef.current.delete(trackedTabId)
        highlightColorMemory.clearTab(trackedTabId)
      }
    }
    for (const tab of next.tabs) {
      trackedTabIdsRef.current.add(tab.tabId)
    }
    for (const pendingTabId of pendingStateSyncMapRef.current.keys()) {
      if (!liveIds.has(pendingTabId)) {
        pendingStateSyncMapRef.current.delete(pendingTabId)
      }
    }
    const pruneByLiveIds = <T,>(
      prev: Readonly<Record<string, T>>
    ): Readonly<Record<string, T>> => {
      const keys = Object.keys(prev)
      if (!keys.some((k) => !liveIds.has(k))) return prev
      const nextMap: Record<string, T> = {}
      for (const k of keys) {
        if (liveIds.has(k) && prev[k] !== undefined) nextMap[k] = prev[k]
      }
      return nextMap
    }
    setRelocationByTab(pruneByLiveIds)
    setLocalResumeByTab(pruneByLiveIds)
    setHistoryByTab(pruneByLiveIds)
  }, [])

  const handleViewportSizeChange = useCallback(
    (widthPx: number, heightPx: number) => {
      setViewportSize((prev) =>
        prev.widthPx === widthPx && prev.heightPx === heightPx
          ? prev
          : { widthPx, heightPx }
      )
    },
    []
  )

  const activeTab = useMemo(() => {
    if (!snapshot) return null
    return (
      snapshot.tabs.find((tab) => tab.tabId === snapshot.activeTabId) ??
      snapshot.tabs[0] ??
      null
    )
  }, [snapshot])

  const instance =
    activeTab && instanceEntry?.tabId === activeTab.tabId
      ? instanceEntry.instance
      : null

  const { snapshot: settingsSnapshot, effectiveProfile } =
    useEffectiveReaderProfile(activeTab?.bookHash ?? "", false)

  const compiledStyle = useMemo(
    () =>
      compileReaderStyle(
        effectiveProfile,
        settingsSnapshot.customFonts,
        settingsSnapshot.fontUrlBase,
        false,
        viewportSize.widthPx,
        {
          isFixedLayout: instance?.metadata.isFixedLayout ?? false,
          viewportHeightPx: viewportSize.heightPx,
          useFontFaceFallback: shouldUseFontFaceFallback(
            settingsSnapshot.fontUrlBase
          ),
        }
      ),
    [
      effectiveProfile,
      settingsSnapshot.customFonts,
      settingsSnapshot.fontUrlBase,
      viewportSize.widthPx,
      viewportSize.heightPx,
      instance,
    ]
  )

  const compiledStyleRef = useRef(compiledStyle)
  const activeTabRef = useRef(activeTab)
  useLayoutEffect(() => {
    compiledStyleRef.current = compiledStyle
    activeTabRef.current = activeTab
    instanceRef.current = instance
  }, [compiledStyle, activeTab, instance])

  const flushBookCloseForTab = useCallback(
    async (tab: ReaderWindowTabDto): Promise<void> => {
      const flushFn = readerBridge.readerFlushBookClose
      if (!flushFn) return
      const reloc =
        pendingStateSyncMapRef.current.get(tab.tabId) ??
        relocationByTabRef.current[tab.tabId] ??
        null
      const localResume = localResumeByTabRef.current[tab.tabId] ?? null
      const locator = reloc?.locator ?? tab.currentLocator ?? localResume?.locator ?? null
      const telemetryLocator = locator ? toTelemetryLocator(locator, reloc?.unitOffset) : null
      if (!locator || !telemetryLocator) return
      const isFixed =
        locator.kind === "pdf" ||
        (activeTabRef.current?.tabId === tab.tabId &&
          instanceRef.current?.metadata.isFixedLayout === true)
      const renderMode: ReaderRenderMode = isFixed
        ? "fixed_page"
        : compiledStyleRef.current.paginatorAttributes.flow === "scrolled"
          ? "continuous_scroll"
          : "paginated"
      const sessionId =
        tab.sessionId ??
        fallbackSessionsRef.current.get(tab.tabId) ??
        (() => {
          const id = createCommandId()
          fallbackSessionsRef.current.set(tab.tabId, id)
          return id
        })()
      const tail: TelemetryEventInput = {
        bookId: tab.bookId,
        sessionId,
        monotonicMs: nextMonotonicMs(lastTelemetryMsRef),
        payload: {
          stream: "progress_sample",
          data: {
            locator: telemetryLocator,
            chapter_index:
              reloc !== null && Number.isInteger(reloc.sectionIndex) && reloc.sectionIndex >= 0
                ? reloc.sectionIndex
                : null,
            progression: clamp01(reloc?.fraction ?? localResume?.progression ?? tab.fraction),
            visible_start_offset:
              reloc?.unitOffset !== undefined && Number.isFinite(reloc.unitOffset)
                ? clamp01(reloc.unitOffset)
                : null,
            visible_end_offset: null,
            render_mode: renderMode,
            is_closing_flush: true,
          },
        },
      }
      await flushFn(tab.bookId, tail).catch(() => {})
    },
    []
  )

  const flushBookCloseForAllTabs = useCallback(async (): Promise<void> => {
    const tabs = snapshotRef.current?.tabs ?? []
    await Promise.all(tabs.map((tab) => flushBookCloseForTab(tab)))
  }, [flushBookCloseForTab])

  const closeTabById = useCallback(
    async (tabId: string): Promise<void> => {
      const tab = snapshotRef.current?.tabs.find((t) => t.tabId === tabId)
      if (tab) await flushBookCloseForTab(tab)
      pendingStateSyncMapRef.current.delete(tabId)
      trackedTabIdsRef.current.delete(tabId)
      appliedResumeTabsRef.current.delete(tabId)
      fallbackSessionsRef.current.delete(tabId)
      highlightColorMemory.clearTab(tabId)
      try {
        const next = await readerBridge.readerCloseTab(windowId, tabId)
        applyWindowSnapshot(next)
      } catch {
        // Ignore error if tab/window already closed.
      }
    },
    [applyWindowSnapshot, flushBookCloseForTab, windowId]
  )

  const flushPendingTabSync = useCallback(
    async (onlyTabId?: string): Promise<void> => {
      if (onlyTabId !== undefined) {
        const pending = pendingStateSyncMapRef.current.get(onlyTabId)
        pendingStateSyncMapRef.current.delete(onlyTabId)
        if (
          pendingStateSyncMapRef.current.size === 0 &&
          syncTimerRef.current !== null
        ) {
          clearTimeout(syncTimerRef.current)
          syncTimerRef.current = null
        }
        if (!pending) return
        await readerBridge
          .readerUpdateTabState({
            windowId,
            tabId: onlyTabId,
            currentLocator: pending.locator,
            fraction: pending.fraction,
          })
          .catch(() => {})
        return
      }

      if (syncTimerRef.current !== null) {
        clearTimeout(syncTimerRef.current)
        syncTimerRef.current = null
      }
      if (pendingStateSyncMapRef.current.size === 0) return
      const entries = Array.from(pendingStateSyncMapRef.current.entries())
      pendingStateSyncMapRef.current.clear()
      await Promise.all(
        entries.map(([tabId, reloc]) =>
          readerBridge
            .readerUpdateTabState({
              windowId,
              tabId,
              currentLocator: reloc.locator,
              fraction: reloc.fraction,
            })
            .catch(() => {})
        )
      )
    },
    [windowId]
  )

  useEffect(() => {
    let active = true
    let unlistenWindow: (() => void) | undefined
    let unlistenPreview: (() => void) | undefined

    const load = async () => {
      try {
        unlistenWindow = await readerBridge.listenReaderWindowState((next) => {
          if (active && next.windowId === windowId) {
            applyWindowSnapshot(next)
          }
        })
        unlistenPreview = await readerBridge.listenReaderTabDropPreview(
          (preview) => {
            if (active && preview.windowId === windowId) {
              setDropPreview(
                preview.insertIndex === null ? null : preview
              )
            }
          }
        )
        const initial = await readerBridge.readerGetWindowSnapshot(windowId)
        if (active) {
          applyWindowSnapshot(initial)
        }
      } catch {
        // Ignore if window closed mid-fetch.
      }
    }

    void load()
    return () => {
      active = false
      unlistenWindow?.()
      unlistenPreview?.()
      void flushPendingTabSync()
      void flushBookCloseForAllTabs()
    }
  }, [applyWindowSnapshot, flushBookCloseForAllTabs, flushPendingTabSync, windowId])

  useEffect(() => {
    if (typeof window === "undefined") return
    const onBeforeUnload = () => {
      void flushPendingTabSync()
      void flushBookCloseForAllTabs()
    }
    window.addEventListener("beforeunload", onBeforeUnload)
    return () => window.removeEventListener("beforeunload", onBeforeUnload)
  }, [flushBookCloseForAllTabs, flushPendingTabSync])

  useEffect(() => {
    let active = true
    let unlistenEviction: (() => void) | undefined
    void (async () => {
      try {
        const unlisten = await readerBridge.listenBookEviction?.((notice) => {
          if (!active) return
          const evictedIds = new Set(notice.book_ids)
          if (evictedIds.size === 0) return
          evictedIds.forEach((id) => dismissCrossDeviceProgress(id))
          const matched = (snapshotRef.current?.tabs ?? []).filter((tab) =>
            evictedIds.has(tab.bookId)
          )
          if (matched.length === 0) return
          void (async () => {
            for (const tab of matched) {
              if (!active) break
              await closeTabById(tab.tabId)
            }
          })()
        })
        if (!active) {
          unlisten?.()
          return
        }
        unlistenEviction = unlisten
      } catch {
        // Ignore if window closed mid-subscribe.
      }
    })()
    return () => {
      active = false
      unlistenEviction?.()
    }
  }, [closeTabById])

  const activeTabId = activeTab?.tabId ?? null
  const activeBookId = activeTab?.bookId ?? null

  useEffect(() => {
    if (!activeTabId || !activeBookId) return
    let cancelled = false
    void readerBridge
      .readerGetLocalResume?.(activeBookId)
      ?.then((resume) => {
        if (!cancelled && resume) {
          setLocalResumeByTab((prev) => ({ ...prev, [activeTabId]: resume }))
        }
      })
      .catch(() => {})
    void readerBridge
      .readerQueryCrossDeviceProgress?.(activeBookId)
      ?.then((prompt) => {
        if (!cancelled) {
          setQueriedCrossDeviceByBook((prev) => ({ ...prev, [activeBookId]: prompt }))
        }
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [activeBookId, activeTabId])

  const activeLocalResume = activeTab ? localResumeByTab[activeTab.tabId] ?? null : null
  useEffect(() => {
    if (!activeTab || !instance || !activeLocalResume) return
    if (appliedResumeTabsRef.current.has(activeTab.tabId)) return
    appliedResumeTabsRef.current.add(activeTab.tabId)
    if (activeTab.currentLocator !== null) return
    const currentReloc = relocationByTabRef.current[activeTab.tabId]
    if (
      currentReloc &&
      JSON.stringify(currentReloc.locator) === JSON.stringify(activeLocalResume.locator)
    ) {
      return
    }
    void instance.goToLocator(activeLocalResume.locator).catch(() => {})
  }, [activeLocalResume, activeTab, instance])

  useEffect(() => {
    if (typeof document === "undefined") return
    document.title = activeTab
      ? `${activeTab.title} - ShiroReader`
      : "ShiroReader"
  }, [activeTab])

  const toggleZenMode = useCallback(() => {
    const next = !zenModeRef.current
    zenModeRef.current = next
    setZenMode(next)
    topBarHoveredRef.current = false
    setZenTopHover(false)
    setZenBottomHover(false)
    if (next) {
      setTocOpen(false)
      setSettingsOpen(false)
    }
    void getCurrentWindow().setFullscreen(next).catch(() => {})
  }, [])

  const handleTabContextMenuOpenChange = useCallback((open: boolean) => {
    setTabContextMenuOpen(open)
    if (!open) {
      let stillHovered: boolean
      try {
        stillHovered = topBarRef.current?.matches(":hover") === true
      } catch {
        stillHovered = false
      }
      topBarHoveredRef.current = stillHovered
      if (zenModeRef.current && !stillHovered) {
        setZenTopHover(false)
      }
    }
  }, [])

  const handleCloseWindow = useCallback(() => {
    void (async () => {
      await flushPendingTabSync()
      await flushBookCloseForAllTabs()
      for (const tab of snapshotRef.current?.tabs ?? []) {
        trackedTabIdsRef.current.delete(tab.tabId)
        appliedResumeTabsRef.current.delete(tab.tabId)
        fallbackSessionsRef.current.delete(tab.tabId)
        highlightColorMemory.clearTab(tab.tabId)
      }
      await getCurrentWindow().close().catch(() => {})
    })()
  }, [flushBookCloseForAllTabs, flushPendingTabSync])

  useEffect(() => {
    if (typeof window === "undefined") return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "F11") {
        event.preventDefault()
        toggleZenMode()
      } else if (
        event.key === "Escape" &&
        zenMode &&
        !event.defaultPrevented &&
        !tabContextMenuOpen &&
        !pendingExternalLink
      ) {
        toggleZenMode()
      }
    }
    window.addEventListener("keydown", handleKeyDown)
    return () => window.removeEventListener("keydown", handleKeyDown)
  }, [pendingExternalLink, tabContextMenuOpen, toggleZenMode, zenMode])

  const scheduleTabRelocationSync = useCallback(
    (tabId: string, relocation: RelocationSnapshot) => {
      pendingStateSyncMapRef.current.set(tabId, relocation)
      if (syncTimerRef.current !== null) return
      syncTimerRef.current = setTimeout(() => {
        syncTimerRef.current = null
        void flushPendingTabSync()
      }, STATE_SYNC_THROTTLE_MS)
    },
    [flushPendingTabSync]
  )

  const handleCloseOtherTabs = async (keepTabId: string) => {
    if (!snapshot) return
    for (const tab of snapshot.tabs.filter((t) => t.tabId !== keepTabId)) {
      await closeTabById(tab.tabId)
    }
  }

  const handleCloseRightTabs = async (tabId: string) => {
    if (!snapshot) return
    const idx = snapshot.tabs.findIndex((t) => t.tabId === tabId)
    if (idx < 0) return
    for (const tab of snapshot.tabs.slice(idx + 1)) {
      await closeTabById(tab.tabId)
    }
  }

  const handleReportMetrics = useCallback(
    (heightPx: number, dragWidthPx: number) => {
      void readerBridge
        .readerReportTabStripMetrics(windowId, heightPx, dragWidthPx)
        .catch(() => {})
    },
    [windowId]
  )

  const activeRelocation = activeTab
    ? relocationByTab[activeTab.tabId] ?? null
    : null
  const annotations = useBookAnnotations(activeTab?.bookId)
  const activeBookmark = useMemo(
    () => findMatchingBookmark(annotations.bookmarks, activeRelocation),
    [annotations.bookmarks, activeRelocation]
  )
  const activeFraction = activeRelocation?.fraction ?? activeTab?.fraction ?? 0
  const activeHistory = activeTab ? historyByTab[activeTab.tabId] ?? [] : []
  const activeChapterTitle = useMemo(() => {
    if (!instance || activeRelocation?.activeTocIndex === null || activeRelocation?.activeTocIndex === undefined) {
      return null
    }
    return instance.navigation.toc[activeRelocation.activeTocIndex]?.title ?? null
  }, [instance, activeRelocation])

  const pushTabHistory = (
    tabId: string,
    snapshotOverride?: RelocationSnapshot | null
  ) => {
    const currentLoc =
      snapshotOverride?.locator ??
      relocationByTab[tabId]?.locator ??
      snapshot?.tabs.find((t) => t.tabId === tabId)?.currentLocator ??
      null
    if (!currentLoc) return
    const currentFrac =
      snapshotOverride?.fraction ??
      relocationByTab[tabId]?.fraction ??
      snapshot?.tabs.find((t) => t.tabId === tabId)?.fraction ??
      0

    setHistoryByTab((prev) => {
      const existing = prev[tabId] ?? []
      const next = [...existing, { locator: currentLoc, fraction: currentFrac }]
      if (next.length > MAX_NAVIGATION_HISTORY) {
        next.splice(0, next.length - MAX_NAVIGATION_HISTORY)
      }
      return { ...prev, [tabId]: next }
    })
  }

  const handleGoBack = () => {
    if (!activeTab || !instance) return
    const stack = historyByTab[activeTab.tabId] ?? []
    const last = stack[stack.length - 1]
    if (!last) return
    setHistoryByTab((prev) => ({
      ...prev,
      [activeTab.tabId]: (prev[activeTab.tabId] ?? []).slice(0, -1),
    }))
    void instance.goToLocator(last.locator).catch(() => {})
  }

  const handleCloseTab = useCallback(
    (tabId: string) => {
      void closeTabById(tabId)
    },
    [closeTabById]
  )

  const liveCrossDevicePrompt = useCrossDeviceProgress(activeBookId)
  const targetRemoteProgress = useMemo(
    () =>
      pickLatestRemoteDevice(
        liveCrossDevicePrompt ??
          (activeBookId ? queriedCrossDeviceByBook[activeBookId] ?? null : null)
      ),
    [activeBookId, liveCrossDevicePrompt, queriedCrossDeviceByBook]
  )
  const promptKey = targetRemoteProgress
    ? `${targetRemoteProgress.deviceId}:${targetRemoteProgress.updatedAt}`
    : null
  const showCrossDeviceBanner =
    activeTab !== null &&
    targetRemoteProgress !== null &&
    promptKey !== null &&
    dismissedPromptKeyByBook[activeTab.bookId] !== promptKey

  const dismissActiveCrossDevicePrompt = () => {
    if (!activeTab || !promptKey) return
    setDismissedPromptKeyByBook((prev) => ({ ...prev, [activeTab.bookId]: promptKey }))
    setQueriedCrossDeviceByBook((prev) => ({ ...prev, [activeTab.bookId]: null }))
    dismissCrossDeviceProgress(activeTab.bookId)
  }

  const handleJumpCrossDeviceProgress = () => {
    if (!activeTab || !targetRemoteProgress || !instance) return
    pushTabHistory(activeTab.tabId)
    void instance.goToLocator(targetRemoteProgress.locator).catch(() => {})
    dismissActiveCrossDevicePrompt()
  }

  const showTopChrome = !zenMode || zenTopHover
  const showBottomChrome = !zenMode || zenBottomHover
  const capabilities = instance?.capabilities ?? REFLOW_DEFAULT_CAPS

  return (
    <div
      data-reader-root=""
      className="relative flex h-dvh w-screen flex-col overflow-hidden bg-background text-foreground"
    >
      {zenMode && (
        <div
          aria-hidden="true"
          onMouseEnter={() => setZenTopHover(true)}
          className="fixed inset-x-0 top-0 z-40 h-6"
        />
      )}

      {showTopChrome && snapshot && (
        <div
          ref={topBarRef}
          onMouseEnter={() => {
            topBarHoveredRef.current = true
          }}
          onMouseLeave={() => {
            topBarHoveredRef.current = false
            if (zenMode && !tabContextMenuOpen) setZenTopHover(false)
          }}
          className={
            zenMode ? "fixed inset-x-0 top-0 z-50 shadow-raised" : "shrink-0"
          }
        >
          <ReaderTabStrip
            windowId={windowId}
            tabs={snapshot.tabs}
            activeTabId={snapshot.activeTabId}
            otherWindows={snapshot.otherWindows}
            canCrossWindowPointerHitTest={
              snapshot.canCrossWindowPointerHitTest
            }
            dropPreview={dropPreview}
            tocOpen={tocOpen}
            settingsOpen={settingsOpen}
            zenMode={zenMode}
            isBookmarked={activeBookmark !== null}
            bookmarkDisabled={!activeTab || !instance || !activeRelocation}
            onContextMenuOpenChange={handleTabContextMenuOpenChange}
            onActivateTab={(tabId) => {
              void (async () => {
                if (activeTab && activeTab.tabId !== tabId) {
                  await flushBookCloseForTab(activeTab)
                }
                await flushPendingTabSync()
                const next = await readerBridge.readerActivateTab(
                  windowId,
                  tabId
                )
                applyWindowSnapshot(next)
              })().catch(() => {})
            }}
            onReorderTabs={(tabIds) => {
              void readerBridge
                .readerReorderTabs(windowId, tabIds)
                .then(applyWindowSnapshot)
                .catch(() => {})
            }}
            onCloseTab={handleCloseTab}
            onCloseOtherTabs={(tabId) => {
              void handleCloseOtherTabs(tabId)
            }}
            onCloseRightTabs={(tabId) => {
              void handleCloseRightTabs(tabId)
            }}
            onMoveTabToWindow={(tabId, targetWindowId) => {
              void (async () => {
                await flushPendingTabSync(tabId)
                await readerBridge.readerMoveTabToWindow(
                  windowId,
                  tabId,
                  targetWindowId
                )
              })().catch(() => {})
            }}
            onTearOffTab={(tabId) => {
              void (async () => {
                await flushPendingTabSync(tabId)
                await readerBridge.readerTearOffTab(windowId, tabId)
              })().catch(() => {})
            }}
            onDragStart={(wid, tabId) => {
              void readerBridge.readerDragStart(wid, tabId).catch(() => {})
            }}
            onDragOver={(wid, cx, cy) => {
              void readerBridge.readerDragOver(wid, cx, cy).catch(() => {})
            }}
            onDragCommit={(wid, cx, cy) => {
              void (async () => {
                await flushPendingTabSync()
                await readerBridge.readerDragCommit(wid, cx, cy)
              })().catch(() => {})
            }}
            onDragCancel={(wid) => {
              void readerBridge.readerDragCancel(wid).catch(() => {})
            }}
            onReportMetrics={handleReportMetrics}
            onToggleToc={() => setTocOpen((v) => !v)}
            onToggleBookmark={() => {
              if (!activeTab || !activeRelocation) return
              void bookAnnotationStore.toggleBookmark(
                activeTab.bookId,
                activeRelocation
              )
            }}
            onToggleSettings={() => setSettingsOpen((v) => !v)}
            onToggleZen={toggleZenMode}
            onCloseWindow={handleCloseWindow}
          />
        </div>
      )}

      {showTopChrome && !snapshot && (
        <header
          className={cn(
            "flex h-10 items-center justify-between border-b border-sidebar-border bg-sidebar px-2 text-sidebar-foreground select-none",
            zenMode
              ? "fixed inset-x-0 top-0 z-50 shadow-raised"
              : "shrink-0"
          )}
        >
          <div data-tauri-drag-region="" className="h-full flex-1" />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("local.window.close")}
            onClick={handleCloseWindow}
          >
            <X aria-hidden="true" />
          </Button>
        </header>
      )}

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {tocOpen && activeTab && (
          <aside
            aria-label={t("local.reader.toc.title")}
            className="flex w-72 shrink-0 flex-col border-r border-sidebar-border bg-sidebar text-sidebar-foreground"
          >
            <div className="flex shrink-0 items-center gap-2 border-b border-sidebar-border px-4 py-2.5">
              <span className="text-base font-semibold">
                {navPanelTab === "bookmarks"
                  ? t("local.reader.bookmark.title")
                  : navPanelTab === "highlights"
                    ? t("local.reader.highlight.title")
                    : t("local.reader.toc.title")}
              </span>
            </div>
            <ReaderNavigationPanel
              bookId={activeTab.bookId}
              toc={instance?.navigation.toc ?? []}
              navigation={instance?.navigation ?? null}
              activeTocIndex={activeRelocation?.activeTocIndex ?? null}
              activeTab={navPanelTab}
              onActiveTabChange={setNavPanelTab}
              onSelectTocNode={(node) => {
                if (!node.locator || !instance) return
                pushTabHistory(activeTab.tabId)
                void instance.goToLocator(node.locator).catch(() => {})
              }}
              onSelectBookmark={(bookmark) => {
                if (!instance) return
                pushTabHistory(activeTab.tabId)
                void instance.goToLocator(bookmark.locator).catch(() => {})
              }}
              onSelectHighlight={(highlight) => {
                if (!instance) return
                pushTabHistory(activeTab.tabId)
                void instance
                  .goToLocator(
                    highlightLocatorToNavigationLocator(highlight.locator),
                    { align: "center" }
                  )
                  .catch(() => {})
              }}
              onExternalLink={(url, title) =>
                setPendingExternalLink({ url, title })
              }
              className="min-h-0 flex-1"
            />
          </aside>
        )}

        <main className="relative flex min-h-0 min-w-0 flex-1">
          {showCrossDeviceBanner && targetRemoteProgress && (
            <div
              role="status"
              aria-live="polite"
              className="absolute top-3 left-1/2 z-30 flex max-w-[calc(100%-2rem)] -translate-x-1/2 items-center gap-2 rounded-lg border border-border bg-popover/95 px-3 py-2 text-xs text-popover-foreground shadow-raised backdrop-blur-sm"
            >
              <span className="truncate">
                {t("local.reader.cross_device_progress.banner")
                  .replace(
                    "{progress}",
                    `${Math.round(clamp01(targetRemoteProgress.progression) * 100)}%`
                  )
                  .replace(
                    "{device}",
                    targetRemoteProgress.deviceAlias?.trim() ||
                      targetRemoteProgress.deviceModel
                  )}
              </span>
              <Button
                type="button"
                size="sm"
                disabled={!instance}
                onClick={handleJumpCrossDeviceProgress}
              >
                {t("local.reader.cross_device_progress.jump")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={dismissActiveCrossDevicePrompt}
              >
                {t("local.reader.cross_device_progress.dismiss")}
              </Button>
            </div>
          )}
          {activeTab ? (
            <ReaderViewport
              key={activeTab.tabId}
              tabId={activeTab.tabId}
              bookId={activeTab.bookId}
              bookHash={activeTab.bookHash}
              format={activeTab.format}
              title={activeTab.title}
              reattachSessionId={activeTab.sessionId}
              manageSessionLifecycleInFrontend={false}
              keepBackendSessionOnUnmount={true}
              initialLocator={
                activeRelocation?.locator ??
                activeTab.currentLocator ??
                activeLocalResume?.locator ??
                undefined
              }
              compiledStyle={compiledStyle}
              tapZonesEnabled={effectiveProfile.behavior.tapZonesEnabled}
              onViewportSizeChange={handleViewportSizeChange}
              onInstanceReady={(nextInstance) =>
                setInstanceEntry((prev) =>
                  nextInstance
                    ? { tabId: activeTab.tabId, instance: nextInstance }
                    : prev?.tabId === activeTab.tabId
                      ? null
                      : prev
                )
              }
              onSessionChange={(sid) => {
                void readerBridge
                  .readerUpdateTabState({
                    windowId,
                    tabId: activeTab.tabId,
                    sessionId: sid,
                  })
                  .catch(() => {})
              }}
              onRelocate={(reloc) => {
                setRelocationByTab((prev) => ({
                  ...prev,
                  [activeTab.tabId]: reloc,
                }))
                scheduleTabRelocationSync(activeTab.tabId, reloc)
              }}
              onExternalLink={(url) => setPendingExternalLink({ url })}
              onInternalLink={(_href, before) =>
                pushTabHistory(activeTab.tabId, before)
              }
              onUnsupportedFormat={() => handleCloseTab(activeTab.tabId)}
              onKeyCommand={(_event, cmd) => {
                if (cmd === "toggle_zen") {
                  toggleZenMode()
                } else if (
                  cmd === "escape" &&
                  zenMode &&
                  !tabContextMenuOpen &&
                  !pendingExternalLink
                ) {
                  toggleZenMode()
                }
              }}
            />
          ) : (
            <div className="grid flex-1 place-items-center text-sm text-muted-foreground">
              {t("local.reader.empty")}
            </div>
          )}
        </main>

        {settingsOpen && activeTab && (
          <aside
            aria-label={t("local.reader.settings.title")}
            className="flex w-80 shrink-0 flex-col border-l border-sidebar-border bg-sidebar text-sidebar-foreground"
          >
            <ReaderSettingsPanel
              bookHash={activeTab.bookHash}
              capabilities={capabilities}
              isMobile={false}
              className="min-h-0 flex-1"
            />
          </aside>
        )}
      </div>

      {zenMode && (
        <div
          aria-hidden="true"
          onMouseEnter={() => setZenBottomHover(true)}
          className="fixed inset-x-0 bottom-0 z-40 h-6"
        />
      )}

      {showBottomChrome && activeTab && (
        <footer
          onMouseLeave={() => {
            if (zenMode) setZenBottomHover(false)
          }}
          className={cn(
            "border-t border-sidebar-border bg-sidebar text-sidebar-foreground",
            zenMode ? "fixed inset-x-0 bottom-0 z-50 shadow-raised" : "shrink-0"
          )}
        >
          <ProgressScrubber
            fraction={activeFraction}
            pageStats={activeRelocation?.pageStats ?? null}
            activeChapterTitle={activeChapterTitle}
            canGoBack={activeHistory.length > 0}
            backFraction={activeHistory[activeHistory.length - 1]?.fraction}
            disabled={!instance}
            onCommitFraction={(fraction) => {
              if (!instance) return
              pushTabHistory(activeTab.tabId)
              void instance.goToFraction(fraction).catch(() => {})
            }}
            onGoBack={handleGoBack}
          />
        </footer>
      )}

      <ExternalLinkConfirmDialog
        link={pendingExternalLink}
        onClose={() => setPendingExternalLink(null)}
      />

      <div
        data-floating-dock=""
        className="pointer-events-none fixed right-4 bottom-16 z-[100] flex max-w-[calc(100vw-2rem)] flex-col items-end gap-2"
      >
        <ApiErrorAlerts />
      </div>
    </div>
  )
}
