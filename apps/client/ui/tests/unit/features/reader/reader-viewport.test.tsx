import { act, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
  BOOK_FILE_ERROR_CODES,
  READER_ERROR_CODES,
  setReaderBridgeForTest,
  type HighlightItem,
} from "@shiro/ui-shared/api/reader-bridge"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { aggregateOverlappingSpansByStyle } from "@shiro/ui-shared/features/reader/annotations/locators"
import { ReaderViewport } from "@shiro/ui-shared/features/reader/components/reader-viewport"
import type {
  FootnotePayload,
  ReaderDocumentInstance,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import type {
  DetectedDocumentSurface,
  ReaderSurfacePreset,
} from "@shiro/ui-shared/features/reader/contracts/settings"
import { readerEngineRegistry } from "@shiro/ui-shared/features/reader/engine/engine-registry"
import { UnsupportedFormatError } from "@shiro/ui-shared/features/reader/engine/unsupported-pdf-engine"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"
import {
  resolveReaderKeyCommand,
  resolveViewportTapCommand,
} from "@shiro/ui-shared/features/reader/workspace/input-commands"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { setAppLocaleOverride } from "@shiro/ui-shared/lib/i18n"
import type { TelemetryEventInput } from "@shiro/ui-shared/lib/types"
import { resetRegionStoreForTest } from "@shiro/ui-shared/region"
import { makeCommandErrorPayload } from "../../../support/builders"
import { createMockReaderBridge } from "../../../support/fake-reader"
import { tauriTestHost } from "../../../support/mock-tauri"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i
const FORBIDDEN_DIFFICULTY_FIELD_REGEX =
  /difficulty|comprehension|proficiency|fluency|lexile/i

function makeCompiledStyle(surface: ReaderSurfacePreset = "default") {
  const base = getDefaultReaderProfile(false)
  return compileReaderStyle(
    { ...base, appearance: { surface } },
    [],
    "shiro-font://localhost/font/",
    false,
    1024
  )
}

function makeFakeInstance(title: string): ReaderDocumentInstance {
  return {
    format: "EPUB",
    capabilities: {
      supportsReflowTypography: true,
      supportsPublisherStyleOverride: true,
      supportsFlowSwitch: true,
      supportsColumnSwitch: true,
      supportsTextSelection: true,
      supportsToc: true,
      supportsFixedZoom: false,
    },
    metadata: {
      title,
      author: null,
      language: "en",
      direction: "ltr",
      isFixedLayout: false,
    },
    navigation: { toc: [], linear_units: [], total_weight: 100 },
    applyStyle: vi.fn(),
    goLeft: vi.fn().mockResolvedValue(undefined),
    goRight: vi.fn().mockResolvedValue(undefined),
    goPrev: vi.fn().mockResolvedValue(undefined),
    goNext: vi.fn().mockResolvedValue(undefined),
    goToLocator: vi.fn().mockResolvedValue(undefined),
    goToFraction: vi.fn().mockResolvedValue(undefined),
    clearSelection: vi.fn(),
    destroy: vi.fn().mockResolvedValue(undefined),
  }
}

describe("input-commands and ReaderViewport states", () => {
  beforeEach(() => {
    resetRegionStoreForTest()
    setReaderBridgeForTest(createMockReaderBridge())
  })

  afterEach(() => {
    setAppLocaleOverride("en")
    vi.restoreAllMocks()
  })

  it("resolves tap zones and keyboard shortcuts accurately across paginated and scrolled flows", () => {
    expect(resolveViewportTapCommand(0.1, "paginated", true)).toBe("go_left")
    expect(resolveViewportTapCommand(0.5, "paginated", true)).toBe("toggle_chrome")
    expect(resolveViewportTapCommand(0.85, "paginated", true)).toBe("go_right")
    expect(resolveViewportTapCommand(Number.NaN, "paginated", true)).toBe("toggle_chrome")
    expect(resolveViewportTapCommand(0.1, "scrolled", true)).toBe("toggle_chrome")
    expect(resolveViewportTapCommand(0.9, "paginated", false)).toBe("toggle_chrome")

    const key = (
      k: string,
      mods: Partial<Record<"ctrlKey" | "metaKey" | "altKey" | "shiftKey", boolean>> = {}
    ) =>
      resolveReaderKeyCommand({
        key: k,
        ctrlKey: mods.ctrlKey ?? false,
        metaKey: mods.metaKey ?? false,
        altKey: mods.altKey ?? false,
        shiftKey: mods.shiftKey ?? false,
      })

    expect(key("ArrowLeft")).toBe("go_left")
    expect(key("ArrowRight")).toBe("go_right")
    expect(key("PageUp")).toBe("go_prev")
    expect(key("PageDown")).toBe("go_next")
    expect(key(" ")).toBe("go_next")
    expect(key(" ", { shiftKey: true })).toBe("go_prev")
    expect(key("Home")).toBe("go_start")
    expect(key("End")).toBe("go_end")
    expect(key("F11")).toBe("toggle_zen")
    expect(key("Escape")).toBe("escape")
    expect(key("c", { ctrlKey: true })).toBe("copy")
    expect(key("C", { metaKey: true })).toBe("copy")
    expect(key("ArrowRight", { ctrlKey: true })).toBe("none")
    expect(key("ArrowRight", { altKey: true })).toBe("none")
    expect(key("ArrowRight", { shiftKey: true })).toBe("none")
  })

  it("renders loading skeleton while opening, shows error alert with working Retry, and routes 3103 UnsupportedFormatError to onUnsupportedFormat", async () => {
    let attempt = 0
    let resolveSecond!: (inst: ReaderDocumentInstance) => void
    const onInstanceReady = vi.fn()
    const openSpy = vi
      .spyOn(readerEngineRegistry, "open")
      .mockImplementation(() => {
        attempt += 1
        if (attempt === 1) {
          return Promise.reject(new Error("Transient disk read error"))
        }
        return new Promise<ReaderDocumentInstance>((resolve) => {
          resolveSecond = resolve
        })
      })

    const { rerender } = render(
      <ReaderViewport
        tabId="vp-tab-1"
        bookId="book-1"
        bookHash={"a".repeat(64)}
        format="EPUB"
        title="Viewport Test"
        compiledStyle={makeCompiledStyle()}
        onInstanceReady={onInstanceReady}
      />
    )

    // Attempt 1 fails -> error alert & Retry button render
    const alert = await screen.findByRole("alert")
    expect(alert).toHaveTextContent("Transient disk read error")
    const retryBtn = screen.getByRole("button", { name: /Retry|重试/i })

    // Clicking Retry starts attempt 2 -> shows loading skeleton while pending
    fireEvent.click(retryBtn)
    expect(screen.getByTestId("reader-loading-skeleton")).toBeInTheDocument()

    // Resolving attempt 2 clears skeleton and notifies parent
    const fakeInst = makeFakeInstance("Viewport Test")
    await act(async () => {
      resolveSecond(fakeInst)
    })
    await waitFor(() => {
      expect(
        screen.queryByTestId("reader-loading-skeleton")
      ).not.toBeInTheDocument()
    })
    expect(onInstanceReady).toHaveBeenCalledWith(fakeInst)

    // 3103 UnsupportedFormatError routes cleanly to onUnsupportedFormat instead of error alert
    openSpy.mockRejectedValueOnce(new UnsupportedFormatError("PDF"))
    const onUnsupportedFormat = vi.fn()
    rerender(
      <ReaderViewport
        tabId="vp-tab-pdf"
        bookId="book-pdf"
        bookHash={"b".repeat(64)}
        format="PDF"
        title="Unsupported PDF"
        compiledStyle={makeCompiledStyle()}
        onUnsupportedFormat={onUnsupportedFormat}
      />
    )
    await waitFor(() => {
      expect(onUnsupportedFormat).toHaveBeenCalledTimes(1)
    })
    expect(screen.queryByRole("alert")).not.toBeInTheDocument()
  })

  it("localizes CommandError codes/keys in zh and en and falls back to open_failed for unmapped CommandErrors without leaking raw dot-keys", async () => {
    setAppLocaleOverride("en")
    const openSpy = vi.spyOn(readerEngineRegistry, "open")

    // 1. 3104 CORRUPTED_EPUB -> localized en & zh copy (never raw "client.reader.corrupted_epub")
    openSpy.mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: READER_ERROR_CODES.CORRUPTED_EPUB,
          key: "client.reader.corrupted_epub",
        })
      )
    )

    const { rerender } = render(
      <ReaderViewport
        tabId="vp-err-3104"
        bookId="book-err-1"
        bookHash={"a".repeat(64)}
        format="EPUB"
        title="Corrupted EPUB"
        compiledStyle={makeCompiledStyle()}
      />
    )

    const alert3104 = await screen.findByRole("alert")
    expect(alert3104).toHaveTextContent(
      "The EPUB archive is corrupted or uses an unsupported compression method."
    )
    expect(alert3104).not.toHaveTextContent("client.reader.corrupted_epub")

    act(() => {
      setAppLocaleOverride("zh")
    })
    expect(alert3104).toHaveTextContent(
      "EPUB 文件结构损坏或包含不支持的压缩格式。"
    )

    // 2. 3105 ENTRY_TOO_LARGE -> localized zh copy
    openSpy.mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: READER_ERROR_CODES.ENTRY_TOO_LARGE,
          key: "client.reader.entry_too_large",
        })
      )
    )
    rerender(
      <ReaderViewport
        tabId="vp-err-3105"
        bookId="book-err-2"
        bookHash={"b".repeat(64)}
        format="EPUB"
        title="Bomb EPUB"
        compiledStyle={makeCompiledStyle()}
      />
    )
    const alert3105 = await screen.findByRole("alert")
    expect(alert3105).toHaveTextContent("书籍内部条目或目录体积超过安全限制。")
    expect(alert3105).not.toHaveTextContent("client.reader.entry_too_large")

    // 3. 2105 BOOK_FILE_ERROR_CODES.NOT_FOUND -> localized en & zh file-not-found copy
    setAppLocaleOverride("en")
    openSpy.mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: BOOK_FILE_ERROR_CODES.NOT_FOUND,
          key: "library.book.file.not_found",
        })
      )
    )
    rerender(
      <ReaderViewport
        tabId="vp-err-2105"
        bookId="book-err-2105"
        bookHash={"e".repeat(64)}
        format="EPUB"
        title="Missing Local File"
        compiledStyle={makeCompiledStyle()}
      />
    )
    const alert2105 = await screen.findByRole("alert")
    expect(alert2105).toHaveTextContent("Book file not found.")
    expect(alert2105).not.toHaveTextContent("library.book.file.not_found")
    act(() => {
      setAppLocaleOverride("zh")
    })
    expect(alert2105).toHaveTextContent("书籍文件不存在。")

    // 5. Unmapped CommandError (e.g. 9002 common.internal_server_error) -> open_failed fallback without leaking dot-key
    setAppLocaleOverride("en")
    openSpy.mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: 9002,
          key: "common.internal_server_error",
        })
      )
    )
    rerender(
      <ReaderViewport
        tabId="vp-err-unmapped"
        bookId="book-err-3"
        bookHash={"c".repeat(64)}
        format="EPUB"
        title="Internal Failure"
        compiledStyle={makeCompiledStyle()}
      />
    )
    const alertFallback = await screen.findByRole("alert")
    expect(alertFallback).toHaveTextContent(
      "Failed to open e-book. Please try again."
    )
    expect(alertFallback).not.toHaveTextContent("common.internal_server_error")
  })

  it("renders bottom-right page number in paginated mode, percentage in scrolled mode, and hides when disabled", async () => {
    let capturedEvents:
      | Parameters<typeof readerEngineRegistry.open>[1]["events"]
      | null = null
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        capturedEvents = params.events
        return makeFakeInstance("Page Number Test")
      }
    )

    const baseProfile = getDefaultReaderProfile(false)
    const compileWith = (flow: "paginated" | "scrolled", showPageNumber: boolean) =>
      compileReaderStyle(
        {
          ...baseProfile,
          behavior: {
            ...baseProfile.behavior,
            flow,
            showPageNumber,
          },
        },
        [],
        "shiro-font://localhost/font/",
        false,
        1024
      )

    const { rerender } = render(
      <ReaderViewport
        tabId="vp-page-num"
        bookId="book-page-num"
        bookHash={"c".repeat(64)}
        format="EPUB"
        title="Page Number Test"
        compiledStyle={compileWith("paginated", true)}
      />
    )

    await waitFor(() => {
      expect(capturedEvents).not.toBeNull()
    })

    act(() => {
      capturedEvents?.onRelocate({
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "ch1.xhtml",
          target: { kind: "start" },
        },
        fraction: 0.424,
        sectionIndex: 0,
        sectionTotal: 5,
        activeTocIndex: 0,
        pageStats: { current: 3, total: 12 },
      })
    })

    expect(screen.getByTestId("reader-page-number-overlay")).toHaveTextContent(
      "3 / 12"
    )

    // Scrolled mode shows reading percentage
    rerender(
      <ReaderViewport
        tabId="vp-page-num"
        bookId="book-page-num"
        bookHash={"c".repeat(64)}
        format="EPUB"
        title="Page Number Test"
        compiledStyle={compileWith("scrolled", true)}
      />
    )
    expect(screen.getByTestId("reader-page-number-overlay")).toHaveTextContent(
      "42%"
    )

    // Disabled hides the overlay completely
    rerender(
      <ReaderViewport
        tabId="vp-page-num"
        bookId="book-page-num"
        bookHash={"c".repeat(64)}
        format="EPUB"
        title="Page Number Test"
        compiledStyle={compileWith("paginated", false)}
      />
    )
    expect(
      screen.queryByTestId("reader-page-number-overlay")
    ).not.toBeInTheDocument()
  })

  it("renders fixed-layout zoom controls and EPUB3 footnote popover with source jump, internal/external link clicks, and Escape dismissal", async () => {
    const setFixedZoom = vi.fn()
    const fixedInstance: ReaderDocumentInstance = {
      ...makeFakeInstance("FXL & Footnote Book"),
      capabilities: {
        ...makeFakeInstance("x").capabilities,
        supportsFixedZoom: true,
      },
      metadata: {
        title: "FXL & Footnote Book",
        author: null,
        language: "en",
        direction: "ltr",
        isFixedLayout: true,
      },
      getFixedZoom: () => "fit-page",
      setFixedZoom,
    }

    let capturedOnFootnote: ((fn: FootnotePayload) => void) | undefined
    const onInternalLink = vi.fn()
    const onExternalLink = vi.fn()

    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        capturedOnFootnote = params.events.onFootnote as typeof capturedOnFootnote
        return fixedInstance
      }
    )

    const { rerender } = render(
      <ReaderViewport
        tabId="vp-fxl-fn"
        bookId="book-fxl-fn"
        bookHash={"f".repeat(64)}
        format="EPUB"
        title="FXL & Footnote Book"
        compiledStyle={makeCompiledStyle()}
        onInternalLink={onInternalLink}
        onExternalLink={onExternalLink}
      />
    )

    await waitFor(() => {
      expect(screen.getByTestId("reader-fixed-zoom-controls")).toBeInTheDocument()
    })

    // Fixed zoom controls drive setFixedZoom
    const fitToggle = screen.getByRole("button", { name: "Fit width" })
    expect(fitToggle).toHaveTextContent("Fit page")
    fireEvent.click(fitToggle)
    expect(setFixedZoom).toHaveBeenCalledWith("fit-width")
    fireEvent.click(screen.getByRole("button", { name: "Zoom in" }))
    expect(setFixedZoom).toHaveBeenCalledWith(1.25)

    // Footnote popover displays sanitized HTML and jumps on action click
    act(() => {
      capturedOnFootnote?.({
        href: "OEBPS/notes.xhtml#fn-1",
        locator: {
          kind: "epub",
          spine_index: 2,
          href: "OEBPS/notes.xhtml",
          target: { kind: "fragment", fragment: "fn-1" },
        },
        kind: "footnote",
        html: "<p>Detailed explanation here.</p>",
        text: "Detailed explanation here.",
        anchorRect: { left: 100, top: 80, width: 14, height: 18 },
      })
    })

    expect(screen.getByTestId("reader-footnote-popover")).toBeInTheDocument()
    expect(screen.getByTestId("reader-footnote-content")).toHaveTextContent(
      "Detailed explanation here."
    )

    fireEvent.click(screen.getByRole("button", { name: /Jump to note/i }))
    expect(onInternalLink).toHaveBeenCalledWith("OEBPS/notes.xhtml#fn-1", null)
    expect(fixedInstance.goToLocator).toHaveBeenCalledWith({
      kind: "epub",
      spine_index: 2,
      href: "OEBPS/notes.xhtml",
      target: { kind: "fragment", fragment: "fn-1" },
    })
    expect(screen.queryByTestId("reader-footnote-popover")).not.toBeInTheDocument()

    // Clicking an internal link inside footnote HTML navigates via goToLocator and closes popover
    act(() => {
      capturedOnFootnote?.({
        href: "OEBPS/notes.xhtml#fn-links",
        locator: null,
        kind: "endnote",
        html: '<p>See <a href="OEBPS/ch3.xhtml#sec-2">Chapter 3</a> or <a href="https://example.org/cite">Citation</a>.</p>',
        text: "See Chapter 3 or Citation.",
        anchorRect: null,
      })
    })
    fireEvent.click(screen.getByRole("link", { name: "Chapter 3" }))
    expect(screen.queryByTestId("reader-footnote-popover")).not.toBeInTheDocument()
    expect(fixedInstance.goToLocator).toHaveBeenLastCalledWith({
      kind: "epub",
      spine_index: null,
      href: "OEBPS/ch3.xhtml",
      target: { kind: "fragment", fragment: "sec-2" },
    })

    // Clicking an external link inside footnote HTML delegates to onExternalLink when provided
    act(() => {
      capturedOnFootnote?.({
        href: "OEBPS/notes.xhtml#fn-links",
        locator: null,
        kind: "biblioentry",
        html: '<p><a href="https://example.org/cite">Citation</a></p>',
        text: "Citation",
        anchorRect: null,
      })
    })
    fireEvent.click(screen.getByRole("link", { name: "Citation" }))
    expect(screen.queryByTestId("reader-footnote-popover")).not.toBeInTheDocument()
    expect(onExternalLink).toHaveBeenCalledWith("https://example.org/cite")

    // Without onExternalLink callback, external link inside footnote opens ExternalLinkConfirmDialog
    rerender(
      <ReaderViewport
        tabId="vp-fxl-fn"
        bookId="book-fxl-fn"
        bookHash={"f".repeat(64)}
        format="EPUB"
        title="FXL & Footnote Book"
        compiledStyle={makeCompiledStyle()}
      />
    )
    act(() => {
      capturedOnFootnote?.({
        href: "OEBPS/notes.xhtml#fn-ext",
        locator: null,
        kind: "note",
        html: '<p><a href="mailto:author@example.org">Email Author</a></p>',
        text: "Email Author",
        anchorRect: null,
      })
    })
    fireEvent.click(screen.getByRole("link", { name: "Email Author" }))
    expect(
      await screen.findByTestId("external-link-target-url")
    ).toHaveTextContent("mailto:author@example.org")
    fireEvent.click(screen.getByRole("button", { name: /Cancel|取消/i }))

    // Escape key dismisses open footnote popover
    act(() => {
      capturedOnFootnote?.({
        href: "OEBPS/notes.xhtml#fn-2",
        locator: null,
        kind: "definition",
        html: "<p>Second note.</p>",
        text: "Second note.",
        anchorRect: null,
      })
    })
    expect(screen.getByTestId("reader-footnote-popover")).toBeInTheDocument()
    fireEvent.keyDown(document, { key: "Escape" })
    expect(screen.queryByTestId("reader-footnote-popover")).not.toBeInTheDocument()
  })

  it("unifies detected EPUB surface across ReaderViewport in default mode, respects inheritOuterSurfaceBackground, and ignores detected surface for explicit presets", async () => {
    let emitSurface: ((surface: DetectedDocumentSurface | null) => void) | undefined
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        emitSurface = params.events.onDocumentSurfaceChange
        return makeFakeInstance("Surface Viewport Book")
      }
    )

    const onSurfaceChange = vi.fn()
    const { rerender } = render(
      <ReaderViewport
        tabId="vp-surf"
        bookId="book-surf"
        bookHash={"a".repeat(64)}
        format="EPUB"
        title="Surface Viewport Book"
        compiledStyle={makeCompiledStyle("default")}
        onDocumentSurfaceChange={onSurfaceChange}
      />
    )

    const root = document.querySelector<HTMLElement>("[data-reader-root]")!
    expect(root).toHaveAttribute("data-reader-surface", "default")
    expect(root).toHaveAttribute("data-dark-surface", "false")
    expect(root.style.backgroundColor).toBe("rgb(255, 255, 255)")

    await waitFor(() => {
      expect(emitSurface).toBeDefined()
    })

    const darkTexturedSurface: DetectedDocumentSurface = {
      hasPublisherBackground: true,
      backgroundColorHex: "#15171c",
      backgroundImage: 'url("blob:http://localhost/paper-bg")',
      backgroundRepeat: "repeat",
      backgroundPosition: "center top",
      backgroundSize: "auto",
      isDark: true,
      foregroundColorHex: "#e2e8f0",
    }

    act(() => {
      emitSurface?.(darkTexturedSurface)
    })

    expect(onSurfaceChange).toHaveBeenLastCalledWith(darkTexturedSurface)
    expect(root).toHaveAttribute("data-dark-surface", "true")
    expect(root.style.colorScheme).toBe("dark")
    expect(root.style.backgroundColor).toBe("rgb(21, 23, 28)")
    expect(root.style.backgroundImage).toContain("blob:http://localhost/paper-bg")

    // When inheritOuterSurfaceBackground=true with backgroundImage, viewport goes transparent to avoid tiling seam
    rerender(
      <ReaderViewport
        tabId="vp-surf"
        bookId="book-surf"
        bookHash={"a".repeat(64)}
        format="EPUB"
        title="Surface Viewport Book"
        compiledStyle={makeCompiledStyle("default")}
        inheritOuterSurfaceBackground={true}
        onDocumentSurfaceChange={onSurfaceChange}
      />
    )
    expect(root.style.backgroundColor).toBe("transparent")
    expect(root.style.backgroundImage).toBe("")

    // Switching to explicit preset sepia_warm overrides detected EPUB surface completely
    rerender(
      <ReaderViewport
        tabId="vp-surf"
        bookId="book-surf"
        bookHash={"a".repeat(64)}
        format="EPUB"
        title="Surface Viewport Book"
        compiledStyle={makeCompiledStyle("sepia_warm")}
        inheritOuterSurfaceBackground={true}
        onDocumentSurfaceChange={onSurfaceChange}
      />
    )
    expect(root).toHaveAttribute("data-reader-surface", "sepia_warm")
    expect(root).toHaveAttribute("data-dark-surface", "false")
    expect(root.style.colorScheme).toBe("light")
    expect(root.style.backgroundColor).toBe("rgb(246, 239, 226)")
    expect(root.style.backgroundImage).toBe("")
  })

  it("emits debounced ProgressSample and objective InteractionEvent telemetry on relocation without reading-difficulty fields", async () => {
    const mockBridge = createMockReaderBridge()
    setReaderBridgeForTest(mockBridge)

    let capturedEvents: Parameters<typeof readerEngineRegistry.open>[1]["events"] | null = null
    let resolveOpen!: (inst: ReaderDocumentInstance) => void
    vi.spyOn(readerEngineRegistry, "open").mockImplementation((_format, params) => {
      capturedEvents = params.events
      return new Promise<ReaderDocumentInstance>((resolve) => {
        resolveOpen = resolve
      })
    })

    const makeSnap = (fraction: number, unitOffset: number, current: number) => ({
      locator: { kind: "epub" as const, spine_index: 0, href: "OEBPS/ch1.xhtml", target: { kind: "start" as const } },
      fraction,
      unitOffset,
      sectionIndex: 0,
      sectionTotal: 8,
      activeTocIndex: 0,
      pageStats: { current, total: 10 },
    })

    vi.useFakeTimers()
    try {
      const bookId = "book-telemetry"
      const { unmount } = render(
        <ReaderViewport tabId="vp-telemetry" bookId={bookId} bookHash={"d".repeat(64)} format="EPUB" title="Telemetry Book" compiledStyle={makeCompiledStyle()} />
      )

      await act(async () => {
        resolveOpen(makeFakeInstance("Telemetry Book"))
        await Promise.resolve()
      })
      expect(mockBridge.getRecordedTelemetry(bookId)).toHaveLength(1)
      expect(mockBridge.getRecordedTelemetry(bookId)[0]?.payload).toEqual({
        stream: "interaction_event",
        data: { kind: { event: "session_open" } },
      })

      act(() => { capturedEvents?.onRelocate(makeSnap(0.1, 0.15, 1)) })
      act(() => { vi.advanceTimersByTime(500) })
      expect(mockBridge.getRecordedTelemetry(bookId).filter((e) => e.payload.stream === "progress_sample")).toHaveLength(0)

      // Second relocation emits page_turn immediately and resets ProgressSample debounce timer
      act(() => { capturedEvents?.onRelocate(makeSnap(0.12, 0.25, 2)) })
      const pageTurns = mockBridge
        .getRecordedTelemetry(bookId)
        .filter((e) => e.payload.stream === "interaction_event" && e.payload.data.kind.event === "page_turn")
      expect(pageTurns).toHaveLength(1)
      expect(pageTurns[0]?.payload).toEqual({
        stream: "interaction_event",
        data: { kind: { event: "page_turn", detail: { direction: "forward", page_delta: 1 } } },
      })

      act(() => { vi.advanceTimersByTime(600) })
      expect(mockBridge.getRecordedTelemetry(bookId).filter((e) => e.payload.stream === "progress_sample")).toHaveLength(0)

      act(() => { vi.advanceTimersByTime(450) })
      const samples = mockBridge.getRecordedTelemetry(bookId).filter((e) => e.payload.stream === "progress_sample")
      expect(samples).toHaveLength(1)
      expect(samples[0]?.payload).toEqual({
        stream: "progress_sample",
        data: {
          locator: { format: "epub", resource_path: "OEBPS/ch1.xhtml", fragment: null, target: { kind: "unit_offset", value: 0.25 } },
          chapter_index: 0,
          progression: 0.12,
          visible_start_offset: null,
          visible_end_offset: null,
          render_mode: "paginated",
          is_closing_flush: false,
        },
      })

      unmount()

      const recorded = mockBridge.getRecordedTelemetry(bookId)
      expect(recorded).toHaveLength(5)
      expect(recorded[3]?.payload).toMatchObject({ stream: "progress_sample", data: { progression: 0.12, is_closing_flush: true } })
      expect(recorded[4]?.payload).toEqual({ stream: "interaction_event", data: { kind: { event: "session_close" } } })
      expect(new Set(recorded.map((e) => e.sessionId)).size).toBe(1)

      for (let i = 0; i < recorded.length; i += 1) {
        const entry = recorded[i]!
        expect(entry.bookId).toBe(bookId)
        expect(entry.sessionId).toMatch(UUID_V7_REGEX)
        if (i > 0) expect(entry.monotonicMs).toBeGreaterThanOrEqual(recorded[i - 1]!.monotonicMs)
        if (entry.payload.stream === "progress_sample") {
          expect(Object.keys(entry.payload.data).sort()).toEqual([
            "chapter_index", "is_closing_flush", "locator", "progression", "render_mode", "visible_end_offset", "visible_start_offset",
          ])
        }
        expect(JSON.stringify(entry.payload)).not.toMatch(FORBIDDEN_DIFFICULTY_FIELD_REGEX)
      }
    } finally {
      vi.useRealTimers()
    }
  })

  it("normalizes jump relocations (fractional unitOffset, range CFI, malformed CFI) into u64-safe telemetry payloads", async () => {
    const mockBridge = createMockReaderBridge()
    setReaderBridgeForTest(mockBridge)

    let capturedEvents: Parameters<typeof readerEngineRegistry.open>[1]["events"] | null = null
    let resolveOpen!: (inst: ReaderDocumentInstance) => void
    vi.spyOn(readerEngineRegistry, "open").mockImplementation((_format, params) => {
      capturedEvents = params.events
      return new Promise<ReaderDocumentInstance>((resolve) => {
        resolveOpen = resolve
      })
    })

    vi.useFakeTimers()
    try {
      const bookId = "book-jump-telemetry"
      render(
        <ReaderViewport
          tabId="vp-jump-telemetry"
          bookId={bookId}
          bookHash={"c".repeat(64)}
          format="EPUB"
          title="Jump Telemetry Book"
          compiledStyle={makeCompiledStyle()}
        />
      )

      await act(async () => {
        resolveOpen(makeFakeInstance("Jump Telemetry Book"))
        await Promise.resolve()
      })

      act(() => {
        capturedEvents?.onRelocate({
          locator: {
            kind: "epub",
            spine_index: 0,
            href: "OEBPS/ch1.xhtml",
            target: { kind: "start" },
          },
          fraction: 0.05,
          unitOffset: 0,
          sectionIndex: 0,
          sectionTotal: 10,
          activeTocIndex: 0,
          pageStats: { current: 1, total: 10 },
        })
      })

      // Simulate progress-bar jump landing on fractional unitOffset with a range CFI
      act(() => {
        capturedEvents?.onRelocate({
          locator: {
            kind: "epub",
            spine_index: 3,
            href: "/OEBPS/../OEBPS/ch4.xhtml#sec1 ",
            target: { kind: "cfi", cfi: "epubcfi(/6/4!/4/2,/1:0,/1:10)" },
          },
          fraction: 0.63,
          unitOffset: 0.37142857,
          sectionIndex: 3,
          sectionTotal: 10,
          activeTocIndex: 3,
          pageStats: { current: 48, total: 80 },
        })
      })
      act(() => {
        vi.advanceTimersByTime(1100)
      })

      // Malformed CFI falls back cleanly to unit_offset
      act(() => {
        capturedEvents?.onRelocate({
          locator: {
            kind: "epub",
            spine_index: 4,
            href: "OEBPS/ch5.xhtml",
            target: { kind: "cfi", cfi: "bad-cfi" },
          },
          fraction: 0.72,
          unitOffset: 0.425,
          sectionIndex: 4,
          sectionTotal: 10,
          activeTocIndex: 4,
          pageStats: { current: 56, total: 80 },
        })
      })
      act(() => {
        vi.advanceTimersByTime(1100)
      })

      const recorded = mockBridge.getRecordedTelemetry(bookId)
      const jumpTurn = recorded.find(
        (e) =>
          e.payload.stream === "interaction_event" &&
          e.payload.data.kind.event === "page_turn" &&
          e.payload.data.kind.detail.direction === "jump"
      )
      expect(jumpTurn?.payload).toEqual({
        stream: "interaction_event",
        data: {
          kind: {
            event: "page_turn",
            detail: { direction: "jump", page_delta: 47 },
          },
        },
      })

      const samples = recorded.filter(
        (e): e is TelemetryEventInput & {
          readonly payload: Extract<TelemetryEventInput["payload"], { readonly stream: "progress_sample" }>
        } => e.payload.stream === "progress_sample"
      )
      expect(samples).toHaveLength(2)
      expect(samples[0]?.payload.data).toEqual({
        locator: {
          format: "epub",
          resource_path: "OEBPS/ch4.xhtml",
          fragment: null,
          target: { kind: "cfi", value: "epubcfi(/6/4!/4/2/1:0)" },
        },
        chapter_index: 3,
        progression: 0.63,
        visible_start_offset: null,
        visible_end_offset: null,
        render_mode: "paginated",
        is_closing_flush: false,
      })
      expect(samples[1]?.payload.data).toEqual({
        locator: {
          format: "epub",
          resource_path: "OEBPS/ch5.xhtml",
          fragment: null,
          target: { kind: "unit_offset", value: 0.425 },
        },
        chapter_index: 4,
        progression: 0.72,
        visible_start_offset: null,
        visible_end_offset: null,
        render_mode: "paginated",
        is_closing_flush: false,
      })
    } finally {
      vi.useRealTimers()
    }
  })

  it("visually deduplicates overlapping same-locator same-style spans via aggregateOverlappingSpansByStyle and maps 4001..4199 CAS/container errors", async () => {
    const bookId = "book-overlap-cas"
    const sharedLocator = { kind: "epub" as const, spine_index: 0, href: "ch1.xhtml", target: { cfi: "epubcfi(/6/2!/4/2,/1:0,/1:18)" } }
    const makeSpan = (style: HighlightItem["appearance"]["style"], color: string, ts: string): HighlightItem => ({
      id: createCommandId(), book_id: bookId, locator: sharedLocator, progression: 0.2, quote: "Overlapping quote",
      appearance: { style, color }, created_at: ts, updated_at: ts,
    })
    const spanA = makeSpan("highlight", "#FFE58FFF", "2026-01-01T00:00:01.000Z")
    const spanB = makeSpan("highlight", "#FFE58FFF", "2026-01-01T00:00:02.000Z")
    const spanDistinct = makeSpan("underline", "#95DE64FF", "2026-01-01T00:00:03.000Z")
    expect(aggregateOverlappingSpansByStyle([spanA, spanB, spanDistinct])).toHaveLength(2)

    tauriTestHost.attachReaderAnnotations({
      projectBookBookmarks: () => [],
      projectBookHighlights: (id) => (id === bookId ? [spanA, spanB, spanDistinct] : []),
    })
    tauriTestHost.invalidateRegions([{ kind: "book_highlights", bookId }])

    let capturedEvents: Parameters<typeof readerEngineRegistry.open>[1]["events"] | null = null
    const openSpy = vi.spyOn(readerEngineRegistry, "open").mockImplementation(async (_format, params) => {
      capturedEvents = params.events
      return makeFakeInstance("Overlap Book")
    })

    const { rerender } = render(
      <ReaderViewport tabId="vp-overlap" bookId={bookId} bookHash={"e".repeat(64)} format="EPUB" title="Overlap Book" compiledStyle={makeCompiledStyle()} />
    )

    const root = document.querySelector<HTMLElement>("[data-reader-root]")!
    await waitFor(() => {
      expect(root).toHaveAttribute("data-visible-highlight-count", "2")
      expect(capturedEvents).not.toBeNull()
    })

    // Tapping the deduplicated second overlapping span still resolves to the aggregated toolbar session
    act(() => {
      capturedEvents?.onHighlightTap?.({
        highlightId: spanB.id,
        sectionIndex: 0,
        anchor: { preferredPlacement: "top", anchorX: 300, topY: 180, bottomY: 204 },
      })
    })
    expect(await screen.findByTestId("selection-toolbar-highlight-panel")).toBeInTheDocument()

    // 4001..4199 CAS / container error code mappings (localized en & zh, never leaking raw dot-keys)
    const casCases: ReadonlyArray<readonly [number, string, "en" | "zh", string]> = [
      [4002, "sync.adjudication.asset_not_in_cas", "en", "Book file not found."],
      [4105, "cas.corrupt_book", "en", "The EPUB archive is corrupted or uses an unsupported compression method."],
      [4106, "cas.policy_rejected", "zh", "书籍文件不存在。"],
      [4107, "cas.sandbox_timeout", "en", "Failed to open e-book. Please try again."],
      [4120, "cas.container.entry_too_large", "zh", "书籍内部条目或目录体积超过安全限制。"],
      [4188, "sync.cas.unlisted_fault", "en", "The EPUB archive is corrupted or uses an unsupported compression method."],
    ]
    for (const [code, key, locale, expected] of casCases) {
      setAppLocaleOverride(locale)
      openSpy.mockRejectedValueOnce(new CommandError(makeCommandErrorPayload({ code, key })))
      rerender(
        <ReaderViewport tabId={`vp-cas-${code}`} bookId={`book-cas-${code}`} bookHash={"f".repeat(64)} format="EPUB" title={`CAS ${code}`} compiledStyle={makeCompiledStyle()} />
      )
      const alert = await screen.findByRole("alert")
      expect(alert).toHaveTextContent(expected)
      expect(alert).not.toHaveTextContent(key)
    }
  })
})
