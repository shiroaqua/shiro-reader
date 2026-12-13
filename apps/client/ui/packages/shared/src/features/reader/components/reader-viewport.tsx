import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react"
import { AlertCircle, RotateCcw } from "lucide-react"
import {
  BOOK_FILE_ERROR_CODES,
  READER_ERROR_CODES,
  readerBridge,
} from "@shiro/ui-shared/api/reader-bridge"
import {
  CommandError,
  isCommandErrorPayload,
} from "@shiro/ui-shared/api/tauri-bridge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Skeleton } from "@shiro/ui-shared/components/ui/skeleton"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import { BACK_PRIORITY } from "@shiro/ui-shared/lib/back-navigation"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  useTranslation,
  type LocalTranslationKey,
} from "@shiro/ui-shared/lib/i18n"
import type {
  PageTurnDirection,
  ReaderRenderMode,
  TelemetryEpubPointTarget,
  TelemetryEventInput,
  TelemetryNavigationLocator,
  TelemetryPayload,
  TelemetryPdfDestination,
  UUID,
} from "@shiro/ui-shared/lib/types"
import { cn } from "cn"
import { useBookAnnotations } from "../annotations/book-annotation-store"
import {
  aggregateOverlappingSpansByStyle,
  highlightAppearancesEqual,
  highlightLocatorsEqual,
  isSameRelocationPosition,
  normalizeEpubHrefKey,
} from "../annotations/locators"
import type { HighlightItem } from "../contracts/annotations"
import type {
  ActiveHighlightTapPayload,
  BookFormat,
  EngineCapabilities,
  FixedZoomMode,
  FootnotePayload,
  NavigationLocator,
  ReaderDocumentInstance,
  RelocationSnapshot,
} from "../contracts/engine"
import type { SelectionContext } from "../contracts/selection"
import type {
  CompiledReaderStyle,
  DetectedDocumentSurface,
} from "../contracts/settings"
import { readerEngineRegistry } from "../engine/engine-registry"
import { UnsupportedFormatError } from "../engine/unsupported-pdf-engine"
import { resolveEffectiveViewportSurface } from "../settings/style-compiler"
import {
  SelectionActionRegistry,
  selectionActionRegistry,
} from "../selection/action-registry"
import type { SafeViewportInsets } from "../selection/geometry"
import {
  resolveReaderKeyCommand,
  resolveViewportTapCommand,
  type ReaderKeyCommand,
  type ReaderTapCommand,
} from "../workspace/input-commands"
import {
  ExternalLinkConfirmDialog,
  type PendingExternalLink,
} from "./external-link-confirm-dialog"
import { FixedZoomControls } from "./fixed-zoom-controls"
import { FootnotePopover } from "./footnote-popover"
import {
  SelectionToolbar,
  type SelectionToolbarViewportBounds,
} from "./selection-toolbar"

interface TappedHighlightSession {
  readonly tap: ActiveHighlightTapPayload
  readonly selection: SelectionContext
  readonly initialHighlight: HighlightItem
}

const PROGRESS_TELEMETRY_DEBOUNCE_MS = 1000
const NAVIGATION_HINT_TTL_MS = 2000

function clamp01(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.min(1, Math.max(0, value))
}

function nextMonotonicMs(lastRef: { current: number }): number {
  const raw =
    typeof performance !== "undefined" && Number.isFinite(performance.now())
      ? Math.round(performance.now())
      : Date.now()
  const clamped = Math.max(0, raw)
  const next = Math.max(lastRef.current, clamped)
  lastRef.current = next
  return next
}

function resolveTelemetryRenderMode(
  snapshot: RelocationSnapshot,
  instance: ReaderDocumentInstance | null,
  style: CompiledReaderStyle
): ReaderRenderMode {
  if (
    snapshot.locator.kind === "pdf" ||
    instance?.metadata.isFixedLayout === true
  ) {
    return "fixed_page"
  }
  return style.paginatorAttributes.flow === "scrolled"
    ? "continuous_scroll"
    : "paginated"
}

function toTelemetryNavigationLocator(
  snapshot: RelocationSnapshot
): TelemetryNavigationLocator | null {
  const { locator } = snapshot
  if (locator.kind === "pdf") {
    let destination: TelemetryPdfDestination
    if (locator.target.kind === "page_only") {
      destination = { kind: "page_only", page_index: locator.page_index }
    } else if (locator.target.kind === "fit_page") {
      destination = { kind: "fit_page", page_index: locator.page_index }
    } else if (locator.target.kind === "fit_h") {
      destination = {
        kind: "fit_h",
        page_index: locator.page_index,
        top: locator.target.top ?? null,
      }
    } else {
      destination = {
        kind: "xyz",
        page_index: locator.page_index,
        left: locator.target.left ?? null,
        top: locator.target.top ?? null,
        zoom: locator.target.zoom ?? null,
      }
    }
    return { format: "pdf", destination }
  }

  const resourcePath = normalizeEpubHrefKey(locator.href)
  if (!resourcePath) return null
  const fragment =
    locator.target.kind === "fragment"
      ? locator.target.fragment.trim() || null
      : null
  const target: TelemetryEpubPointTarget =
    locator.target.kind === "cfi" && locator.target.cfi.trim().length > 0
      ? { kind: "cfi", value: locator.target.cfi.trim() }
      : { kind: "unit_offset", value: clamp01(snapshot.unitOffset ?? 0) }
  return {
    format: "epub",
    resource_path: resourcePath,
    fragment,
    target,
  }
}

