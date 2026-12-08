import { act, fireEvent, render, screen, waitFor } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import {
  BOOK_FILE_ERROR_CODES,
  READER_ERROR_CODES,
  setReaderBridgeForTest,
} from "@shiro/ui-shared/api/reader-bridge"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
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
import { setAppLocaleOverride } from "@shiro/ui-shared/lib/i18n"
import { makeCommandErrorPayload } from "../../../support/builders"
import { createMockReaderBridge } from "../../../support/fake-reader"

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
})
