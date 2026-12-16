import type {
  BookAnchorDto_Serialize,
  BookNavigationOutput_Serialize,
  BookTypeDto,
  EpubNavTargetDto,
  EpubPointTargetDto,
  EpubRangeTargetDto,
  LinearUnitOutput_Serialize,
  NormalizedRectDto,
  PdfDestDto_Serialize,
  PdfPageRectsDto,
  PdfSelectionTargetDto_Serialize,
  TocNodeOutput_Serialize,
} from "@shiro/ui-shared/api/bindings"
import type { UUID } from "@shiro/ui-shared/lib/types"
import type { SelectionContext } from "./selection"
import type {
  CompiledReaderStyle,
  DetectedDocumentSurface,
} from "./settings"

export type BookFormat = BookTypeDto

export function normalizeBookFormat(rawType: string): BookFormat | "UNKNOWN" {
  const upper = rawType.trim().toUpperCase()
  if (upper === "EPUB") return "EPUB"
  if (upper === "PDF") return "PDF"
  return "UNKNOWN"
}

/** 驱动设置面板与工具栏按需启用/隐藏控件的能力矩阵 */
export interface EngineCapabilities {
  readonly supportsReflowTypography: boolean
  readonly supportsPublisherStyleOverride: boolean
  readonly supportsFlowSwitch: boolean
  readonly supportsColumnSwitch: boolean
  readonly supportsTextSelection: boolean
  readonly supportsToc: boolean
  readonly supportsFixedZoom: boolean
}

export type PdfDest = PdfDestDto_Serialize
export type EpubNavTarget = EpubNavTargetDto
export type EpubPointTarget = EpubPointTargetDto
export type EpubRangeTarget = EpubRangeTargetDto
export type NormalizedRect = NormalizedRectDto
export type PdfPageRects = PdfPageRectsDto
export type PdfSelectionTarget = PdfSelectionTargetDto_Serialize
export type BookAnchor<EpubT, PdfT> = BookAnchorDto_Serialize<EpubT, PdfT>
export type NavigationLocator = BookAnchor<EpubNavTarget, PdfDest>
export type BookmarkLocator = BookAnchor<EpubPointTarget, PdfDest>
export type HighlightLocator = BookAnchor<EpubRangeTarget, PdfSelectionTarget>

export const TOC_FLAG_DEFAULT_COLLAPSED = 1
export const TOC_FLAG_EXTERNAL_LINK = 2

/** 镜像后端扁平先序 Arena 目录节点 `TocNodeOutput` */
export interface ReaderTocNode extends TocNodeOutput_Serialize {
  /** 可选外链原始地址（当 EXTERNAL_LINK 置位时由前端引擎从 EPUB TOC 补全） */
  readonly external_url?: string | null | undefined
}

export type ReaderLinearUnit = LinearUnitOutput_Serialize

export interface BookNavigationData {
  readonly toc: readonly ReaderTocNode[]
  readonly linear_units: readonly ReaderLinearUnit[]
  readonly total_weight: BookNavigationOutput_Serialize["total_weight"]
}

export interface ReaderPageStats {
  readonly current: number
  readonly total: number
}

/** 格式无关的实时阅读位置快照 */
export interface RelocationSnapshot {
  readonly locator: NavigationLocator
  readonly fraction: number
  readonly unitOffset?: number | undefined
  readonly sectionIndex: number
  readonly sectionTotal: number
  readonly activeTocIndex: number | null
  readonly pageStats: ReaderPageStats | null
}

export interface ActiveHighlightTapPayload {
  readonly highlightId: UUID
  readonly sectionIndex: number
  readonly anchor: {
    readonly preferredPlacement: "top" | "bottom" | "inside-top"
    readonly anchorX: number
    readonly topY: number
    readonly bottomY: number
  }
}

export interface ReaderBookMetadata {
  readonly title: string
  readonly author: string | null
  readonly language: string | null
  readonly direction: "ltr" | "rtl"
  readonly isFixedLayout: boolean
}

export type FixedZoomMode = "fit-page" | "fit-width" | number

export type FootnoteKind =
  | "footnote"
  | "endnote"
  | "note"
  | "biblioentry"
  | "definition"

export interface FootnoteAnchorRect {
  readonly left: number
  readonly top: number
  readonly width: number
  readonly height: number
}

export interface FootnotePayload {
  readonly href: string
  readonly locator: NavigationLocator | null
  readonly kind: FootnoteKind
  readonly html: string
  readonly text: string
  readonly anchorRect: FootnoteAnchorRect | null
}

export interface ReaderEngineEvents {
  onRelocate: (snapshot: RelocationSnapshot) => void
  onSelectionChange: (selection: SelectionContext | null) => void
  onHighlightTap?: ((payload: ActiveHighlightTapPayload) => void) | undefined
  onSectionPointerDown?: (() => void) | undefined
  onViewportTap: (normX: number, normY: number) => void
  onExternalLink: (url: string) => void
  onInternalLink?: ((href: string, before: RelocationSnapshot | null) => void) | undefined
  onFootnote?: ((footnote: FootnotePayload) => void) | undefined
  onCopySelection?: ((ctx: SelectionContext) => Promise<void>) | undefined
  onKeyCommand: (event: KeyboardEvent) => void
  onSessionChange?: ((sessionId: string) => void) | undefined
  onDocumentSurfaceChange?:
    | ((surface: DetectedDocumentSurface | null) => void)
    | undefined
}

export interface OpenDocumentParams {
  readonly tabId: string
  readonly bookId: UUID
  readonly bookHash: string
  readonly fallbackTitle: string
  readonly preloadedNavigation: BookNavigationData | null
  readonly reattachSessionId?: string | undefined
  readonly manageSessionLifecycleInFrontend?: boolean | undefined
  readonly initialLocator: NavigationLocator | undefined
  readonly initialStyle: CompiledReaderStyle
  readonly container: HTMLElement
  readonly outerContainer?: HTMLElement | undefined
  readonly signal?: AbortSignal | undefined
  readonly events: ReaderEngineEvents
}

export interface NavigateLocatorOptions {
  readonly align?: "start" | "center" | undefined
}

export interface ReaderDocumentInstance {
  readonly format: BookFormat
  readonly capabilities: EngineCapabilities
  readonly metadata: ReaderBookMetadata
  readonly navigation: BookNavigationData
  readonly getSessionId?: (() => string | null) | undefined

  applyStyle(style: CompiledReaderStyle): void
  readonly getFixedZoom?: (() => FixedZoomMode) | undefined
  readonly setFixedZoom?: ((zoom: FixedZoomMode) => void) | undefined

  goLeft(): Promise<void>
  goRight(): Promise<void>
  goPrev(): Promise<void>
  goNext(): Promise<void>
  goToLocator(
    locator: NavigationLocator | BookmarkLocator,
    options?: NavigateLocatorOptions
  ): Promise<void>
  goToFraction(fraction: number): Promise<void>

  clearSelection(): void
  destroy(options?: { keepBackendSession?: boolean | undefined }): Promise<void>
}

export interface ReaderEngineAdapter {
  readonly format: BookFormat
  open(params: OpenDocumentParams): Promise<ReaderDocumentInstance>
}