function buildProgressSamplePayload(
  snapshot: RelocationSnapshot,
  renderMode: ReaderRenderMode,
  isClosingFlush: boolean
): TelemetryPayload | null {
  const locator = toTelemetryNavigationLocator(snapshot)
  if (!locator) return null
  return {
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
      render_mode: renderMode,
      is_closing_flush: isClosingFlush,
    },
  }
}

function classifyPageTurn(
  prev: RelocationSnapshot,
  next: RelocationSnapshot,
  hint: PageTurnDirection | null
): { readonly direction: PageTurnDirection; readonly page_delta: number } {
  const pageDeltaFromStats =
    prev.pageStats && next.pageStats
      ? Math.abs(next.pageStats.current - prev.pageStats.current)
      : null
  const sectionDelta = Math.abs(next.sectionIndex - prev.sectionIndex)
  const fractionDelta = Math.abs(next.fraction - prev.fraction)

  const page_delta = Math.max(
    1,
    pageDeltaFromStats !== null && pageDeltaFromStats > 0
      ? pageDeltaFromStats
      : sectionDelta > 0
        ? sectionDelta
        : 1
  )

  const isLargeJump =
    hint === "jump" ||
    sectionDelta > 1 ||
    fractionDelta >= 0.05 ||
    (pageDeltaFromStats !== null && pageDeltaFromStats > 2)

  if (isLargeJump) {
    return { direction: "jump", page_delta }
  }

  let signedDelta = 0
  if (
    prev.pageStats &&
    next.pageStats &&
    next.pageStats.current !== prev.pageStats.current
  ) {
    signedDelta = next.pageStats.current - prev.pageStats.current
  } else if (next.sectionIndex !== prev.sectionIndex) {
    signedDelta = next.sectionIndex - prev.sectionIndex
  } else if (next.fraction !== prev.fraction) {
    signedDelta = next.fraction - prev.fraction
  } else if (
    prev.unitOffset !== undefined &&
    next.unitOffset !== undefined &&
    next.unitOffset !== prev.unitOffset
  ) {
    signedDelta = next.unitOffset - prev.unitOffset
  }

  if (signedDelta > 0) return { direction: "forward", page_delta }
  if (signedDelta < 0) return { direction: "backward", page_delta }
  return { direction: hint ?? "forward", page_delta }
}

export const READER_COMMAND_ERROR_BY_CODE: Readonly<
  Record<number, LocalTranslationKey>
> = {
  2006: "local.reader.error.book_not_found",
  [BOOK_FILE_ERROR_CODES.NOT_FOUND]: "local.reader.error.book_file_not_found",
  3005: "local.reader.error.runtime_not_ready",
  [READER_ERROR_CODES.SESSION_NOT_FOUND]:
    "local.reader.error.session_not_found",
  [READER_ERROR_CODES.ENTRY_NOT_FOUND]: "local.reader.error.entry_not_found",
  [READER_ERROR_CODES.UNSUPPORTED_FORMAT]:
    "local.reader.error.unsupported_format",
  [READER_ERROR_CODES.CORRUPTED_EPUB]: "local.reader.error.corrupted_epub",
  [READER_ERROR_CODES.ENTRY_TOO_LARGE]: "local.reader.error.entry_too_large",
  [READER_ERROR_CODES.INVALID_FONT_FILE]:
    "local.reader.error.invalid_font_file",
  [READER_ERROR_CODES.FONT_TOO_LARGE]: "local.reader.error.font_too_large",
  [READER_ERROR_CODES.FONT_NOT_FOUND]: "local.reader.error.font_not_found",
}

// Fallback reader-UI copy for v21 CAS / asset-availability error codes (4001..4199 in catalog.rs).
const READER_CAS_ERROR_BY_CODE: Readonly<Record<number, LocalTranslationKey>> = {
  4002: "local.reader.error.book_file_not_found", // sync.adjudication.asset_not_in_cas
  4105: "local.reader.error.corrupted_epub", // cas.corrupt_book
  4106: "local.reader.error.book_file_not_found", // cas.policy_rejected
  4107: "local.reader.error.open_failed", // cas.sandbox_timeout
}

export const READER_COMMAND_ERROR_BY_KEY: Readonly<
  Record<string, LocalTranslationKey>
> = {
  "library.book.not_found": "local.reader.error.book_not_found",
  "library.book.file.not_found": "local.reader.error.book_file_not_found",
  "client.runtime.not_ready": "local.reader.error.runtime_not_ready",
  "client.reader.session_not_found": "local.reader.error.session_not_found",
  "client.reader.entry_not_found": "local.reader.error.entry_not_found",
  "client.reader.unsupported_format": "local.reader.error.unsupported_format",
  "client.reader.corrupted_epub": "local.reader.error.corrupted_epub",
  "client.reader.entry_too_large": "local.reader.error.entry_too_large",
  "client.reader.invalid_font_file": "local.reader.error.invalid_font_file",
  "client.reader.font_too_large": "local.reader.error.font_too_large",
  "client.reader.font_not_found": "local.reader.error.font_not_found",
  "sync.adjudication.asset_not_in_cas":
    "local.reader.error.book_file_not_found",
  "cas.corrupt_book": "local.reader.error.corrupted_epub",
  "cas.policy_rejected": "local.reader.error.book_file_not_found",
  "cas.sandbox_timeout": "local.reader.error.open_failed",
  "cas.blob.not_found": "local.reader.error.book_file_not_found",
  "cas.object.not_found": "local.reader.error.book_file_not_found",
  "cas.not_found": "local.reader.error.book_file_not_found",
  "cas.missing": "local.reader.error.book_file_not_found",
  "cas.rejected": "local.reader.error.book_file_not_found",
  "cas.corrupted": "local.reader.error.corrupted_epub",
  "cas.hash_mismatch": "local.reader.error.corrupted_epub",
  "cas.entry_too_large": "local.reader.error.entry_too_large",
  "cas.read_limit_exceeded": "local.reader.error.entry_too_large",
  "cas.container.entry_not_found": "local.reader.error.entry_not_found",
  "cas.container.corrupted": "local.reader.error.corrupted_epub",
  "cas.container.entry_too_large": "local.reader.error.entry_too_large",
  "cas.container.unsupported_format": "local.reader.error.unsupported_format",
}

function resolveCasErrorKey(key: string): LocalTranslationKey {
  if (
    key.includes("too_large") ||
    key.includes("limit") ||
    key.includes("bound")
  ) {
    return "local.reader.error.entry_too_large"
  }
  if (key.includes("entry_not_found")) {
    return "local.reader.error.entry_not_found"
  }
  if (key.includes("unsupported")) {
    return "local.reader.error.unsupported_format"
  }
  if (
    key.includes("corrupt") ||
    key.includes("hash") ||
    key.includes("checksum") ||
    key.includes("integrity")
  ) {
    return "local.reader.error.corrupted_epub"
  }
  return "local.reader.error.book_file_not_found"
}

function resolveReaderCommandErrorKey(
  code: number,
  key: string
): LocalTranslationKey | undefined {
  if (code < 4001 || code > 4199) {
    const legacyMapped =
      READER_COMMAND_ERROR_BY_CODE[code] ?? READER_COMMAND_ERROR_BY_KEY[key]
    if (legacyMapped) return legacyMapped
  } else {
    const byKey = READER_COMMAND_ERROR_BY_KEY[key]
    if (byKey) return byKey
    if (key.startsWith("cas.")) {
      return resolveCasErrorKey(key)
    }
    const byCode = READER_CAS_ERROR_BY_CODE[code]
    if (byCode) return byCode
    return code < 4100
      ? "local.reader.error.book_file_not_found"
      : "local.reader.error.corrupted_epub"
  }
  if (key.startsWith("cas.")) {
    return resolveCasErrorKey(key)
  }
  return undefined
}

export function resolveReaderOpenErrorMessage(
  err: unknown,
  t: (key: LocalTranslationKey) => string
): string {
  const payload =
    err instanceof CommandError
      ? err.payload
      : isCommandErrorPayload(err)
        ? err
        : null
  if (payload !== null) {
    const mappedKey = resolveReaderCommandErrorKey(payload.code, payload.key)
    return t(mappedKey ?? "local.reader.error.open_failed")
  }
  if (err instanceof UnsupportedFormatError) {
    return t("local.reader.error.unsupported_format")
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return err.message
  }
  return t("local.reader.error.open_failed")
}

const DEFAULT_FALLBACK_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
}

export interface ReaderViewportProps {
  readonly tabId: string
  readonly bookId: string
  readonly bookHash: string
  readonly format: BookFormat
  readonly title: string
  readonly reattachSessionId?: string | null | undefined
  readonly manageSessionLifecycleInFrontend?: boolean | undefined
  readonly keepBackendSessionOnUnmount?: boolean | undefined
  readonly initialLocator?: NavigationLocator | undefined
  readonly compiledStyle: CompiledReaderStyle
  readonly inheritOuterSurfaceBackground?: boolean | undefined
  readonly tapZonesEnabled?: boolean | undefined
  readonly safeInsets?: SafeViewportInsets | undefined
  readonly selectionRegistry?: SelectionActionRegistry | undefined
  readonly className?: string | undefined
  readonly onDocumentSurfaceChange?:
    | ((surface: DetectedDocumentSurface | null) => void)
    | undefined
  readonly onInstanceReady?: ((instance: ReaderDocumentInstance | null) => void) | undefined
  readonly onRelocate?: ((snapshot: RelocationSnapshot) => void) | undefined
  readonly onSessionChange?: ((sessionId: string) => void) | undefined
  readonly onSelectionChange?: ((selection: SelectionContext | null) => void) | undefined
  readonly onToggleChrome?: (() => void) | undefined
  readonly onViewportTap?: ((normX: number, normY: number, command: ReaderTapCommand) => void) | undefined
  readonly onKeyCommand?: ((event: KeyboardEvent, command: ReaderKeyCommand) => void) | undefined
  readonly onExternalLink?: ((url: string) => void) | undefined
  readonly onInternalLink?: ((href: string, before: RelocationSnapshot | null) => void) | undefined
  readonly onUnsupportedFormat?: (() => void) | undefined
  readonly onViewportWidthChange?: ((widthPx: number) => void) | undefined
  readonly onViewportSizeChange?: ((widthPx: number, heightPx: number) => void) | undefined
}

export function ReaderViewport({
  tabId,
  bookId,
  bookHash,
  format,
  title,
  reattachSessionId,
  manageSessionLifecycleInFrontend = true,
  keepBackendSessionOnUnmount = true,
  initialLocator,
  compiledStyle,
  inheritOuterSurfaceBackground = false,
  tapZonesEnabled = false,
  safeInsets,
  selectionRegistry,
  className,
  onDocumentSurfaceChange,
  onInstanceReady,
  onRelocate,
  onSessionChange,
  onSelectionChange,
  onToggleChrome,
  onViewportTap,
  onKeyCommand,
  onExternalLink,
  onInternalLink,
  onUnsupportedFormat,
  onViewportWidthChange,
  onViewportSizeChange,
}: ReaderViewportProps) {
  const { t } = useTranslation()
  const rootRef = useRef<HTMLDivElement | null>(null)
  const hostRef = useRef<HTMLDivElement | null>(null)
  const instanceRef = useRef<ReaderDocumentInstance | null>(null)
  const [instance, setInstance] = useState<ReaderDocumentInstance | null>(null)
  const [relocation, setRelocation] = useState<RelocationSnapshot | null>(null)
  const [selection, setSelection] = useState<SelectionContext | null>(null)
  const [isLoading, setIsLoading] = useState(true)
  const [openError, setOpenError] = useState<{ readonly error: unknown } | null>(
    null
  )
  const [pendingExternalLink, setPendingExternalLink] =
    useState<PendingExternalLink | null>(null)
  const [activeFootnote, setActiveFootnote] = useState<FootnotePayload | null>(
    null
  )
  const [activeHighlightTap, setActiveHighlightTap] =
    useState<ActiveHighlightTapPayload | null>(null)
  const [tappedHighlightSession, setTappedHighlightSession] =
    useState<TappedHighlightSession | null>(null)
  const [fixedZoom, setFixedZoom] = useState<FixedZoomMode>("fit-page")
  const [viewportBounds, setViewportBounds] =
    useState<SelectionToolbarViewportBounds | null>(null)
  const [openAttempt, setOpenAttempt] = useState(0)
  const documentKey = `${tabId}:${bookId}:${bookHash}:${format}:${openAttempt}`
  const [detectedSurfaceState, setDetectedSurfaceState] = useState<{
    readonly key: string
    readonly surface: DetectedDocumentSurface | null
  } | null>(null)
  const detectedSurface =
    detectedSurfaceState?.key === documentKey
      ? detectedSurfaceState.surface
      : null
  const highlightTapRelocationRef = useRef<RelocationSnapshot | null>(null)

  const clearActiveHighlightTap = useCallback(() => {
    setActiveHighlightTap(null)
    highlightTapRelocationRef.current = null
  }, [])

  const annotations = useBookAnnotations(bookId)
  const aggregatedHighlights = useMemo(
    () => aggregateOverlappingSpansByStyle(annotations.highlights),
    [annotations.highlights]
  )
  const matchedTappedHighlight = useMemo(() => {
    if (!activeHighlightTap) return null
    const directMatch = aggregatedHighlights.find(
      (item) => item.id === activeHighlightTap.highlightId
    )
    if (directMatch) return directMatch
    const rawMatch = annotations.highlights.find(
      (item) => item.id === activeHighlightTap.highlightId
    )
    if (!rawMatch) return null
    return (
      aggregatedHighlights.find(
        (item) =>
          highlightLocatorsEqual(item.locator, rawMatch.locator) &&
          highlightAppearancesEqual(item.appearance, rawMatch.appearance)
      ) ?? rawMatch
    )
  }, [aggregatedHighlights, annotations.highlights, activeHighlightTap])

  if (activeHighlightTap === null && tappedHighlightSession !== null) {
    setTappedHighlightSession(null)
  } else if (
    activeHighlightTap !== null &&
    tappedHighlightSession?.tap !== activeHighlightTap
  ) {
    if (matchedTappedHighlight) {
      setTappedHighlightSession({
        tap: activeHighlightTap,
        initialHighlight: matchedTappedHighlight,
        selection: {
          tabId,
          bookId,
          bookHash,
          format,
          sectionIndex: activeHighlightTap.sectionIndex,
          locator: matchedTappedHighlight.locator,
          progression: matchedTappedHighlight.progression,
          text: matchedTappedHighlight.quote,
          anchor: activeHighlightTap.anchor,
          clearSelection: clearActiveHighlightTap,
        },
      })
    } else if (tappedHighlightSession !== null) {
      setTappedHighlightSession(null)
    }
  }

  useBackHandler(
    tappedHighlightSession !== null,
    BACK_PRIORITY.readerSelection,
    () => {
      clearActiveHighlightTap()
      return true
    }
  )

  // Keep latest callbacks and style in refs so open effect only restarts when document identity changes.
  const latestStyleRef = useRef(compiledStyle)
  const tapZonesEnabledRef = useRef(tapZonesEnabled)
  const reattachSessionIdRef = useRef(reattachSessionId)
  const initialLocatorRef = useRef(initialLocator)
  const titleRef = useRef(title)
  const selectionRef = useRef(selection)
  const activeHighlightTapRef = useRef(activeHighlightTap)
  const latestRelocationRef = useRef<RelocationSnapshot | null>(null)
  const suppressNextTapRef = useRef(false)
  const selectionRegistryRef = useRef(selectionRegistry)
  const lastTelemetryMsRef = useRef<number>(0)
  const pendingNavigationHintRef = useRef<{
    readonly direction: PageTurnDirection
    readonly expiresAt: number
  } | null>(null)
  const progressTelemetryTimerRef = useRef<ReturnType<typeof setTimeout> | null>(
    null
  )
  const pendingProgressSampleRef = useRef<RelocationSnapshot | null>(null)
  const setNavigationHint = useCallback((direction: PageTurnDirection) => {
    pendingNavigationHintRef.current = {
      direction,
      expiresAt: Date.now() + NAVIGATION_HINT_TTL_MS,
    }
  }, [])
  const consumeNavigationHint = useCallback((): PageTurnDirection | null => {
    const entry = pendingNavigationHintRef.current
    pendingNavigationHintRef.current = null
    if (!entry || Date.now() > entry.expiresAt) return null
    return entry.direction
  }, [])
  const emitTelemetry = useCallback(
    (sessionId: UUID, payload: TelemetryPayload) => {
      const input: TelemetryEventInput = {
        bookId,
        sessionId,
        monotonicMs: nextMonotonicMs(lastTelemetryMsRef),
        payload,
      }
      const pending = readerBridge.readerRecordTelemetry?.(input)
      if (pending !== undefined) {
        void Promise.resolve(pending).catch(() => {
          // Objective telemetry is strictly best-effort and must not disrupt reading.
        })
      }
    },
    [bookId]
  )
  const callbacksRef = useRef({
    onDocumentSurfaceChange,
    onInstanceReady,
    onRelocate,
    onSessionChange,
    onSelectionChange,
    onToggleChrome,
    onViewportTap,
    onKeyCommand,
    onExternalLink,
    onInternalLink,
    onUnsupportedFormat,
  })

  useLayoutEffect(() => {
    latestStyleRef.current = compiledStyle
    tapZonesEnabledRef.current = tapZonesEnabled
    reattachSessionIdRef.current = reattachSessionId
    initialLocatorRef.current = initialLocator
    titleRef.current = title
    selectionRef.current = selection
    activeHighlightTapRef.current = activeHighlightTap
    selectionRegistryRef.current = selectionRegistry
    callbacksRef.current = {
      onDocumentSurfaceChange,
      onInstanceReady,
      onRelocate,
      onSessionChange,
      onSelectionChange,
      onToggleChrome,
      onViewportTap,
      onKeyCommand,
      onExternalLink,
      onInternalLink,
      onUnsupportedFormat,
    }
  })

  useLayoutEffect(() => {
    const el = rootRef.current
    if (!el) return

    const updateBounds = () => {
      const rect = el.getBoundingClientRect()
      if (rect.width <= 0 || rect.height <= 0) return
      setViewportBounds((prev) =>
        prev &&
        prev.left === rect.left &&
        prev.top === rect.top &&
        prev.width === rect.width &&
        prev.height === rect.height
          ? prev
          : {
              left: rect.left,
              top: rect.top,
              width: rect.width,
              height: rect.height,
            }
      )
    }

    updateBounds()
    window.addEventListener("resize", updateBounds)
    let observer: ResizeObserver | undefined
    if (typeof ResizeObserver !== "undefined") {
      observer = new ResizeObserver(updateBounds)
      observer.observe(el)
    }
    return () => {
      window.removeEventListener("resize", updateBounds)
      observer?.disconnect()
    }
  }, [selection])

  useEffect(() => {
    const el = hostRef.current
    if (!el || (!onViewportWidthChange && !onViewportSizeChange)) return

    const reportSize = () => {
      const rect = el.getBoundingClientRect()
      const width = el.clientWidth || rect.width
      const height = el.clientHeight || rect.height
      if (width > 0) onViewportWidthChange?.(width)
      if (width > 0 && height > 0) onViewportSizeChange?.(width, height)
    }
    reportSize()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(reportSize)
    observer.observe(el)
    return () => observer.disconnect()
  }, [onViewportWidthChange, onViewportSizeChange])

  useEffect(() => {
    const container = hostRef.current
    if (!container) return

    const abortController = new AbortController()
    const telemetrySessionId = createCommandId()
    let activeInstance: ReaderDocumentInstance | null = null
    let sessionOpened = false
    let disposed = false

    const flushProgressSample = (
      snapshot: RelocationSnapshot,
      docInstance: ReaderDocumentInstance | null,
      isClosingFlush: boolean
    ) => {
      const renderMode = resolveTelemetryRenderMode(
        snapshot,
        docInstance,
        latestStyleRef.current
      )
      const payload = buildProgressSamplePayload(
        snapshot,
        renderMode,
        isClosingFlush
      )
      if (payload !== null) {
        emitTelemetry(telemetrySessionId, payload)
      }
    }

    const scheduleProgressSample = (snapshot: RelocationSnapshot) => {
      pendingProgressSampleRef.current = snapshot
      if (progressTelemetryTimerRef.current !== null) {
        clearTimeout(progressTelemetryTimerRef.current)
      }
      progressTelemetryTimerRef.current = setTimeout(() => {
        progressTelemetryTimerRef.current = null
        const pending = pendingProgressSampleRef.current
        pendingProgressSampleRef.current = null
        if (!disposed && pending !== null) {
          flushProgressSample(pending, activeInstance, false)
        }
      }, PROGRESS_TELEMETRY_DEBOUNCE_MS)
    }

    setIsLoading(true)
    setOpenError(null)
    setSelection(null)
    setRelocation(null)
    setActiveFootnote(null)
    setActiveHighlightTap(null)
    latestRelocationRef.current = null
    highlightTapRelocationRef.current = null
    suppressNextTapRef.current = false
    setFixedZoom("fit-page")
    setInstance(null)
    instanceRef.current = null
    callbacksRef.current.onInstanceReady?.(null)

    void readerEngineRegistry
      .open(format, {
        tabId,
        bookId,
        bookHash,
        fallbackTitle: titleRef.current,
        preloadedNavigation: null,
        reattachSessionId: reattachSessionIdRef.current ?? undefined,
        manageSessionLifecycleInFrontend,
        initialLocator: initialLocatorRef.current,
        initialStyle: latestStyleRef.current,
        container,
        outerContainer: rootRef.current ?? container,
        signal: abortController.signal,
        events: {
          onRelocate: (snapshot) => {
            if (disposed) return
            const prevRelocation = latestRelocationRef.current
            latestRelocationRef.current = snapshot
            scheduleProgressSample(snapshot)
            if (
              prevRelocation !== null &&
              !isSameRelocationPosition(prevRelocation, snapshot)
            ) {
              const hint = consumeNavigationHint()
              const detail = classifyPageTurn(prevRelocation, snapshot, hint)
              emitTelemetry(telemetrySessionId, {
                stream: "interaction_event",
                data: { kind: { event: "page_turn", detail } },
              })
            } else {
              pendingNavigationHintRef.current = null
            }
            if (activeHighlightTapRef.current !== null) {
              if (highlightTapRelocationRef.current === null) {
                highlightTapRelocationRef.current = snapshot
              } else if (
                !isSameRelocationPosition(
                  highlightTapRelocationRef.current,
                  snapshot
                )
              ) {
                setActiveHighlightTap(null)
                highlightTapRelocationRef.current = null
              }
            }
            suppressNextTapRef.current = false
            setRelocation(snapshot)
            callbacksRef.current.onRelocate?.(snapshot)
          },
          onSelectionChange: (sel) => {
            if (disposed) return
            if (sel !== null) {
              setActiveHighlightTap(null)
              highlightTapRelocationRef.current = null
              suppressNextTapRef.current = false
            }
            setSelection(sel)
            callbacksRef.current.onSelectionChange?.(sel)
          },
          onHighlightTap: (payload) => {
            if (disposed) return
            suppressNextTapRef.current = false
            highlightTapRelocationRef.current = latestRelocationRef.current
            setActiveHighlightTap(payload)
          },
          onSectionPointerDown: () => {
            if (disposed) return
            if (activeHighlightTapRef.current !== null) {
              suppressNextTapRef.current = true
              highlightTapRelocationRef.current = null
              setActiveHighlightTap(null)
            } else {
              suppressNextTapRef.current = false
            }
          },
          onSessionChange: (sid) => {
            if (!disposed) callbacksRef.current.onSessionChange?.(sid)
          },
          onDocumentSurfaceChange: (surface) => {
            if (disposed) return
            setDetectedSurfaceState({ key: documentKey, surface })
            callbacksRef.current.onDocumentSurfaceChange?.(surface)
          },
          onViewportTap: (normX, normY) => {
            if (disposed || !activeInstance) return
            if (suppressNextTapRef.current) {
              suppressNextTapRef.current = false
              return
            }
            const flow = latestStyleRef.current.paginatorAttributes.flow
            const command = resolveViewportTapCommand(
              normX,
              flow,
              tapZonesEnabledRef.current
            )
            if (command === "go_left") {
              setNavigationHint("backward")
              void activeInstance.goLeft()
            } else if (command === "go_right") {
              setNavigationHint("forward")
              void activeInstance.goRight()
            } else if (command === "toggle_chrome") {
              callbacksRef.current.onToggleChrome?.()
            }
            callbacksRef.current.onViewportTap?.(normX, normY, command)
          },
          onExternalLink: (url) => {
            if (disposed) return
            if (callbacksRef.current.onExternalLink) {
              callbacksRef.current.onExternalLink(url)
            } else {
              setPendingExternalLink({ url })
            }
          },
          onInternalLink: (href, before) => {
            if (disposed) return
            setNavigationHint("jump")
            setActiveFootnote(null)
            setActiveHighlightTap(null)
            callbacksRef.current.onInternalLink?.(href, before)
          },
          onFootnote: (footnote) => {
            if (disposed) return
            setActiveFootnote(footnote)
          },
          onCopySelection: async (ctx) => {
            const reg = selectionRegistryRef.current ?? selectionActionRegistry
            const copyPlugin = reg.getById("builtin.copy")
            if (!copyPlugin) return
            const res = await copyPlugin.execute(ctx)
            if (res.outcome === "dismiss") {
              ctx.clearSelection()
            }
            if (!disposed) {
              emitTelemetry(telemetrySessionId, {
                stream: "interaction_event",
                data: { kind: { event: "text_copy" } },
              })
            }
          },
          onKeyCommand: (event) => {
            if (disposed || !activeInstance) return
            const cmd = resolveReaderKeyCommand(event)
            if (cmd === "go_left") {
              setNavigationHint("backward")
              void activeInstance.goLeft()
            } else if (cmd === "go_right") {
              setNavigationHint("forward")
              void activeInstance.goRight()
            } else if (cmd === "go_prev") {
              setNavigationHint("backward")
              void activeInstance.goPrev()
            } else if (cmd === "go_next") {
              setNavigationHint("forward")
              void activeInstance.goNext()
            } else if (cmd === "go_start") {
              setNavigationHint("jump")
              void activeInstance.goToFraction(0)
            } else if (cmd === "go_end") {
              setNavigationHint("jump")
              void activeInstance.goToFraction(1)
            } else if (cmd === "escape" && selectionRef.current) {
              activeInstance.clearSelection()
              setSelection(null)
              event.preventDefault()
              return
            } else if (cmd === "escape" && activeHighlightTapRef.current) {
              setActiveHighlightTap(null)
              event.preventDefault()
              return
            }
            callbacksRef.current.onKeyCommand?.(event, cmd)
          },
        },
      })
      .then((opened) => {
        if (disposed || abortController.signal.aborted) {
          void opened.destroy({
            keepBackendSession:
              !manageSessionLifecycleInFrontend || keepBackendSessionOnUnmount,
          })
          return
        }
        activeInstance = opened
        sessionOpened = true
        instanceRef.current = opened
        opened.applyStyle(latestStyleRef.current)
        setInstance(opened)
        setIsLoading(false)
        emitTelemetry(telemetrySessionId, {
          stream: "interaction_event",
          data: { kind: { event: "session_open" } },
        })
        callbacksRef.current.onInstanceReady?.(opened)
      })
      .catch((err: unknown) => {
        if (
          disposed ||
          abortController.signal.aborted ||
          (err instanceof Error && err.name === "AbortError")
        ) {
          return
        }
        const isUnsupported =
          err instanceof UnsupportedFormatError ||
          (err instanceof CommandError &&
            err.payload.code === READER_ERROR_CODES.UNSUPPORTED_FORMAT) ||
          (typeof err === "object" &&
            err !== null &&
            "code" in err &&
            (err as { readonly code?: unknown }).code ===
              READER_ERROR_CODES.UNSUPPORTED_FORMAT)
        if (isUnsupported && callbacksRef.current.onUnsupportedFormat) {
          callbacksRef.current.onUnsupportedFormat()
          return
        }
        setOpenError({ error: err })
        setIsLoading(false)
      })

    return () => {
      disposed = true
      abortController.abort()
      if (progressTelemetryTimerRef.current !== null) {
        clearTimeout(progressTelemetryTimerRef.current)
        progressTelemetryTimerRef.current = null
      }
      const closingSnapshot =
        pendingProgressSampleRef.current ?? latestRelocationRef.current
      pendingProgressSampleRef.current = null
      pendingNavigationHintRef.current = null
      const current = activeInstance
      if (sessionOpened) {
        if (closingSnapshot !== null) {
          flushProgressSample(closingSnapshot, current, true)
        }
        emitTelemetry(telemetrySessionId, {
          stream: "interaction_event",
          data: { kind: { event: "session_close" } },
        })
      }
      activeInstance = null
      instanceRef.current = null
      setInstance(null)
      setRelocation(null)
      setSelection(null)
      setActiveFootnote(null)
      setActiveHighlightTap(null)
      latestRelocationRef.current = null
      highlightTapRelocationRef.current = null
      suppressNextTapRef.current = false
      callbacksRef.current.onDocumentSurfaceChange?.(null)
      callbacksRef.current.onInstanceReady?.(null)
      callbacksRef.current.onSelectionChange?.(null)
      if (current) {
        void current.destroy({
          keepBackendSession:
            !manageSessionLifecycleInFrontend || keepBackendSessionOnUnmount,
        })
      }
    }
  }, [
    tabId,
    bookId,
    bookHash,
    format,
    documentKey,
    manageSessionLifecycleInFrontend,
    keepBackendSessionOnUnmount,
    openAttempt,
    consumeNavigationHint,
    emitTelemetry,
    setNavigationHint,
  ])

  useEffect(() => {
    const active = instanceRef.current
    if (!active) return
    active.applyStyle(compiledStyle)
  }, [compiledStyle])

  const errorMessage = useMemo(
    () => (openError ? resolveReaderOpenErrorMessage(openError.error, t) : null),
    [openError, t]
  )

  const pageNumberLabel = useMemo(() => {
    if (!compiledStyle.showPageNumber || isLoading || errorMessage || !relocation) {
      return null
    }
    const isFixedLayout = instance?.metadata.isFixedLayout === true
    if (!isFixedLayout && compiledStyle.paginatorAttributes.flow === "scrolled") {
      const frac = Number.isFinite(relocation.fraction)
        ? Math.min(1, Math.max(0, relocation.fraction))
        : 0
      return `${Math.round(frac * 100)}%`
    }
    if (relocation.pageStats) {
      return `${relocation.pageStats.current} / ${relocation.pageStats.total}`
    }
    if (isFixedLayout && relocation.sectionTotal > 0) {
      const current = Math.min(
        relocation.sectionTotal,
        Math.max(1, relocation.sectionIndex + 1)
      )
      return `${current} / ${relocation.sectionTotal}`
    }
    return null
  }, [
    compiledStyle.showPageNumber,
    compiledStyle.paginatorAttributes.flow,
    errorMessage,
    instance,
    isLoading,
    relocation,
  ])

  const effectiveSurface = useMemo(
    () => resolveEffectiveViewportSurface(compiledStyle, detectedSurface),
    [compiledStyle, detectedSurface]
  )

  const rootStyle = useMemo<CSSProperties>(() => {
    const vars: Record<string, string> = {
      ...effectiveSurface.viewportCssVars,
    }
    const useOuterImage =
      inheritOuterSurfaceBackground && effectiveSurface.backgroundImage !== null
    return {
      ...(vars as CSSProperties),
      colorScheme: effectiveSurface.isDarkSurface ? "dark" : "light",
      backgroundColor: useOuterImage
        ? "transparent"
        : effectiveSurface.backgroundColorHex,
      ...(useOuterImage || effectiveSurface.backgroundImage === null
        ? {}
        : {
            backgroundImage: effectiveSurface.backgroundImage,
            backgroundRepeat: effectiveSurface.backgroundRepeat ?? "repeat",
            backgroundPosition: effectiveSurface.backgroundPosition ?? "0% 0%",
            backgroundSize: effectiveSurface.backgroundSize ?? "auto",
          }),
      color: effectiveSurface.viewportCssVars["--reader-fg"],
      paddingInline: `${compiledStyle.viewportPaddingInlinePx}px`,
    }
  }, [
    compiledStyle.viewportPaddingInlinePx,
    effectiveSurface,
    inheritOuterSurfaceBackground,
  ])

  return (
    <div
      ref={rootRef}
      data-reader-root=""
      data-reader-surface={compiledStyle.surface}
      data-dark-surface={effectiveSurface.isDarkSurface ? "true" : "false"}
      data-visible-highlight-count={aggregatedHighlights.length}
      style={rootStyle}
      className={cn(
        "relative flex h-full w-full min-h-0 min-w-0 flex-1 overflow-hidden select-none",
        className
      )}
    >
      <div
        ref={hostRef}
        data-testid="reader-engine-host"
        className="h-full w-full min-h-0 min-w-0 flex-1"
      />

      {pageNumberLabel !== null && (
        <div
          data-testid="reader-page-number-overlay"
          className="pointer-events-none absolute right-3 bottom-2 z-10 select-none text-2xs leading-none tabular-nums opacity-60"
          style={{ color: "var(--reader-muted, var(--reader-fg, inherit))" }}
        >
          {pageNumberLabel}
        </div>
      )}

      {!isLoading &&
        !errorMessage &&
        instance?.capabilities.supportsFixedZoom &&
        instance.setFixedZoom && (
          <FixedZoomControls
            zoom={fixedZoom}
            onChangeZoom={(next) => {
              setFixedZoom(next)
              instance.setFixedZoom?.(next)
            }}
          />
        )}

      {isLoading && !errorMessage && (
        <div
          data-testid="reader-loading-skeleton"
          className="pointer-events-none absolute inset-0 flex flex-col justify-center gap-4 p-8"
          style={{ backgroundColor: effectiveSurface.backgroundColorHex }}
        >
          <Skeleton className="h-6 w-2/5 opacity-40" />
          <Skeleton className="h-4 w-full opacity-30" />
          <Skeleton className="h-4 w-11/12 opacity-30" />
          <Skeleton className="h-4 w-4/5 opacity-30" />
          <p className="mt-2 text-xs opacity-60">{t("local.reader.loading")}</p>
        </div>
      )}

      {errorMessage && (
        <div
          role="alert"
          className="absolute inset-0 z-20 flex flex-col items-center justify-center gap-3 p-6 text-center"
          style={{ backgroundColor: effectiveSurface.backgroundColorHex }}
        >
          <AlertCircle className="size-8 text-destructive" aria-hidden="true" />
          <p className="max-w-md text-sm font-medium">{errorMessage}</p>
          <Button
            type="button"
            variant="soft"
            size="sm"
            onClick={() => setOpenAttempt((prev) => prev + 1)}
          >
            <RotateCcw className="size-3.5" aria-hidden="true" />
            {t("local.reader.error.retry")}
          </Button>
        </div>
      )}

      <FootnotePopover
        footnote={activeFootnote}
        viewportBounds={viewportBounds}
        safeInsets={safeInsets}
        viewportCssVars={effectiveSurface.viewportCssVars}
        isDarkSurface={effectiveSurface.isDarkSurface}
        onClose={() => setActiveFootnote(null)}
        onJumpToSource={(footnote) => {
          setActiveFootnote(null)
          setNavigationHint("jump")
          callbacksRef.current.onInternalLink?.(footnote.href, relocation)
          if (footnote.locator && instanceRef.current) {
            void instanceRef.current.goToLocator(footnote.locator)
          }
        }}
        onNavigateLink={(href) => {
          setActiveFootnote(null)
          if (/^(?:https?:|mailto:|tel:)/i.test(href)) {
            if (callbacksRef.current.onExternalLink) {
              callbacksRef.current.onExternalLink(href)
            } else {
              setPendingExternalLink({ url: href })
            }
            return
          }
          const hashIdx = href.indexOf("#")
          const pathPart = hashIdx >= 0 ? href.slice(0, hashIdx) : href
          const fragment = hashIdx >= 0 ? href.slice(hashIdx + 1) : ""
          const active = instanceRef.current
          if (active && pathPart) {
            setNavigationHint("jump")
            void active.goToLocator({
              kind: "epub",
              spine_index: null,
              href: pathPart,
              target: fragment
                ? { kind: "fragment", fragment }
                : { kind: "start" },
            })
          }
        }}
      />

      <ExternalLinkConfirmDialog
        link={pendingExternalLink}
        onClose={() => setPendingExternalLink(null)}
      />

      <SelectionToolbar
        selection={selection ?? tappedHighlightSession?.selection ?? null}
        initialHighlight={
          selection ? null : (tappedHighlightSession?.initialHighlight ?? null)
        }
        capabilities={instance?.capabilities ?? DEFAULT_FALLBACK_CAPS}
        registry={selectionRegistry}
        safeInsets={safeInsets}
        viewportBounds={viewportBounds}
        viewportCssVars={effectiveSurface.viewportCssVars}
        isDarkSurface={effectiveSurface.isDarkSurface}
      />
    </div>
  )
}
