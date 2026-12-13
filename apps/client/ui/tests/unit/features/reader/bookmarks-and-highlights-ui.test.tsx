import { StrictMode } from "react"
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { DesktopReaderChrome } from "@shiro/desktop-ui/reader/DesktopReaderChrome"
import { MobileReaderOverlay } from "@shiro/mobile-ui/reader/MobileReaderOverlay"
import {
  mobileReaderStore,
  resetMobileReaderStoreForTest,
} from "@shiro/mobile-ui/reader/mobile-reader-store"
import {
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  setReaderBridgeForTest,
} from "@shiro/ui-shared/api/reader-bridge"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { createMockReaderBridge } from "../../../support/fake-reader"
import {
  bookAnnotationStore,
  resetBookAnnotationStoreForTest,
} from "@shiro/ui-shared/features/reader/annotations/book-annotation-store"
import {
  highlightColorMemory,
  resetHighlightColorMemoryForTest,
} from "@shiro/ui-shared/features/reader/annotations/highlight-color-memory"
import {
  DEFAULT_HIGHLIGHT_COLOR,
  DEFAULT_HIGHLIGHT_STYLE_COLORS,
  HIGHLIGHT_COLOR_BLACK,
  HIGHLIGHT_COLOR_BLUE,
  HIGHLIGHT_COLOR_GREEN,
  HIGHLIGHT_COLOR_RED,
  HIGHLIGHT_FILL_OPACITY,
  HIGHLIGHT_PALETTE,
} from "@shiro/ui-shared/features/reader/annotations/palette"
import { ReaderNavigationPanel } from "@shiro/ui-shared/features/reader/components/reader-navigation-panel"
import { ReaderViewport } from "@shiro/ui-shared/features/reader/components/reader-viewport"
import { SelectionToolbar } from "@shiro/ui-shared/features/reader/components/selection-toolbar"
import type { HighlightItem } from "@shiro/ui-shared/features/reader/contracts/annotations"
import type {
  ActiveHighlightTapPayload,
  BookNavigationData,
  EngineCapabilities,
  OpenDocumentParams,
  ReaderDocumentInstance,
  ReaderTocNode,
  RelocationSnapshot,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import type { SelectionContext } from "@shiro/ui-shared/features/reader/contracts/selection"
import type { CompiledReaderStyle } from "@shiro/ui-shared/features/reader/contracts/settings"
import { readerEngineRegistry } from "@shiro/ui-shared/features/reader/engine/engine-registry"
import { canonicalCfiResolver } from "@shiro/ui-shared/features/reader/engine/epub/canonical-cfi"
import { ContinuousScrollRenderer } from "@shiro/ui-shared/features/reader/engine/epub/continuous-scroll-renderer"
import { FoliateEpubEngine } from "@shiro/ui-shared/features/reader/engine/epub/foliate-epub-engine"
import {
  Overlayer,
  SectionHighlightOverlayRegistry,
  collectHighlightRangeRects,
  resolveHighlightDrawSpec,
} from "@shiro/ui-shared/features/reader/engine/epub/overlayer-renderer"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  getErrorNotifications,
  notifyRustError,
} from "@shiro/ui-shared/lib/error-notifications"
import { setAppLocaleOverride } from "@shiro/ui-shared/lib/i18n"
import { REGION_UNSUBSCRIBE_GRACE_MS } from "@shiro/ui-shared/region"
import {
  makeBook,
  makeCommandErrorPayload,
  makeMultiBookmarksAtLocator,
} from "../../../support/builders"
import { tauriTestHost } from "../../../support/mock-tauri"
import { renderWithProviders } from "../../../support/render"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i

const BASE_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
}

const TEST_STYLE: CompiledReaderStyle = {
  surface: "paper_light",
  isDarkSurface: false,
  surfaceBackgroundHex: "#fcfcfa",
  viewportCssVars: {},
  viewportPaddingInlinePx: 0,
  paginatorAttributes: {
    flow: "paginated",
    margin: "36px",
    gap: "6%",
    maxInlineSize: "760px",
    maxColumnCount: "2",
    animated: true,
  },
  showPageNumber: true,
  seamlessScroll: false,
  chapterCss: "",
  customFontFace: null,
  usesFontFaceFallback: false,
}

function makeRect(left: number, top: number, width: number, height: number): DOMRect {
  return {
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    x: left,
    y: top,
    toJSON: () => ({}),
  }
}

describe("Bookmarks & Highlights UI", () => {
  beforeEach(() => {
    resetBookAnnotationStoreForTest()
    resetHighlightColorMemoryForTest()
    setReaderBridgeForTest(createMockReaderBridge())
  })

  afterEach(() => {
    resetMobileReaderStoreForTest()
    setAppLocaleOverride(null)
    vi.restoreAllMocks()
  })

  it("keeps SelectionToolbar compact initially, maps all 4 styles to their 5-color palette defaults, toggles off/re-highlights, and hides Highlight when locator is null", async () => {
    expect(HIGHLIGHT_PALETTE).toHaveLength(5)
    expect(HIGHLIGHT_PALETTE.map((item) => item.id)).toEqual([
      "yellow",
      "red",
      "blue",
      "green",
      "black",
    ])
    expect(DEFAULT_HIGHLIGHT_STYLE_COLORS).toEqual({
      highlight: DEFAULT_HIGHLIGHT_COLOR,
      underline: HIGHLIGHT_COLOR_RED,
      wavy_underline: HIGHLIGHT_COLOR_BLUE,
      strikethrough: HIGHLIGHT_COLOR_BLACK,
    })
    expect(
      resolveHighlightDrawSpec({ style: "strikethrough", color: null }).options
        .color
    ).toBe(HIGHLIGHT_COLOR_BLACK)

    const bridge = createMockReaderBridge()
    const createSpy = vi.spyOn(bridge, "bookHighlightAdd")
    const changeSpy = vi.spyOn(bridge, "bookHighlightRestyle")
    const deleteSpy = vi.spyOn(bridge, "bookHighlightRemove")
    setReaderBridgeForTest(bridge)

    const clearSpy = vi.fn()
    const clearNativeSpy = vi.fn()
    const originalSelection: SelectionContext = {
      tabId: "tab-1",
      bookId: "book-hl-1",
      bookHash: "a".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:12)" },
      },
      progression: 0.25,
      text: "Selected text",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 230,
      },
      clearSelection: clearSpy,
      clearNativeSelection: clearNativeSpy,
    }

    const { rerender } = render(
      <SelectionToolbar
        selection={originalSelection}
        capabilities={BASE_CAPS}
        isDarkSurface={true}
      />
    )

    // 1. Compact initial state: Copy + single icon-only Highlight button, no bottom panel
    const copyBtn = screen.getByRole("button", { name: /Copy|复制/i })
    expect(copyBtn.textContent?.trim()).toBe("")

    const highlightToggleBtn = screen.getByRole("button", {
      name: /^(Highlight|高亮)$/i,
    })
    expect(highlightToggleBtn.textContent?.trim()).toBe("")
    expect(highlightToggleBtn).toHaveAttribute("aria-pressed", "false")
    expect(highlightToggleBtn).toHaveAttribute("aria-expanded", "false")
    expect(highlightToggleBtn).not.toHaveClass("text-destructive")
    const initialHighlightSvg = highlightToggleBtn.querySelector("svg")
    expect(initialHighlightSvg).toHaveAttribute("viewBox", "0 0 20 20")
    expect(initialHighlightSvg).not.toHaveClass("lucide-trash")
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()

    // 2. One-click Highlight creates default Yamabuki Yellow highlight & expands bottom panel
    fireEvent.click(highlightToggleBtn)

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(1)
      expect(createSpy).toHaveBeenCalledWith(
        {
          id: expect.any(String),
          bookId: "book-hl-1",
          locator: originalSelection.locator,
          progression: 0.25,
          quote: "Selected text",
          appearance: {
            style: "highlight",
            color: DEFAULT_HIGHLIGHT_COLOR,
          },
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
      expect(clearNativeSpy).toHaveBeenCalledTimes(1)
    })
    expect(clearSpy).not.toHaveBeenCalled()

    const activeToggleBtn = screen.getByRole("button", {
      name: /^(Remove highlight|取消高亮)$/i,
    })
    expect(activeToggleBtn).toHaveAttribute("aria-pressed", "true")
    expect(activeToggleBtn).toHaveAttribute("aria-expanded", "true")
    expect(activeToggleBtn).toHaveClass("text-destructive")
    expect(activeToggleBtn).not.toHaveClass("bg-white/15")
    expect(activeToggleBtn).not.toHaveClass("bg-black/10")
    expect(activeToggleBtn.querySelector("svg")).toHaveClass("lucide-trash")

    const expandedPanel = screen.getByTestId(
      "selection-toolbar-highlight-panel"
    )
    const colorRow = within(expandedPanel).getByTestId(
      "selection-toolbar-color-row"
    )
    const styleRow = within(expandedPanel).getByTestId(
      "selection-toolbar-style-row"
    )
    const swatches = within(colorRow).getAllByRole("button")
    const styleBtns = within(styleRow).getAllByRole("button")
    expect(swatches).toHaveLength(HIGHLIGHT_PALETTE.length)
    expect(swatches[0]).toHaveAttribute("aria-pressed", "true")
    expect(styleBtns).toHaveLength(4)
    expect(styleBtns[0]).toHaveAttribute("aria-pressed", "true")
    const blackSwatch = within(colorRow).getByRole("button", {
      name: /Sumi Black|墨黑/i,
    })
    expect(blackSwatch).toHaveClass("ring-foreground/30")

    const createdId =
      bookAnnotationStore.getSnapshot("book-hl-1").highlights[0]!.id
    expect(createdId).toBe(createSpy.mock.calls[0]![0]!.id)

    // 3. Default style-to-color mapping across all 4 styles + idempotent re-click
    fireEvent.click(swatches[1]!)
    await waitFor(() => {
      expect(changeSpy).toHaveBeenCalledTimes(1)
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-hl-1",
        createdId,
        {
          style: "highlight",
          color: HIGHLIGHT_PALETTE[1]!.hex,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    fireEvent.click(swatches[1]!)
    expect(changeSpy).toHaveBeenCalledTimes(1)

    fireEvent.click(
      within(styleRow).getByRole("button", { name: /^(Underline|下划线)$/i })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-hl-1",
        createdId,
        {
          style: "underline",
          color: HIGHLIGHT_COLOR_RED,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    const wavyBtn = within(styleRow).getByRole("button", {
      name: /^(Wavy underline|波浪线)$/i,
    })
    fireEvent.click(wavyBtn)
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-hl-1",
        createdId,
        {
          style: "wavy_underline",
          color: HIGHLIGHT_COLOR_BLUE,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    const callsAfterWavy = changeSpy.mock.calls.length
    fireEvent.click(wavyBtn)
    expect(changeSpy).toHaveBeenCalledTimes(callsAfterWavy)

    fireEvent.click(
      within(styleRow).getByRole("button", {
        name: /^(Strikethrough|删除线)$/i,
      })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-hl-1",
        createdId,
        {
          style: "strikethrough",
          color: HIGHLIGHT_COLOR_BLACK,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    expect(blackSwatch).toHaveAttribute("aria-pressed", "true")
    expect(activeToggleBtn.querySelector("svg")).toHaveClass("lucide-trash")

    // 4. Re-clicking top Highlight toggle deletes highlight and collapses panel
    fireEvent.click(activeToggleBtn)
    await waitFor(() => {
      expect(deleteSpy).toHaveBeenCalledWith(
        "book-hl-1",
        createdId,
        expect.stringMatching(UUID_V7_REGEX)
      )
      expect(
        bookAnnotationStore.getSnapshot("book-hl-1").highlights
      ).toHaveLength(0)
    })
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
    const revertedHighlightBtn = screen.getByRole("button", {
      name: /^(Highlight|高亮)$/i,
    })
    expect(revertedHighlightBtn).not.toHaveClass("text-destructive")
    const revertedHighlightSvg = revertedHighlightBtn.querySelector("svg")
    expect(revertedHighlightSvg).toHaveAttribute("viewBox", "0 0 20 20")
    expect(revertedHighlightSvg).not.toHaveClass("lucide-trash")

    // Clicking Highlight again uses Highlight's remembered color (Coral Red)
    fireEvent.click(revertedHighlightBtn)
    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(2)
      expect(createSpy).toHaveBeenLastCalledWith(
        {
          id: expect.any(String),
          bookId: "book-hl-1",
          locator: originalSelection.locator,
          progression: 0.25,
          quote: "Selected text",
          appearance: {
            style: "highlight",
            color: HIGHLIGHT_PALETTE[1]!.hex,
          },
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    // 5. Selection without valid range CFI hides Highlight button and bottom panel
    rerender(
      <SelectionToolbar
        selection={{
          ...originalSelection,
          locator: null,
        }}
        capabilities={BASE_CAPS}
      />
    )
    expect(screen.getByRole("button", { name: /Copy|复制/i })).toBeInTheDocument()
    expect(
      screen.queryByRole("button", {
        name: /Highlight|高亮|Remove highlight|取消高亮/i,
      })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
  })

  it("reconciles rapid color and style switches queued while highlight creation is still pending", async () => {
    const bridge = createMockReaderBridge()
    const origCreate = bridge.bookHighlightAdd.bind(bridge)
    let releaseCreate!: () => void
    const createGate = new Promise<void>((resolve) => {
      releaseCreate = resolve
    })
    const createSpy = vi
      .spyOn(bridge, "bookHighlightAdd")
      .mockImplementation(async (input, commandId) => {
        await createGate
        return origCreate(input, commandId)
      })
    const changeSpy = vi.spyOn(bridge, "bookHighlightRestyle")
    setReaderBridgeForTest(bridge)

    const selection: SelectionContext = {
      tabId: "tab-race",
      bookId: "book-hl-race",
      bookHash: "b".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:12)" },
      },
      progression: 0.3,
      text: "Pending create excerpt",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 230,
      },
      clearSelection: vi.fn(),
      clearNativeSelection: vi.fn(),
    }

    render(<SelectionToolbar selection={selection} capabilities={BASE_CAPS} />)

    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    expect(createSpy).toHaveBeenCalledTimes(1)

    const colorRow = screen.getByTestId("selection-toolbar-color-row")
    const styleRow = screen.getByTestId("selection-toolbar-style-row")
    fireEvent.click(
      within(styleRow).getByRole("button", {
        name: /^(Underline|下划线)$/i,
      })
    )
    fireEvent.click(within(colorRow).getAllByRole("button")[2]!)

    // Still pending create: appearance change has not started yet
    expect(changeSpy).not.toHaveBeenCalled()

    releaseCreate()

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(1)
      expect(changeSpy).toHaveBeenCalledTimes(1)
      expect(changeSpy).toHaveBeenCalledWith(
        "book-hl-race",
        createSpy.mock.calls[0]![0]!.id,
        {
          style: "underline",
          color: HIGHLIGHT_PALETTE[2]!.hex,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
      expect(
        bookAnnotationStore.getSnapshot("book-hl-race").highlights[0]
          ?.appearance
      ).toEqual({
        style: "underline",
        color: `${HIGHLIGHT_PALETTE[2]!.hex}FF`,
      })
    })
  })

  it("renders translucent highlight and opaque line styles in Overlayer, handles tap hit-testing, and supports unit_offset bookmarks", async () => {
    const bridge = createMockReaderBridge()
    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
       <html xmlns="http://www.w3.org/1999/xhtml">
         <body><p id="p1">Alpha beta gamma delta epsilon.</p></body>
       </html>`,
      "application/xhtml+xml"
    )
    const p1 = doc.getElementById("p1")!
    const textNode = p1.firstChild!

    const origCreateRange = doc.createRange.bind(doc)
    doc.createRange = () => {
      const r = origCreateRange()
      r.getClientRects = () =>
        [makeRect(40, 80, 120, 22)] as unknown as DOMRectList
      r.getBoundingClientRect = () => makeRect(40, 80, 120, 22)
      return r
    }

    const overlayer = new Overlayer(doc)

    const r1 = doc.createRange()
    r1.setStart(textNode, 0)
    r1.setEnd(textNode, 5)
    const cfi1 = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      "epubcfi(/6/2[ch1]!)",
      r1
    )
    const r2 = doc.createRange()
    r2.setStart(textNode, 6)
    r2.setEnd(textNode, 10)
    const cfi2 = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      "epubcfi(/6/2[ch1]!)",
      r2
    )
    expect(cfi1).not.toBeNull()
    expect(cfi2).not.toBeNull()

    // Pre-create one translucent highlight, one opaque underline in ch1, and one highlight in ch2
    const h1Id = "00000000-0000-4000-8000-000000000101"
    const h2Id = "00000000-0000-4000-8000-000000000102"
    const hOtherSectionId = "00000000-0000-4000-8000-000000000103"
    await bridge.bookHighlightAdd(
      {
        id: h1Id,
        bookId: "book-ov-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: cfi1! },
        },
        progression: 0.1,
        quote: "Alpha",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )
    await bridge.bookHighlightAdd(
      {
        id: h2Id,
        bookId: "book-ov-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: cfi2! },
        },
        progression: 0.2,
        quote: "beta",
        appearance: { style: "underline", color: "#5896D2" },
      },
      createCommandId()
    )
    await bridge.bookHighlightAdd(
      {
        id: hOtherSectionId,
        bookId: "book-ov-1",
        locator: {
          kind: "epub",
          spine_index: 1,
          href: "OEBPS/ch2.xhtml",
          target: { cfi: "epubcfi(/6/4[ch2]!/4/2,/1:0,/1:4)" },
        },
        progression: 0.6,
        quote: "other",
        appearance: { style: "highlight", color: HIGHLIGHT_COLOR_GREEN },
      },
      createCommandId()
    )
    expect(textNode.textContent).toContain("Alpha")

    const goToTargets: Array<{
      index: number
      anchor?: ((d: Document) => Range | Element | number | null) | undefined
    }> = []

    class FakeRenderer extends EventTarget {
      scrolled = false
      page = 1
      pages = 4
      viewSize = 0
      size = 0
      getAttribute = () => null
      setAttribute = () => {}
      removeAttribute = () => {}
      hasAttribute = () => false
      setStyles = () => {}
      render = () => {}
      async goTo(target: {
        index: number
        anchor?: ((d: Document) => Range | Element | number | null) | undefined
      }) {
        goToTargets.push(target)
      }
      getContents() {
        return [{ index: 0, doc, overlayer }]
      }
    }

    const fakeRenderer = new FakeRenderer()
    const fakeView = document.createElement("div") as unknown as HTMLElement & {
      renderer: FakeRenderer
      book: unknown
      open(b: unknown): Promise<void>
      init(): Promise<void>
      close(): void
      goLeft(): Promise<void>
      goRight(): Promise<void>
      prev(): Promise<void>
      next(): Promise<void>
      goTo(): Promise<void>
      goToFraction(): Promise<void>
      getCFI(): string
      resolveCFI(): { index: number; anchor: () => null }
    }
    fakeView.renderer = fakeRenderer
    fakeView.open = async (b: unknown) => {
      fakeView.book = b
    }
    fakeView.init = async () => {}
    fakeView.close = () => {}
    fakeView.goLeft = async () => {}
    fakeView.goRight = async () => {}
    fakeView.prev = async () => {}
    fakeView.next = async () => {}
    fakeView.goTo = async () => {}
    fakeView.goToFraction = async () => {}
    fakeView.getCFI = () => "epubcfi(/6/2[ch1]!)"
    fakeView.resolveCFI = () => ({ index: 0, anchor: () => null })

    const fakeBook = {
      metadata: { title: "Overlay Test", language: "en" },
      toc: [{ label: "Ch 1", href: "OEBPS/ch1.xhtml" }],
      sections: [
        {
          id: "OEBPS/ch1.xhtml",
          cfi: "/6/2[ch1]",
          size: 100,
          linear: "yes",
          createDocument: async () => doc,
        },
      ],
      resolveHref: (href: string) =>
        href.includes("ch1") ? { index: 0, anchor: () => null } : null,
      destroy: () => {},
    }

    const engine = new FoliateEpubEngine({
      bridge,
      loadModules: async () => ({
        View: class {} as never,
        EPUB: class {
          async init() {
            return fakeBook
          }
        } as never,
      }),
      createView: () => fakeView as never,
    })

    const container = document.createElement("div")
    container.getBoundingClientRect = () => makeRect(0, 0, 800, 600)
    document.body.appendChild(container)

    const tapEvents: Array<{ x: number; y: number }> = []
    const highlightTapEvents: ActiveHighlightTapPayload[] = []

    const instance = await engine.open({
      tabId: "tab-ov",
      bookId: "book-ov-1",
      bookHash: "b".repeat(64),
      fallbackTitle: "Overlay Test",
      preloadedNavigation: {
        toc: [],
        linear_units: [],
        total_weight: 100,
      },
      initialLocator: undefined,
      initialStyle: TEST_STYLE,
      container,
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onHighlightTap: (payload) => highlightTapEvents.push(payload),
        onViewportTap: (x, y) => tapEvents.push({ x, y }),
        onExternalLink: () => {},
        onKeyCommand: () => {},
      },
    })

    act(() => {
      fakeView.dispatchEvent(
        new CustomEvent("load", { detail: { index: 0, doc } })
      )
      fakeView.dispatchEvent(
        new CustomEvent("create-overlay", { detail: { index: 0 } })
      )
    })

    await waitFor(() => {
      expect(
        bookAnnotationStore.getSnapshot("book-ov-1").highlights.map((h) => h.id)
      ).toEqual([h1Id, h2Id, hOtherSectionId])
      expect(
        bookAnnotationStore
          .getSectionHighlights("book-ov-1", { href: "OEBPS/ch1.xhtml" })
          .map((h) => h.id)
      ).toEqual([h1Id, h2Id])
      expect(overlayer.element.children.length).toBe(2)
    })

    // Verify highlight uses group-level translucent opacity and underline stays 100% opaque
    const svgGroups = Array.from(overlayer.element.children)
    expect(svgGroups[0]).toHaveAttribute("fill", DEFAULT_HIGHLIGHT_COLOR)
    expect(svgGroups[0]).toHaveAttribute(
      "opacity",
      String(HIGHLIGHT_FILL_OPACITY)
    )
    expect(svgGroups[0]).not.toHaveAttribute("fill-opacity")
    expect(svgGroups[1]).toHaveAttribute("fill", "#5896D2")
    expect(svgGroups[1]).not.toHaveAttribute("opacity")
    expect(svgGroups[1]).not.toHaveAttribute("fill-opacity")

    // Tapping overlapping region initially hits h2 (newer updated_at)
    const tapOverlap = () => {
      doc.dispatchEvent(
        new PointerEvent("pointerdown", {
          button: 0,
          isPrimary: true,
          pointerId: 1,
          clientX: 80,
          clientY: 90,
        })
      )
      doc.dispatchEvent(
        new PointerEvent("pointerup", {
          button: 0,
          isPrimary: true,
          pointerId: 1,
          clientX: 80,
          clientY: 90,
        })
      )
    }

    tapOverlap()
    expect(highlightTapEvents).toHaveLength(1)
    expect(highlightTapEvents[0]?.highlightId).toBe(h2Id)
    expect(tapEvents).toHaveLength(0)

    // Modifying h1 makes its updated_at newer than h2 -> tapping overlap now prioritizes h1
    await act(async () => {
      await bookAnnotationStore.restyleHighlight(
        "book-ov-1",
        h1Id,
        { style: "highlight", color: HIGHLIGHT_PALETTE[1]!.hex },
        bridge
      )
    })
    tapOverlap()
    expect(highlightTapEvents).toHaveLength(2)
    expect(highlightTapEvents[1]?.highlightId).toBe(h1Id)

    // Deleting h1 immediately removes it from Overlayer via store subscription
    await act(async () => {
      await bookAnnotationStore.removeHighlight("book-ov-1", h1Id, bridge)
    })
    expect(overlayer.element.children.length).toBe(1)

    // Scrolled paginator highlight jump with align: "center" computes centered fraction
    fakeRenderer.scrolled = true
    fakeRenderer.viewSize = 2000
    fakeRenderer.size = 600
    const centerRange = origCreateRange()
    centerRange.setStart(textNode, 0)
    centerRange.setEnd(textNode, 5)
    centerRange.getClientRects = () =>
      [makeRect(40, 800, 120, 40)] as unknown as DOMRectList
    centerRange.getBoundingClientRect = () => makeRect(40, 800, 120, 40)
    doc.createRange = () => centerRange
    await instance.goToLocator(
      {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: cfi2! },
      },
      { align: "center" }
    )
    const centeredTarget = goToTargets[goToTargets.length - 1]
    // margin(36) + centerY(820) - viewport(600)/2 = 556; 556 / 2000 = 0.278
    expect(centeredTarget?.anchor?.(doc)).toBeCloseTo(556 / 2000, 3)

    // unit_offset bookmark locator navigates to section with fractional anchor
    await instance.goToLocator({
      kind: "epub",
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "unit_offset", offset: 0.42 },
    })
    const unitTarget = goToTargets[goToTargets.length - 1]
    expect(unitTarget).toBeDefined()
    expect(unitTarget!.index).toBe(0)
    expect(unitTarget!.anchor?.(doc)).toBeCloseTo(0.42)

    await instance.destroy()
    container.remove()
  })

  it("renders bottom switcher in ReaderNavigationPanel with TOC, Bookmarks (edit/clear/jump/delete), and Highlights (jump/delete)", async () => {
    const bridge = createMockReaderBridge()
    const clearLabelSpy = vi.spyOn(bridge, "bookBookmarkLabelClear")
    setReaderBridgeForTest(bridge)

    const bookmarkId = "00000000-0000-4000-8000-000000000201"
    const highlightId = "00000000-0000-4000-8000-000000000202"
    await bridge.bookBookmarkAdd(
      {
        id: bookmarkId,
        bookId: "nav-book-1",
        locator: {
          kind: "epub",
          spine_index: 1,
          href: "OEBPS/ch2.xhtml",
          target: { kind: "cfi", cfi: "epubcfi(/6/4[ch2]!/4/2/1:0)" },
        },
        progression: 0.35,
        label: null,
      },
      createCommandId()
    )
    await bridge.bookHighlightAdd(
      {
        id: highlightId,
        bookId: "nav-book-1",
        locator: {
          kind: "epub",
          spine_index: 1,
          href: "OEBPS/ch2.xhtml",
          target: { cfi: "epubcfi(/6/4[ch2]!/4/2,/1:0,/1:12)" },
        },
        progression: 0.48,
        quote: "Notable quote from chapter two",
        appearance: { style: "wavy_underline", color: "#5896D2" },
      },
      createCommandId()
    )

    const toc: readonly ReaderTocNode[] = [
      {
        parent: null,
        depth: 0,
        subtree_end: 1,
        title: "Chapter Two",
        locator: {
          kind: "epub",
          spine_index: 1,
          href: "OEBPS/ch2.xhtml",
          target: { kind: "start" },
        },
        unit_index: 1,
        unit_offset: 0,
        start_progression: 0.3,
        flags: 0,
      },
    ]
    const navigation: BookNavigationData = {
      toc,
      linear_units: [],
      total_weight: 100,
    }

    const onSelectBookmark = vi.fn()
    const onSelectHighlight = vi.fn()

    render(
      <ReaderNavigationPanel
        bookId="nav-book-1"
        toc={toc}
        navigation={navigation}
        activeTocIndex={0}
        onSelectTocNode={vi.fn()}
        onSelectBookmark={onSelectBookmark}
        onSelectHighlight={onSelectHighlight}
      />
    )

    // Bottom switcher uses nav + aria-pressed buttons (never role="tablist")
    const switcher = screen.getByTestId("reader-nav-bottom-switcher")
    expect(within(switcher).queryByRole("tablist")).not.toBeInTheDocument()
    expect(screen.getByText("Chapter Two")).toBeInTheDocument()

    // Switch to Bookmarks
    fireEvent.click(within(switcher).getByRole("button", { name: /Bookmarks|书签/i }))
    await screen.findByTestId("reader-bookmarks-list")
    const jumpBmBtn = await screen.findByRole("button", { name: /Chapter Two/i })
    fireEvent.click(jumpBmBtn)
    expect(onSelectBookmark).toHaveBeenCalledWith(
      expect.objectContaining({ id: bookmarkId })
    )

    // Edit bookmark label inline
    fireEvent.click(
      screen.getByRole("button", { name: /Edit bookmark label|编辑书签名称/i })
    )
    const labelInput = screen.getByRole("textbox", {
      name: /Edit bookmark label|编辑书签名称/i,
    })
    fireEvent.change(labelInput, { target: { value: "Key Turning Point" } })
    fireEvent.click(screen.getByRole("button", { name: /Save|保存/i }))
    expect(await screen.findByText("Key Turning Point")).toBeInTheDocument()

    // Clear bookmark label via whitespace -> invokes bookBookmarkLabelClear and restores chapter title fallback
    fireEvent.click(
      screen.getByRole("button", { name: /Edit bookmark label|编辑书签名称/i })
    )
    const clearInput = screen.getByRole("textbox", {
      name: /Edit bookmark label|编辑书签名称/i,
    })
    fireEvent.change(clearInput, { target: { value: "   " } })
    fireEvent.click(screen.getByRole("button", { name: /Save|保存/i }))
    await waitFor(() => {
      expect(clearLabelSpy).toHaveBeenCalledWith(
        "nav-book-1",
        bookmarkId,
        expect.stringMatching(UUID_V7_REGEX)
      )
      expect(screen.queryByText("Key Turning Point")).not.toBeInTheDocument()
      expect(screen.getByRole("button", { name: /Chapter Two/i })).toBeInTheDocument()
    })

    // Switch to Highlights, jump, then delete
    fireEvent.click(within(switcher).getByRole("button", { name: /Highlights|高亮/i }))
    const hlBtn = await screen.findByRole("button", {
      name: /Notable quote from chapter two/i,
    })
    fireEvent.click(hlBtn)
    expect(onSelectHighlight).toHaveBeenCalledWith(
      expect.objectContaining({ id: highlightId })
    )

    fireEvent.click(screen.getByRole("button", { name: /Delete highlight|删除划线/i }))
    await waitFor(() => {
      expect(
        screen.queryByText("Notable quote from chapter two")
      ).not.toBeInTheDocument()
    })

    // Delete bookmark as well
    fireEvent.click(within(switcher).getByRole("button", { name: /Bookmarks|书签/i }))
    fireEvent.click(
      await screen.findByRole("button", { name: /Delete bookmark|删除书签/i })
    )
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: /Delete bookmark|删除书签/i })
      ).not.toBeInTheDocument()
    })
  })

  it("renders mobile secondary toolbar bookmark toggle and desktop tab-strip bookmark toggle", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const openedMobile: OpenDocumentParams[] = []
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        openedMobile.push(params)
        const inst: ReaderDocumentInstance = {
          format: "EPUB",
          capabilities: BASE_CAPS,
          metadata: {
            title: params.fallbackTitle,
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
        return inst
      }
    )

    const reloc: RelocationSnapshot = {
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:0)" },
      },
      fraction: 0.15,
      unitOffset: 0.15,
      sectionIndex: 0,
      sectionTotal: 2,
      activeTocIndex: null,
      pageStats: null,
    }

    const { unmount } = renderWithProviders(<MobileReaderOverlay />)
    const mobileBook = makeBook({ id: "mob-bm-1", title: "Mobile BM", book_type: "EPUB" })
    act(() => {
      mobileReaderStore.openBook(mobileBook)
    })

    await waitFor(() => {
      expect(openedMobile).toHaveLength(1)
    })

    act(() => {
      openedMobile[0]!.events.onRelocate(reloc)
      openedMobile[0]!.events.onViewportTap(0.5, 0.5)
    })

    const mobileToolbar = await screen.findByTestId("mobile-reader-toolbar")
    const addBtn = within(mobileToolbar).getByRole("button", {
      name: /Add bookmark|添加书签/i,
    })
    expect(addBtn).toHaveAttribute("aria-pressed", "false")

    fireEvent.click(addBtn)
    const removeBtn = await within(mobileToolbar).findByRole("button", {
      name: /Remove bookmark|移除书签/i,
    })
    expect(removeBtn).toHaveAttribute("aria-pressed", "true")
    const mobileBookmarkSvg = removeBtn.querySelector("svg")
    expect(mobileBookmarkSvg).toHaveClass("fill-current")
    expect(mobileBookmarkSvg).not.toHaveClass("text-primary")

    fireEvent.click(removeBtn)
    await waitFor(() => {
      expect(
        within(mobileToolbar).getByRole("button", {
          name: /Add bookmark|添加书签/i,
        })
      ).toHaveAttribute("aria-pressed", "false")
    })

    // Jumping from Mobile TOC / Bookmarks / Highlights closes sheet and hides mobile chrome
    await bridge.bookBookmarkAdd(
      {
        id: createCommandId(),
        bookId: "mob-bm-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:2)" },
        },
        progression: 0.2,
        label: "Mobile Bookmark",
      },
      createCommandId()
    )
    await bridge.bookHighlightAdd(
      {
        id: createCommandId(),
        bookId: "mob-bm-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:8)" },
        },
        progression: 0.3,
        quote: "Mobile highlight quote",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )

    fireEvent.click(screen.getByRole("button", { name: /Contents|目录/i }))
    const switcher = await screen.findByTestId("reader-nav-bottom-switcher")
    fireEvent.click(
      within(switcher).getByRole("button", { name: /Highlights|高亮/i })
    )
    fireEvent.click(await screen.findByText("Mobile highlight quote"))
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      expect(
        screen.queryByTestId("mobile-reader-toolbar")
      ).not.toBeInTheDocument()
    })

    // Re-open chrome and jump from Bookmarks -> also auto-hides chrome
    act(() => {
      openedMobile[0]!.events.onViewportTap(0.5, 0.5)
    })
    fireEvent.click(await screen.findByRole("button", { name: /Contents|目录/i }))
    const switcher2 = await screen.findByTestId("reader-nav-bottom-switcher")
    fireEvent.click(
      within(switcher2).getByRole("button", { name: /Bookmarks|书签/i })
    )
    fireEvent.click(await screen.findByText("Mobile Bookmark"))
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      expect(
        screen.queryByTestId("mobile-reader-toolbar")
      ).not.toBeInTheDocument()
    })
    unmount()

    // DesktopReaderChrome places Bookmark toggle in top bar right controls without text-primary gray tint
    const win = await bridge.readerOpenBook({
      bookId: "desk-bm-1",
      bookHash: "c".repeat(64),
      title: "Desktop BM",
      format: "EPUB",
      newWindow: true,
    })
    const openedDesktop: OpenDocumentParams[] = []
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        openedDesktop.push(params)
        return {
          format: "EPUB",
          capabilities: BASE_CAPS,
          metadata: {
            title: params.fallbackTitle,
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
    )

    render(
      <StrictMode>
        <DesktopReaderChrome windowId={win.windowId} />
      </StrictMode>
    )
    await waitFor(() => {
      expect(openedDesktop.length).toBeGreaterThanOrEqual(1)
    })
    const deskAddBtn = await screen.findByRole("button", {
      name: /Add bookmark|添加书签/i,
    })
    act(() => {
      openedDesktop[openedDesktop.length - 1]!.events.onRelocate(reloc)
    })
    await waitFor(() => {
      expect(deskAddBtn).not.toBeDisabled()
    })
    fireEvent.click(deskAddBtn)
    const deskRemoveBtn = await screen.findByRole("button", {
      name: /Remove bookmark|移除书签/i,
    })
    const deskSvg = deskRemoveBtn.querySelector("svg")
    expect(deskSvg).toHaveClass("fill-current")
    expect(deskSvg).not.toHaveClass("text-primary")
  })

  it("keeps unified SelectionToolbar open on tapped highlight across no-op touch snap relocates and centers ContinuousScrollRenderer highlight jumps", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const hlId = "00000000-0000-4000-8000-000000000301"
    await bridge.bookHighlightAdd(
      {
        id: hlId,
        bookId: "noop-reloc-book",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:5)" },
        },
        progression: 0.2,
        quote: "Persistent popover text",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )

    let capturedEvents!: OpenDocumentParams["events"]
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        capturedEvents = params.events
        return {
          format: "EPUB",
          capabilities: BASE_CAPS,
          metadata: {
            title: params.fallbackTitle,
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
    )

    const baseProfile = getDefaultReaderProfile(false)
    const compiled = compileReaderStyle(
      baseProfile,
      [],
      "shiro-font://localhost/font/",
      false,
      800
    )

    const { unmount } = render(
      <ReaderViewport
        tabId="tab-noop"
        bookId="noop-reloc-book"
        bookHash={"d".repeat(64)}
        format="EPUB"
        title="Noop Test"
        compiledStyle={compiled}
      />
    )

    await waitFor(() => {
      expect(capturedEvents).toBeDefined()
      expect(
        bookAnnotationStore.getSnapshot("noop-reloc-book").highlights
      ).toHaveLength(1)
    })

    const snap1: RelocationSnapshot = {
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:0)" },
      },
      fraction: 0.2,
      unitOffset: 0.2,
      sectionIndex: 0,
      sectionTotal: 2,
      activeTocIndex: 0,
      pageStats: { current: 2, total: 5 },
    }
    act(() => {
      capturedEvents.onRelocate(snap1)
      capturedEvents.onHighlightTap?.({
        highlightId: hlId,
        sectionIndex: 0,
        anchor: {
          preferredPlacement: "top",
          anchorX: 200,
          topY: 180,
          bottomY: 210,
        },
      })
    })
    expect(
      await screen.findByTestId("selection-toolbar")
    ).toBeInTheDocument()
    expect(
      screen.getByTestId("selection-toolbar-highlight-panel")
    ).toBeInTheDocument()
    const tappedRemoveBtn = screen.getByRole("button", {
      name: /^(Remove highlight|取消高亮)$/i,
    })
    expect(tappedRemoveBtn).toHaveAttribute("aria-pressed", "true")
    expect(tappedRemoveBtn).toHaveClass("text-destructive")
    expect(tappedRemoveBtn.querySelector("svg")).toHaveClass("lucide-trash")

    // No-op snap relocate on touch release must keep SelectionToolbar open
    act(() => {
      capturedEvents.onRelocate({ ...snap1 })
    })
    expect(screen.getByTestId("selection-toolbar")).toBeInTheDocument()

    // Real page turn dismisses SelectionToolbar
    act(() => {
      capturedEvents.onRelocate({
        ...snap1,
        fraction: 0.45,
        pageStats: { current: 3, total: 5 },
      })
    })
    await waitFor(() => {
      expect(
        screen.queryByTestId("selection-toolbar")
      ).not.toBeInTheDocument()
    })
    unmount()

    // ContinuousScrollRenderer centers highlight vertically when align: "center" is passed
    const scrollContainer = document.createElement("div")
    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p id="p-target">Center target paragraph</p></body></html>`,
      "application/xhtml+xml"
    )
    Object.defineProperty(doc.documentElement, "scrollHeight", {
      value: 2000,
      configurable: true,
    })
    Object.defineProperty(doc.body, "scrollHeight", {
      value: 2000,
      configurable: true,
    })

    const renderer = new ContinuousScrollRenderer({
      container: scrollContainer,
      book: {
        metadata: { language: "en" },
        sections: [{ id: "ch0.xhtml", size: 100, linear: null }],
      } as never,
      initialStyle: compileReaderStyle(
        {
          ...baseProfile,
          layout: { ...baseProfile.layout, pageMarginBlockPx: 20 },
          behavior: {
            ...baseProfile.behavior,
            flow: "scrolled",
            seamlessScroll: true,
          },
        },
        [],
        "shiro-font://localhost/font/",
        false,
        800
      ),
      loadSectionSrc: async () => "blob:ch0",
      mountIframeDoc: async () => doc,
      onSectionLoad: () => {},
      onSectionUnmount: () => {},
      onRelocate: () => {},
      onExternalLink: () => {},
      onInternalLink: () => {},
    })

    const scroller = scrollContainer.firstElementChild as HTMLDivElement
    Object.defineProperty(scroller, "clientHeight", {
      value: 600,
      configurable: true,
    })
    Object.defineProperty(scroller, "scrollHeight", {
      value: 2024,
      configurable: true,
    })

    const targetEl = doc.getElementById("p-target")!
    targetEl.getClientRects = () =>
      [makeRect(20, 900, 300, 40)] as unknown as DOMRectList

    await renderer.goTo({
      index: 0,
      anchor: (d) => d.getElementById("p-target"),
      align: "center",
    })
    // verticalPaddingPx(12) + center(920) - viewport(600)/2 = 632
    expect(scroller.scrollTop).toBe(632)
    renderer.destroy()
  })

  it("remembers manual color per style across selections and edits/deletes/dismisses tapped initialHighlight without mutating tab color memory", async () => {
    const bridge = createMockReaderBridge()
    const createSpy = vi.spyOn(bridge, "bookHighlightAdd")
    const changeSpy = vi.spyOn(bridge, "bookHighlightRestyle")
    const deleteSpy = vi.spyOn(bridge, "bookHighlightRemove")
    setReaderBridgeForTest(bridge)

    const clearSpy = vi.fn()
    const makeSelection = (suffix: string): SelectionContext => ({
      tabId: "tab-mem-1",
      bookId: "book-mem-1",
      bookHash: "9".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: `epubcfi(/6/2[ch1]!/4/${suffix},/1:0,/1:8)` },
      },
      progression: 0.2,
      text: `Quote ${suffix}`,
      anchor: {
        preferredPlacement: "top",
        anchorX: 280,
        topY: 190,
        bottomY: 220,
      },
      clearSelection: clearSpy,
    })

    const { rerender } = render(
      <SelectionToolbar selection={makeSelection("2")} capabilities={BASE_CAPS} />
    )

    // First selection: customize highlight -> Green, underline -> Black, strikethrough -> Red
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(1)
    })

    const colorRow1 = screen.getByTestId("selection-toolbar-color-row")
    const styleRow1 = screen.getByTestId("selection-toolbar-style-row")
    fireEvent.click(
      within(colorRow1).getByRole("button", { name: /Bamboo Green|若竹绿/i })
    )
    fireEvent.click(
      within(styleRow1).getByRole("button", { name: /^(Underline|下划线)$/i })
    )
    fireEvent.click(
      within(colorRow1).getByRole("button", { name: /Sumi Black|墨黑/i })
    )
    fireEvent.click(
      within(styleRow1).getByRole("button", {
        name: /^(Strikethrough|删除线)$/i,
      })
    )
    fireEvent.click(
      within(colorRow1).getByRole("button", { name: /Coral Red|珊瑚红/i })
    )

    await waitFor(() => {
      expect(
        bookAnnotationStore.getSnapshot("book-mem-1").highlights[0]?.appearance
      ).toEqual({
        style: "strikethrough",
        color: `${HIGHLIGHT_COLOR_RED}FF`,
      })
    })

    // Switching back to highlight restores remembered Green; wavy stays default Blue
    fireEvent.click(
      within(styleRow1).getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-mem-1",
        expect.any(String),
        {
          style: "highlight",
          color: HIGHLIGHT_COLOR_GREEN,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    fireEvent.click(
      within(styleRow1).getByRole("button", {
        name: /^(Wavy underline|波浪线)$/i,
      })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-mem-1",
        expect.any(String),
        {
          style: "wavy_underline",
          color: HIGHLIGHT_COLOR_BLUE,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    // Second selection in same tab starts with highlight's remembered Green, and switching to underline uses remembered Black
    rerender(
      <SelectionToolbar selection={makeSelection("4")} capabilities={BASE_CAPS} />
    )
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(createSpy).toHaveBeenLastCalledWith(
        expect.objectContaining({
          quote: "Quote 4",
          appearance: {
            style: "highlight",
            color: HIGHLIGHT_COLOR_GREEN,
          },
        }),
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    fireEvent.click(
      within(screen.getByTestId("selection-toolbar-style-row")).getByRole(
        "button",
        { name: /^(Underline|下划线)$/i }
      )
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-mem-1",
        expect.any(String),
        {
          style: "underline",
          color: HIGHLIGHT_COLOR_BLACK,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    // Tapping an existing highlight (Blue underline) displays Blue without overwriting underline memory (Black),
    // supports restyling & deleting via toggle, and dismisses via Escape
    const existingBlueUnderline = await bookAnnotationStore.addHighlight(
      {
        id: createCommandId(),
        bookId: "book-mem-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: "epubcfi(/6/2[ch1]!/4/6,/1:0,/1:8)" },
        },
        progression: 0.35,
        quote: "Existing blue underline",
        appearance: {
          style: "underline",
          color: HIGHLIGHT_COLOR_BLUE,
        },
      },
      bridge
    )
    const changeCallsBeforeTap = changeSpy.mock.calls.length
    rerender(
      <SelectionToolbar
        selection={makeSelection("6")}
        initialHighlight={existingBlueUnderline}
        capabilities={BASE_CAPS}
      />
    )
    const tappedRemoveHighlightBtn = screen.getByRole("button", {
      name: /^(Remove highlight|取消高亮)$/i,
    })
    expect(tappedRemoveHighlightBtn).toHaveClass("text-destructive")
    expect(tappedRemoveHighlightBtn.querySelector("svg")).toHaveClass(
      "lucide-trash"
    )
    const tapColorRow = screen.getByTestId("selection-toolbar-color-row")
    const tapStyleRow = screen.getByTestId("selection-toolbar-style-row")
    expect(within(tapColorRow).getAllByRole("button")[2]).toHaveAttribute(
      "aria-pressed",
      "true"
    )
    fireEvent.click(
      within(tapStyleRow).getByRole("button", { name: /^(Underline|下划线)$/i })
    )
    expect(changeSpy).toHaveBeenCalledTimes(changeCallsBeforeTap)
    expect(highlightColorMemory.resolveColor("tab-mem-1", "underline")).toBe(
      HIGHLIGHT_COLOR_BLACK
    )

    // Restyle tapped highlight -> strikethrough uses its remembered Red
    fireEvent.click(
      within(tapStyleRow).getByRole("button", {
        name: /^(Strikethrough|删除线)$/i,
      })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "book-mem-1",
        existingBlueUnderline.id,
        {
          style: "strikethrough",
          color: HIGHLIGHT_COLOR_RED,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    // Toggle off deletes existing highlight and collapses panel
    fireEvent.click(
      screen.getByRole("button", { name: /^(Remove highlight|取消高亮)$/i })
    )
    await waitFor(() => {
      expect(deleteSpy).toHaveBeenCalledWith(
        "book-mem-1",
        existingBlueUnderline.id,
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
    const restoredHighlightBtn = screen.getByRole("button", {
      name: /^(Highlight|高亮)$/i,
    })
    expect(restoredHighlightBtn).not.toHaveClass("text-destructive")
    const restoredHighlightSvg = restoredHighlightBtn.querySelector("svg")
    expect(restoredHighlightSvg).toHaveAttribute("viewBox", "0 0 20 20")
    expect(restoredHighlightSvg).not.toHaveClass("lucide-trash")

    // Escape dismisses toolbar via clearSelection
    fireEvent.keyDown(document, { key: "Escape" })
    expect(clearSpy).toHaveBeenCalledTimes(1)
  })

  it("isolates style color memory per tab and resets it when closing a book tab or exiting the reader on desktop and mobile", async () => {
    const bridge = createMockReaderBridge()
    const createSpy = vi.spyOn(bridge, "bookHighlightAdd")
    setReaderBridgeForTest(bridge)

    // 1. Per-tab isolation in SelectionToolbar
    const makeTabSelection = (tabId: string, bookId: string): SelectionContext => ({
      tabId,
      bookId,
      bookHash: `hash-${bookId}`,
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:6)" },
      },
      progression: 0.1,
      text: `Selection in ${tabId}`,
      anchor: {
        preferredPlacement: "top",
        anchorX: 220,
        topY: 160,
        bottomY: 190,
      },
      clearSelection: vi.fn(),
    })

    const { rerender, unmount } = render(
      <SelectionToolbar
        selection={makeTabSelection("tab-iso-a", "book-iso-a")}
        capabilities={BASE_CAPS}
      />
    )
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(1)
    })
    fireEvent.click(
      within(screen.getByTestId("selection-toolbar-color-row")).getByRole(
        "button",
        { name: /Coral Red|珊瑚红/i }
      )
    )
    expect(highlightColorMemory.resolveColor("tab-iso-a", "highlight")).toBe(
      HIGHLIGHT_COLOR_RED
    )

    rerender(
      <SelectionToolbar
        selection={makeTabSelection("tab-iso-b", "book-iso-b")}
        capabilities={BASE_CAPS}
      />
    )
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(createSpy).toHaveBeenLastCalledWith(
        expect.objectContaining({
          bookId: "book-iso-b",
          appearance: {
            style: "highlight",
            color: DEFAULT_HIGHLIGHT_COLOR,
          },
        }),
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    unmount()

    // 2. Desktop tab close & window close reset only closed tabs
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => ({
        format: "EPUB",
        capabilities: BASE_CAPS,
        metadata: {
          title: params.fallbackTitle,
          author: null,
          language: "en",
          direction: "ltr",
          isFixedLayout: false,
        },
        navigation: { toc: [], linear_units: [], total_weight: 100 },
        applyStyle: vi.fn(),
        setViewState: vi.fn(),
        goLeft: vi.fn().mockResolvedValue(undefined),
        goRight: vi.fn().mockResolvedValue(undefined),
        goPrev: vi.fn().mockResolvedValue(undefined),
        goNext: vi.fn().mockResolvedValue(undefined),
        goToLocator: vi.fn().mockResolvedValue(undefined),
        goToFraction: vi.fn().mockResolvedValue(undefined),
        clearSelection: vi.fn(),
        destroy: vi.fn().mockResolvedValue(undefined),
      })
    )

    await bridge.readerOpenBook({
      bookId: "desk-mem-1",
      bookHash: "1".repeat(64),
      title: "Desk Book 1",
      format: "EPUB",
      newWindow: true,
    })
    const win = await bridge.readerOpenBook({
      bookId: "desk-mem-2",
      bookHash: "2".repeat(64),
      title: "Desk Book 2",
      format: "EPUB",
      newWindow: false,
    })
    const deskTab1Id = win.tabs[0]!.tabId
    const deskTab2Id = win.tabs[1]!.tabId

    highlightColorMemory.rememberColor(
      deskTab1Id,
      "highlight",
      HIGHLIGHT_COLOR_GREEN
    )
    highlightColorMemory.rememberColor(
      deskTab2Id,
      "underline",
      HIGHLIGHT_COLOR_BLUE
    )

    const desk = render(
      <StrictMode>
        <DesktopReaderChrome windowId={win.windowId} />
      </StrictMode>
    )
    const tab1CloseBtn = await screen.findByRole("button", {
      name: /: Desk Book 1$/i,
    })
    fireEvent.click(tab1CloseBtn)

    await waitFor(() => {
      expect(highlightColorMemory.getSnapshot(deskTab1Id)).toEqual(
        DEFAULT_HIGHLIGHT_STYLE_COLORS
      )
    })
    expect(highlightColorMemory.resolveColor(deskTab2Id, "underline")).toBe(
      HIGHLIGHT_COLOR_BLUE
    )

    const closeWinBtn = await screen.findByRole("button", {
      name: /Close window|关闭窗口/i,
    })
    fireEvent.click(closeWinBtn)
    await waitFor(() => {
      expect(highlightColorMemory.getSnapshot(deskTab2Id)).toEqual(
        DEFAULT_HIGHLIGHT_STYLE_COLORS
      )
    })
    desk.unmount()

    // 3. Mobile tab close & overlay exit reset
    const mobBook1 = makeBook({
      id: "mob-mem-1",
      title: "Mobile Book 1",
      book_type: "EPUB",
    })
    const mobBook2 = makeBook({
      id: "mob-mem-2",
      title: "Mobile Book 2",
      book_type: "EPUB",
    })
    expect(mobileReaderStore.openBook(mobBook1)).toBe(true)
    expect(mobileReaderStore.openBook(mobBook2)).toBe(true)
    const mobTabs = mobileReaderStore.getSnapshot().tabs
    const mobTab1Id = mobTabs[0]!.tabId
    const mobTab2Id = mobTabs[1]!.tabId

    highlightColorMemory.rememberColor(
      mobTab1Id,
      "highlight",
      HIGHLIGHT_COLOR_RED
    )
    highlightColorMemory.rememberColor(
      mobTab2Id,
      "strikethrough",
      HIGHLIGHT_COLOR_GREEN
    )

    mobileReaderStore.closeTab(mobTab1Id)
    expect(highlightColorMemory.getSnapshot(mobTab1Id)).toEqual(
      DEFAULT_HIGHLIGHT_STYLE_COLORS
    )
    expect(highlightColorMemory.resolveColor(mobTab2Id, "strikethrough")).toBe(
      HIGHLIGHT_COLOR_GREEN
    )

    // Exiting reader overlay to bookshelf clears all remaining tab memories
    mobileReaderStore.closeOverlay()
    expect(highlightColorMemory.getSnapshot(mobTab2Id)).toEqual(
      DEFAULT_HIGHLIGHT_STYLE_COLORS
    )
  })

  it("places color/style panel above actions on top placement and preserves action button coordinates across expand/collapse and edge clamping", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const origGetRect = HTMLElement.prototype.getBoundingClientRect
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
      function (this: HTMLElement) {
        if (this.dataset.testid === "selection-toolbar") {
          const expanded =
            this.querySelector(
              '[data-testid="selection-toolbar-highlight-panel"]'
            ) !== null
          return makeRect(0, 0, expanded ? 296 : 84, expanded ? 82 : 42)
        }
        if (this.parentElement?.dataset.testid === "selection-toolbar-actions") {
          return makeRect(0, 0, 82, 40)
        }
        return origGetRect.call(this)
      }
    )

    const clientWidthDesc = Object.getOwnPropertyDescriptor(
      Element.prototype,
      "clientWidth"
    )
    vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(
      function (this: Element) {
        if (
          this instanceof HTMLElement &&
          this.dataset.testid === "selection-toolbar"
        ) {
          const expanded =
            this.querySelector(
              '[data-testid="selection-toolbar-highlight-panel"]'
            ) !== null
          return expanded ? 294 : 82
        }
        return clientWidthDesc?.get ? clientWidthDesc.get.call(this) : 0
      }
    )

    const makeSel = (
      id: string,
      anchor: SelectionContext["anchor"]
    ): SelectionContext => ({
      tabId: "tab-layout-1",
      bookId: "book-layout-1",
      bookHash: "7".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: `epubcfi(/6/2[ch1]!/4/${id},/1:0,/1:8)` },
      },
      progression: 0.2,
      text: `Layout quote ${id}`,
      anchor,
      clearSelection: vi.fn(),
    })

    // 1. Centered top placement: panel renders above actions (border-b), action button X & Y stay identical
    const { rerender } = render(
      <SelectionToolbar
        selection={makeSel("1", {
          preferredPlacement: "top",
          anchorX: 400,
          topY: 200,
          bottomY: 230,
        })}
        viewportBounds={{ left: 0, top: 0, width: 1000, height: 800 }}
        capabilities={BASE_CAPS}
      />
    )

    const toolbar = screen.getByTestId("selection-toolbar")
    expect(toolbar).toHaveAttribute("data-placement", "top")
    expect(toolbar.style.top).toBe("158px")
    expect(toolbar.style.left).toBe("358px")

    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    const panelTop = await screen.findByTestId(
      "selection-toolbar-highlight-panel"
    )
    const actionsTop = screen.getByTestId("selection-toolbar-actions")
    expect(
      panelTop.compareDocumentPosition(actionsTop) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy()
    expect(panelTop).toHaveClass("border-b")
    expect(toolbar.style.top).toBe("118px")
    expect(toolbar.style.left).toBe("252px")
    expect((actionsTop.firstElementChild as HTMLElement).style.marginLeft).toBe(
      "106px"
    )

    // 2. Near left edge on mobile viewport: expanded toolbar clamps to 12px while action row shifts +6px to stay at 19px
    rerender(
      <SelectionToolbar
        selection={makeSel("2", {
          preferredPlacement: "top",
          anchorX: 60,
          topY: 200,
          bottomY: 230,
        })}
        viewportBounds={{ left: 0, top: 0, width: 390, height: 800 }}
        capabilities={BASE_CAPS}
      />
    )
    expect(toolbar.style.left).toBe("18px")
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await screen.findByTestId("selection-toolbar-highlight-panel")
    expect(toolbar.style.left).toBe("12px")
    expect(
      (
        screen.getByTestId("selection-toolbar-actions")
          .firstElementChild as HTMLElement
      ).style.marginLeft
    ).toBe("6px")

    // 3. Near right edge on mobile viewport: expanded toolbar clamps to 82px while action row shifts +206px to stay at 289px;
    //    re-clicking Highlight cancels highlight and restores compact 158px / 288px
    rerender(
      <SelectionToolbar
        selection={makeSel("3", {
          preferredPlacement: "top",
          anchorX: 330,
          topY: 200,
          bottomY: 230,
        })}
        viewportBounds={{ left: 0, top: 0, width: 390, height: 800 }}
        capabilities={BASE_CAPS}
      />
    )
    expect(toolbar.style.top).toBe("158px")
    expect(toolbar.style.left).toBe("288px")
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await screen.findByTestId("selection-toolbar-highlight-panel")
    expect(toolbar.style.top).toBe("118px")
    expect(toolbar.style.left).toBe("82px")
    expect(
      (
        screen.getByTestId("selection-toolbar-actions")
          .firstElementChild as HTMLElement
      ).style.marginLeft
    ).toBe("206px")

    fireEvent.click(
      screen.getByRole("button", { name: /^(Remove highlight|取消高亮)$/i })
    )
    await waitFor(() => {
      expect(
        screen.queryByTestId("selection-toolbar-highlight-panel")
      ).not.toBeInTheDocument()
    })
    expect(toolbar.style.top).toBe("158px")
    expect(toolbar.style.left).toBe("288px")

    // 4. Bottom placement: panel renders below actions (border-t) and top remains anchored at anchor.bottomY
    rerender(
      <SelectionToolbar
        selection={makeSel("4", {
          preferredPlacement: "bottom",
          anchorX: 400,
          topY: 40,
          bottomY: 80,
        })}
        viewportBounds={{ left: 0, top: 0, width: 1000, height: 800 }}
        capabilities={BASE_CAPS}
      />
    )
    expect(toolbar).toHaveAttribute("data-placement", "bottom")
    expect(toolbar.style.top).toBe("80px")
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    const panelBottom = await screen.findByTestId(
      "selection-toolbar-highlight-panel"
    )
    const actionsBottom = screen.getByTestId("selection-toolbar-actions")
    expect(actionsBottom.compareDocumentPosition(panelBottom) &
        Node.DOCUMENT_POSITION_FOLLOWING
    ).toBeTruthy()
    expect(panelBottom).toHaveClass("border-t")
    expect(toolbar.style.top).toBe("80px")
  })

  it("renders SelectionToolbar hover titles in Chinese and updates them live when switching from English to Chinese", async () => {
    const selection: SelectionContext = {
      tabId: "tab-i18n-1",
      bookId: "book-i18n-1",
      bookHash: "8".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:6)" },
      },
      progression: 0.3,
      text: "Localized tooltip text",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 224,
      },
      clearSelection: vi.fn(),
    }

    setAppLocaleOverride("en")
    render(<SelectionToolbar selection={selection} capabilities={BASE_CAPS} />)

    expect(screen.getByRole("button", { name: "Copy" })).toHaveAttribute(
      "title",
      "Copy (Ctrl+C)"
    )
    expect(screen.getByRole("button", { name: "Highlight" })).toHaveAttribute(
      "title",
      "Highlight"
    )

    act(() => {
      setAppLocaleOverride("zh")
    })

    expect(screen.getByRole("button", { name: "复制" })).toHaveAttribute(
      "title",
      "复制 (Ctrl+C)"
    )
    const highlightBtn = screen.getByRole("button", { name: "高亮" })
    expect(highlightBtn).toHaveAttribute("title", "高亮")

    fireEvent.click(highlightBtn)
    const expandedPanel = await screen.findByTestId(
      "selection-toolbar-highlight-panel"
    )
    expect(screen.getByRole("button", { name: "取消高亮" })).toHaveAttribute(
      "title",
      "取消高亮"
    )

    const swatchTitles = within(
      within(expandedPanel).getByTestId("selection-toolbar-color-row")
    )
      .getAllByRole("button")
      .map((btn) => btn.getAttribute("title"))
    expect(swatchTitles).toEqual([
      "山吹黄",
      "珊瑚红",
      "露草蓝",
      "若竹绿",
      "墨黑",
    ])

    const styleTitles = within(
      within(expandedPanel).getByTestId("selection-toolbar-style-row")
    )
      .getAllByRole("button")
      .map((btn) => btn.getAttribute("title"))
    expect(styleTitles).toEqual(["高亮", "下划线", "波浪线", "删除线"])
  })

  it("recovers idempotently from annotation conflicts (2355, 2353, 2354, 2408, 2407) and preserves snapshot on backend failures", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const bookId = "book-conflict-1"
    const reloc: RelocationSnapshot = {
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:0)" },
      },
      fraction: 0.25,
      unitOffset: 0.25,
      sectionIndex: 0,
      sectionTotal: 2,
      activeTocIndex: null,
      pageStats: null,
    }

    // 1. Server already has the bookmark while client store is still empty -> 2355 ALREADY_EXISTS syncs & returns server bookmark
    const serverBookmarkId = "00000000-0000-4000-8000-000000000401"
    await bridge.bookBookmarkAdd(
      {
        id: serverBookmarkId,
        bookId,
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:0)" },
        },
        progression: 0.25,
        label: "Synced From Server",
      },
      createCommandId()
    )
    expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toHaveLength(0)

    vi.spyOn(bridge, "bookBookmarkAdd").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: BOOKMARK_ERROR_CODES.ALREADY_EXISTS,
          key: "library.bookmark.already_exists",
        })
      )
    )
    const recovered = await bookAnnotationStore.toggleBookmark(
      bookId,
      reloc,
      bridge
    )
    expect(recovered?.id).toBe(serverBookmarkId)
    expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toEqual([
      expect.objectContaining({
        id: serverBookmarkId,
        label: "Synced From Server",
      }),
    ])

    // 2. 2353 LABEL_UNCHANGED returns existing bookmark without mutating snapshot
    vi.spyOn(bridge, "bookBookmarkLabelChange").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: BOOKMARK_ERROR_CODES.LABEL_UNCHANGED,
          key: "library.bookmark.label_unchanged",
        })
      )
    )
    const unchangedBm = await bookAnnotationStore.updateBookmarkLabel(
      bookId,
      serverBookmarkId,
      "Synced From Server",
      bridge
    )
    expect(unchangedBm?.id).toBe(serverBookmarkId)

    // 3. removeBookmark: 9002 failure rethrows and keeps bookmark; 2354 NOT_FOUND evicts locally without throwing
    vi.spyOn(bridge, "bookBookmarkRemove").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: 9002,
          key: "common.internal_server_error",
        })
      )
    )
    await expect(
      bookAnnotationStore.removeBookmark(bookId, serverBookmarkId, bridge)
    ).rejects.toThrow()
    expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toHaveLength(1)

    vi.spyOn(bridge, "bookBookmarkRemove").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: BOOKMARK_ERROR_CODES.NOT_FOUND,
          key: "library.bookmark.not_found",
        })
      )
    )
    await expect(
      bookAnnotationStore.removeBookmark(bookId, serverBookmarkId, bridge)
    ).resolves.toBeUndefined()
    expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toHaveLength(0)

    // 4. toggleBookmark add failure (9002) rethrows without leaving ghost bookmark
    vi.spyOn(bridge, "bookBookmarkAdd").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: 9002,
          key: "common.internal_server_error",
        })
      )
    )
    await expect(
      bookAnnotationStore.toggleBookmark(bookId, reloc, bridge)
    ).rejects.toThrow()
    expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toHaveLength(0)

    // 5. Highlight restyle & remove: 2407 APPEARANCE_UNCHANGED is idempotent, 9002 rolls back / preserves state, 2408 NOT_FOUND evicts locally
    const hl = await bookAnnotationStore.addHighlight(
      {
        id: createCommandId(),
        bookId,
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:8)" },
        },
        progression: 0.3,
        quote: "Conflict test quote",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      bridge
    )

    vi.spyOn(bridge, "bookHighlightRestyle").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: HIGHLIGHT_ERROR_CODES.APPEARANCE_UNCHANGED,
          key: "library.highlight.appearance_unchanged",
        })
      )
    )
    const unchangedHl = await bookAnnotationStore.restyleHighlight(
      bookId,
      hl.id,
      { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      bridge
    )
    expect(unchangedHl?.id).toBe(hl.id)

    vi.spyOn(bridge, "bookHighlightRestyle").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: 9002,
          key: "common.internal_server_error",
        })
      )
    )
    await expect(
      bookAnnotationStore.restyleHighlight(
        bookId,
        hl.id,
        { style: "underline", color: HIGHLIGHT_COLOR_RED },
        bridge
      )
    ).rejects.toThrow()
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance
    ).toEqual(hl.appearance)

    vi.spyOn(bridge, "bookHighlightRemove").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: 9002,
          key: "common.internal_server_error",
        })
      )
    )
    await expect(
      bookAnnotationStore.removeHighlight(bookId, hl.id, bridge)
    ).rejects.toThrow()
    expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(1)

    vi.spyOn(bridge, "bookHighlightRemove").mockRejectedValueOnce(
      new CommandError(
        makeCommandErrorPayload({
          code: HIGHLIGHT_ERROR_CODES.NOT_FOUND,
          key: "library.highlight.not_found",
        })
      )
    )
    await expect(
      bookAnnotationStore.removeHighlight(bookId, hl.id, bridge)
    ).resolves.toBeUndefined()
    expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(0)
  })

  it("renders non-<p> blocks (<aside>/<li>) without dropping them and avoids double-opacity on middle <p><span> wrappers", () => {
    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
       <html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
         <body>
           <div id="wrap" class="calibre3">
             <p id="p1" class="calibre7"><span id="s1" class="calibre10">First paragraph text.</span></p>
             <p id="p2" class="calibre7"><span id="s2" class="calibre10">Middle paragraph text.</span></p>
             <aside epub:type="footnote" id="footnote-2-38">
               <ol class="duokan-footnote-content">
                 <li id="li1" class="duokan-footnote-item">Footnote explanation text.</li>
               </ol>
             </aside>
             <p id="p3" class="calibre7"><span id="s3" class="calibre10">Third paragraph<sup class="calibre13"><a epub:type="noteref" href="#footnote-2-38"> <img src="../images/image_000.png" alt="fn" /></a></sup> tail text.</span></p>
           </div>
         </body>
       </html>`,
      "application/xhtml+xml"
    )

    const s1Text = doc.getElementById("s1")!.firstChild as Text
    const s2Span = doc.getElementById("s2")!
    const s2Text = s2Span.firstChild as Text
    const liText = doc.getElementById("li1")!.firstChild as Text
    const s3Span = doc.getElementById("s3")!
    const s3LeadText = s3Span.firstChild as Text
    const s3TailText = s3Span.lastChild as Text

    const rectByNode = new Map<Node, DOMRect>([
      [s1Text, makeRect(40, 20, 200, 22)],
      [s2Text, makeRect(40, 60, 200, 22)],
      [liText, makeRect(40, 100, 200, 22)],
      [s3LeadText, makeRect(40, 140, 120, 22)],
      [s3TailText, makeRect(160, 140, 80, 22)],
    ])

    const origCreateRange = doc.createRange.bind(doc)
    doc.createRange = () => {
      const r = origCreateRange()
      r.getClientRects = () => {
        const out: DOMRect[] = []
        // Simulate browser CSSOM View duplicate rect when an element wrapper
        // like <span class="calibre10"> is fully contained inside the range.
        if (
          r.startContainer !== r.endContainer ||
          r.startContainer.nodeType === 1
        ) {
          for (const span of [
            doc.getElementById("s1"),
            s2Span,
            s3Span,
          ]) {
            if (span && r.intersectsNode(span)) {
              const firstText = span.firstChild
              const spanRect = firstText ? rectByNode.get(firstText) : undefined
              if (spanRect) {
                out.push(spanRect)
              }
            }
          }
        }
        for (const [node, rect] of rectByNode.entries()) {
          if (r.intersectsNode(node)) {
            const len = node.nodeValue?.length ?? 0
            const start = node === r.startContainer ? r.startOffset : 0
            const end = node === r.endContainer ? r.endOffset : len
            if (end > start) {
              out.push(rect)
            }
          }
        }
        return out as unknown as DOMRectList
      }
      r.getBoundingClientRect = () => makeRect(40, 20, 200, 142)
      return r
    }

    const selectionRange = doc.createRange()
    selectionRange.setStart(s1Text, 0)
    selectionRange.setEnd(s3TailText, s3TailText.nodeValue?.length ?? 0)
    const cfi = canonicalCfiResolver.rangeToCanonicalCfi(
      doc,
      "epubcfi(/6/2[ch1]!)",
      selectionRange
    )
    expect(cfi).not.toBeNull()

    const item: HighlightItem = {
      id: "hl-multiblock-1",
      book_id: "book-multiblock",
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "EPUB/xhtml/Chapter_1",
        target: { cfi: cfi! },
      },
      progression: 0.1,
      quote: "First ... tail text.",
      appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-01T00:00:00Z",
    }

    const overlayer = new Overlayer(doc)
    const registry = new SectionHighlightOverlayRegistry(canonicalCfiResolver)
    registry.mountSection(0, "EPUB/xhtml/Chapter_1", doc)
    registry.attachOverlayer(0, overlayer, false, [item])

    const svgGroups = Array.from(overlayer.element.children)
    expect(svgGroups).toHaveLength(1)
    const group = svgGroups[0]!
    expect(group).toHaveAttribute("fill", DEFAULT_HIGHLIGHT_COLOR)
    expect(group).toHaveAttribute("opacity", String(HIGHLIGHT_FILL_OPACITY))
    expect(group).not.toHaveAttribute("fill-opacity")

    const rects = Array.from(group.children)
    // Exactly 1 rect per block/line: p1 (y=20), p2 (y=60, deduplicated), aside/li (y=100), p3 (y=140, merged)
    expect(rects).toHaveLength(4)
    expect(rects.map((el) => Number(el.getAttribute("y")))).toEqual([
      19, 59, 99, 139,
    ])

    // Overlayer redraw() (e.g. triggered by foliate-paginator resize) preserves all 4 rects.
    overlayer.redraw()
    const redrawnGroup = overlayer.element.children[0]!
    expect(Array.from(redrawnGroup.children)).toHaveLength(4)

    // Hit-testing on the <aside><li> coordinates succeeds.
    const hit = registry.hitTest(0, { x: 100, y: 110 })
    expect(hit).not.toBeNull()
    expect(hit?.highlightId).toBe(item.id)
    expect(Array.from(hit!.range.getClientRects())).toHaveLength(4)
  })

  it("collectHighlightRangeRects merges same-line inline runs, preserves column gaps, skips display:none and ruby annotations, and supports vertical-rl", () => {
    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
       <html xmlns="http://www.w3.org/1999/xhtml">
         <body>
           <div id="root">
             <p id="p-inline"><span id="a">Left</span><em id="b">Mid</em><span id="col2">Col2</span></p>
             <p id="p-hidden" style="display: none"><span id="hidden-text">Hidden</span></p>
             <p id="p-ruby"><ruby><rb id="rb">漢</rb><rt id="rt">かん</rt><rp id="rp">(</rp></ruby><span id="after-ruby">字</span></p>
           </div>
         </body>
       </html>`,
      "application/xhtml+xml"
    )

    const aText = doc.getElementById("a")!.firstChild as Text
    const bText = doc.getElementById("b")!.firstChild as Text
    const col2Text = doc.getElementById("col2")!.firstChild as Text
    const hiddenText = doc.getElementById("hidden-text")!.firstChild as Text
    const rbText = doc.getElementById("rb")!.firstChild as Text
    const rtText = doc.getElementById("rt")!.firstChild as Text
    const rpText = doc.getElementById("rp")!.firstChild as Text
    const afterRubyText = doc.getElementById("after-ruby")!.firstChild as Text

    const rectByNode = new Map<Node, DOMRect>([
      [aText, makeRect(20, 10, 40, 20)],
      [bText, makeRect(60, 10, 50, 20)],
      [col2Text, makeRect(300, 10, 60, 20)],
      [hiddenText, makeRect(20, 40, 80, 20)],
      [rbText, makeRect(20, 70, 20, 20)],
      [rtText, makeRect(20, 58, 20, 10)],
      [rpText, makeRect(40, 58, 4, 10)],
      [afterRubyText, makeRect(40, 70, 20, 20)],
    ])

    const origCreateRange = doc.createRange.bind(doc)
    doc.createRange = () => {
      const r = origCreateRange()
      r.getClientRects = () => {
        const out: DOMRect[] = []
        for (const [node, rect] of rectByNode.entries()) {
          if (r.intersectsNode(node)) {
            const len = node.nodeValue?.length ?? 0
            const start = node === r.startContainer ? r.startOffset : 0
            const end = node === r.endContainer ? r.endOffset : len
            if (end > start) {
              out.push(rect)
            }
          }
        }
        return out as unknown as DOMRectList
      }
      return r
    }

    const fullRange = doc.createRange()
    fullRange.setStart(aText, 0)
    fullRange.setEnd(afterRubyText, 1)

    const horizontalRects = collectHighlightRangeRects(doc, fullRange)
    // Expect:
    // 1. aText + bText merged into (20, 10, 90, 20)
    // 2. col2Text kept separate across gap (300, 10, 60, 20)
    // 3. hiddenText skipped (display: none)
    // 4. rtText & rpText skipped (<rt>/<rp>), rbText + afterRubyText merged into (20, 70, 40, 20)
    expect(
      horizontalRects.map((r) => ({
        left: r.left,
        top: r.top,
        width: r.width,
        height: r.height,
      }))
    ).toEqual([
      { left: 20, top: 10, width: 90, height: 20 },
      { left: 300, top: 10, width: 60, height: 20 },
      { left: 20, top: 70, width: 40, height: 20 },
    ])

    // Selection wholly inside <rt> is still collectible.
    const rtRange = doc.createRange()
    rtRange.setStart(rtText, 0)
    rtRange.setEnd(rtText, 2)
    expect(collectHighlightRangeRects(doc, rtRange)).toHaveLength(1)

    // Vertical writing mode merges touching inline boxes vertically (shared left/right).
    rectByNode.set(aText, makeRect(200, 20, 22, 40))
    rectByNode.set(bText, makeRect(200, 60, 22, 50))
    rectByNode.set(col2Text, makeRect(160, 20, 22, 60))
    const verticalRange = doc.createRange()
    verticalRange.setStart(aText, 0)
    verticalRange.setEnd(col2Text, 4)

    const verticalRects = collectHighlightRangeRects(
      doc,
      verticalRange,
      "vertical-rl"
    )
    expect(
      verticalRects.map((r) => ({
        left: r.left,
        top: r.top,
        width: r.width,
        height: r.height,
      }))
    ).toEqual([
      { left: 200, top: 20, width: 22, height: 90 },
      { left: 160, top: 20, width: 22, height: 60 },
    ])
  })

  it("aligns SelectionToolbar to existing authoritative highlight ID on 2409 ALREADY_EXISTS, retains caller ID across overlapping restyleHighlight merges, and manages RegionStore subscriptions", async () => {
    const bridge = createMockReaderBridge()
    const origAdd = bridge.bookHighlightAdd.bind(bridge)
    const addSpy = vi
      .spyOn(bridge, "bookHighlightAdd")
      .mockImplementation(async (input, commandId) => {
        try {
          return await origAdd(input, commandId)
        } catch (err) {
          if (err instanceof CommandError) {
            notifyRustError({
              operationId: err.payload.operationId,
              errorId: err.payload.errorId,
              code: err.payload.code,
              key: err.payload.key,
              locale: "en",
              message: "Duplicate highlight",
              itemId: err.payload.itemId,
            })
          }
          throw err
        }
      })
    const restyleSpy = vi.spyOn(bridge, "bookHighlightRestyle")
    const removeSpy = vi.spyOn(bridge, "bookHighlightRemove")
    setReaderBridgeForTest(bridge)

    const bookId = "book-region-sync-1"
    const sharedLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:10)" },
    }

    // 1. Pre-seed an authoritative yellow highlight on the backend
    const existingYellowId = "00000000-0000-4000-8000-000000000501"
    await bridge.bookHighlightAdd(
      {
        id: existingYellowId,
        bookId,
        locator: sharedLocator,
        progression: 0.2,
        quote: "Idempotent target",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )
    await bridge.bookHighlightAdd(
      {
        id: "00000000-0000-4000-8000-000000000599",
        bookId,
        locator: {
          kind: "pdf",
          page_index: 2,
          target: {
            rects: [{ left: 0.1, top: 0.2, width: 0.5, height: 0.05 }],
            extra_pages: [
              {
                page_index: 3,
                rects: [{ left: 0.1, top: 0.1, width: 0.4, height: 0.05 }],
              },
            ],
          },
        },
        progression: 0.5,
        quote: "PDF multi-page highlight",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )

    const selection: SelectionContext = {
      tabId: "tab-idempotent-1",
      bookId,
      bookHash: "9".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator: sharedLocator,
      progression: 0.2,
      text: "Idempotent target",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 226,
      },
      clearSelection: vi.fn(),
      clearNativeSelection: vi.fn(),
    }

    const { rerender, unmount } = render(
      <SelectionToolbar selection={selection} capabilities={BASE_CAPS} />
    )

    // RegionStore is subscribed to both book_bookmarks & book_highlights while SelectionToolbar has an active selection
    await waitFor(() => {
      expect(
        tauriTestHost.isRegionSubscribed({ kind: "book_bookmarks", bookId })
      ).toBe(true)
      expect(
        tauriTestHost.isRegionSubscribed({ kind: "book_highlights", bookId })
      ).toBe(true)
      expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(2)
    })

    // In-memory section filtering works for both EPUB href and PDF pageIndex (including extra_pages)
    expect(
      bookAnnotationStore
        .getSectionHighlights(bookId, { href: "OEBPS/ch1.xhtml" })
        .map((h) => h.id)
    ).toEqual([existingYellowId])
    expect(
      bookAnnotationStore
        .getSectionHighlights(bookId, { pageIndex: 3 })
        .map((h) => h.id)
    ).toEqual(["00000000-0000-4000-8000-000000000599"])

    addSpy.mockClear()
    restyleSpy.mockClear()
    removeSpy.mockClear()

    // Clicking Highlight sends a newly generated UUID, gets 2409 ALREADY_EXISTS from backend,
    // recovers existingYellowId strictly from subscribed highlights, suppresses the 2409 alert,
    // and aligns SelectionToolbar's committed highlight ID to existingYellowId!
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(addSpy).toHaveBeenCalledTimes(1)
      expect(addSpy.mock.calls[0]![0]!.id).not.toBe(existingYellowId)
    })
    await expect(addSpy.mock.results[0]!.value).rejects.toMatchObject({
      payload: { code: HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS },
    })
    expect(getErrorNotifications()).toHaveLength(0)
    expect(
      bookAnnotationStore
        .getSectionHighlights(bookId, { href: "OEBPS/ch1.xhtml" })
        .map((h) => h.id)
    ).toEqual([existingYellowId])

    // Subsequent restyle in the same toolbar session targets existingYellowId without 2408 NOT_FOUND
    const colorRow = screen.getByTestId("selection-toolbar-color-row")
    fireEvent.click(within(colorRow).getAllByRole("button")[1]!)
    await waitFor(() => {
      expect(restyleSpy).toHaveBeenCalledWith(
        bookId,
        existingYellowId,
        {
          style: "highlight",
          color: HIGHLIGHT_PALETTE[1]!.hex,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })
    highlightColorMemory.clearTab("tab-idempotent-1")

    // 2. Overlapping restyleHighlight merge: restyling caller highlight into an existing sibling's appearance
    // deletes the sibling and retains caller's highlightId across continuous subsequent edits & deletion!
    const callerUnderlineId = "00000000-0000-4000-8000-000000000502"
    await act(async () => {
      await bridge.bookHighlightAdd(
        {
          id: callerUnderlineId,
          bookId,
          locator: sharedLocator,
          progression: 0.2,
          quote: "Idempotent target",
          appearance: { style: "underline", color: HIGHLIGHT_COLOR_BLUE },
        },
        createCommandId()
      )
    })
    const callerInitial = bookAnnotationStore
      .getSnapshot(bookId)
      .highlights.find((h) => h.id === callerUnderlineId)!
    expect(callerInitial).toBeDefined()

    // Remember Coral Red for highlight style so switching style to highlight collides with existingYellowId (now Coral Red)
    highlightColorMemory.rememberColor(
      "tab-idempotent-1",
      "highlight",
      HIGHLIGHT_PALETTE[1]!.hex
    )

    restyleSpy.mockClear()
    removeSpy.mockClear()

    const tappedSelection: SelectionContext = {
      ...selection,
      clearSelection: vi.fn(),
    }
    rerender(
      <SelectionToolbar
        selection={tappedSelection}
        initialHighlight={callerInitial}
        capabilities={BASE_CAPS}
      />
    )

    const styleRow = screen.getByTestId("selection-toolbar-style-row")
    fireEvent.click(
      within(styleRow).getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(restyleSpy).toHaveBeenCalledWith(
        bookId,
        callerUnderlineId,
        {
          style: "highlight",
          color: HIGHLIGHT_PALETTE[1]!.hex,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
      // Sibling existingYellowId was merged & deleted; callerUnderlineId is retained!
      expect(
        bookAnnotationStore
          .getSectionHighlights(bookId, { href: "OEBPS/ch1.xhtml" })
          .map((h) => h.id)
      ).toEqual([callerUnderlineId])
    })

    // Continuous follow-up color change and toggle-off delete still operate on callerUnderlineId cleanly
    const mergedColorRow = screen.getByTestId("selection-toolbar-color-row")
    fireEvent.click(within(mergedColorRow).getAllByRole("button")[3]!)
    await waitFor(() => {
      expect(restyleSpy).toHaveBeenLastCalledWith(
        bookId,
        callerUnderlineId,
        {
          style: "highlight",
          color: HIGHLIGHT_COLOR_GREEN,
        },
        expect.stringMatching(UUID_V7_REGEX)
      )
    })

    fireEvent.click(
      screen.getByRole("button", { name: /^(Remove highlight|取消高亮)$/i })
    )
    await waitFor(() => {
      expect(removeSpy).toHaveBeenCalledWith(
        bookId,
        callerUnderlineId,
        expect.stringMatching(UUID_V7_REGEX)
      )
      expect(
        bookAnnotationStore.getSectionHighlights(bookId, {
          href: "OEBPS/ch1.xhtml",
        })
      ).toHaveLength(0)
    })

    // 3. Unmounting releases RegionStore subscriptions after grace window
    vi.useFakeTimers()
    unmount()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REGION_UNSUBSCRIBE_GRACE_MS + 10)
    })
    vi.useRealTimers()
    expect(
      tauriTestHost.isRegionSubscribed({ kind: "book_bookmarks", bookId })
    ).toBe(false)
    expect(
      tauriTestHost.isRegionSubscribed({ kind: "book_highlights", bookId })
    ).toBe(false)
  })

  it("evicts idle bookAnnotationStore entries after grace period without stale flash and avoids rapid restyle intermediate flicker", async () => {
    const bookId = "00000000-0000-4000-8000-000000000700"
    const highlightId = "00000000-0000-4000-8000-000000000701"
    const locator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:10)" },
    }
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    await bridge.bookHighlightAdd(
      {
        id: highlightId,
        bookId,
        locator,
        progression: 0.25,
        quote: "Eviction and rapid restyle target",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )

    // 1. Subscribe, observe initial highlight, unsubscribe, and verify eviction after 50ms grace period
    const unsubscribe1 = bookAnnotationStore.subscribe(bookId, () => {})
    await waitFor(() => {
      expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(1)
    })

    vi.useFakeTimers()
    unsubscribe1()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REGION_UNSUBSCRIBE_GRACE_MS + 10)
    })
    vi.useRealTimers()

    expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(0)
    expect(
      tauriTestHost.isRegionSubscribed({ kind: "book_highlights", bookId })
    ).toBe(false)

    // Delete on server while unsubscribed, then reopen -> must not flash deleted highlight
    await bridge.bookHighlightRemove(bookId, highlightId, createCommandId())
    const observedOnReopen: number[] = []
    const unsubscribe2 = bookAnnotationStore.subscribe(bookId, () => {
      observedOnReopen.push(
        bookAnnotationStore.getSnapshot(bookId).highlights.length
      )
    })
    expect(bookAnnotationStore.getSnapshot(bookId).highlights).toHaveLength(0)
    await waitFor(() => {
      expect(
        tauriTestHost.isRegionSubscribed({ kind: "book_highlights", bookId })
      ).toBe(true)
    })
    expect(observedOnReopen.every((count) => count === 0)).toBe(true)
    unsubscribe2()

    vi.useFakeTimers()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REGION_UNSUBSCRIBE_GRACE_MS + 10)
    })
    vi.useRealTimers()

    // 2. Rapid overlapping restyles across an intermediate keyed_diff frame do not flicker back
    await bridge.bookHighlightAdd(
      {
        id: highlightId,
        bookId,
        locator,
        progression: 0.25,
        quote: "Eviction and rapid restyle target",
        appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
      },
      createCommandId()
    )

    const colorsSeen: (string | null)[] = []
    const unsubscribe3 = bookAnnotationStore.subscribe(bookId, () => {
      colorsSeen.push(
        bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance
          .color ?? null
      )
    })
    await waitFor(() => {
      expect(
        bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
      ).toBe(`${DEFAULT_HIGHLIGHT_COLOR}FF`)
    })
    const seededItem = bookAnnotationStore.getSnapshot(bookId).highlights[0]!

    // Stub bridge restyle to resolve immediately without emitting frames so we control keyed_diff delivery
    vi.spyOn(bridge, "bookHighlightRestyle").mockResolvedValue(undefined)
    colorsSeen.length = 0

    await bookAnnotationStore.restyleHighlight(
      bookId,
      highlightId,
      { style: "highlight", color: HIGHLIGHT_COLOR_BLUE },
      bridge
    )
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
    ).toBe(`${HIGHLIGHT_COLOR_BLUE}FF`)

    await bookAnnotationStore.restyleHighlight(
      bookId,
      highlightId,
      { style: "highlight", color: HIGHLIGHT_COLOR_GREEN },
      bridge
    )
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
    ).toBe(`${HIGHLIGHT_COLOR_GREEN}FF`)

    colorsSeen.length = 0

    // Intermediate flush from first restyle (Blue) arrives: must NOT flicker snapshot back to Blue
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "keyed_diff",
        region: { kind: "book_highlights", bookId },
        baseRev: 1,
        rev: 2,
        upserts: [
          {
            ...seededItem,
            appearance: {
              style: "highlight",
              color: `${HIGHLIGHT_COLOR_BLUE}FF`,
            },
            updated_at: "2026-01-01T00:00:02Z",
          },
        ],
        removed: [],
      })
    })
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
    ).toBe(`${HIGHLIGHT_COLOR_GREEN}FF`)
    expect(colorsSeen).not.toContain(`${HIGHLIGHT_COLOR_BLUE}FF`)

    // Final flush from second restyle (Green) arrives and settles patch cleanly
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "keyed_diff",
        region: { kind: "book_highlights", bookId },
        baseRev: 2,
        rev: 3,
        upserts: [
          {
            ...seededItem,
            appearance: {
              style: "highlight",
              color: `${HIGHLIGHT_COLOR_GREEN}FF`,
            },
            updated_at: "2026-01-01T00:00:03Z",
          },
        ],
        removed: [],
      })
    })
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
    ).toBe(`${HIGHLIGHT_COLOR_GREEN}FF`)

    // Subsequent external update (Red) applies normally once settled patch was cleared
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "keyed_diff",
        region: { kind: "book_highlights", bookId },
        baseRev: 3,
        rev: 4,
        upserts: [
          {
            ...seededItem,
            appearance: {
              style: "highlight",
              color: `${HIGHLIGHT_COLOR_RED}FF`,
            },
            updated_at: "2026-01-01T00:00:04Z",
          },
        ],
        removed: [],
      })
    })
    expect(
      bookAnnotationStore.getSnapshot(bookId).highlights[0]?.appearance.color
    ).toBe(`${HIGHLIGHT_COLOR_RED}FF`)

    unsubscribe3()
  })

  it("throws 2409 ALREADY_EXISTS, preserves error notification, and rolls back SelectionToolbar without restyling when subscribed highlights have no match", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)
    const bookId = "book-hl-2409-missing"
    const locator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/2[ch1]!/4/2,/1:0,/1:8)" },
    }
    const restyleSpy = vi.spyOn(bridge, "bookHighlightRestyle")
    const dupPayload = makeCommandErrorPayload({
      code: HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS,
      key: "library.highlight.already_exists",
      errorId: "err-2409-store",
    })
    vi.spyOn(bridge, "bookHighlightAdd").mockImplementationOnce(async () => {
      notifyRustError({
        operationId: dupPayload.operationId,
        errorId: dupPayload.errorId,
        code: dupPayload.code,
        key: dupPayload.key,
        locale: "en",
        message: "Duplicate highlight",
        itemId: null,
      })
      throw new CommandError(dupPayload)
    })

    // 1. Direct store call rethrows 2409 and keeps Rust error notification visible
    await expect(
      bookAnnotationStore.addHighlight(
        {
          id: createCommandId(),
          bookId,
          locator,
          progression: 0.2,
          quote: "Missing from region",
          appearance: { style: "highlight", color: DEFAULT_HIGHLIGHT_COLOR },
        },
        bridge
      )
    ).rejects.toMatchObject({
      payload: { code: HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS },
    })
    expect(getErrorNotifications()).toHaveLength(1)
    expect(getErrorNotifications()[0]!.errorId).toBe(dupPayload.errorId)

    // 2. SelectionToolbar with pending color switch rolls back to inactive without calling restyle
    let rejectToolbarAdd!: (err: unknown) => void
    const toolbarDupPayload = makeCommandErrorPayload({
      code: HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS,
      key: "library.highlight.already_exists",
      errorId: "err-2409-toolbar",
    })
    vi.spyOn(bridge, "bookHighlightAdd").mockImplementationOnce(
      () =>
        new Promise<void>((_resolve, reject) => {
          rejectToolbarAdd = reject
        })
    )

    const selection: SelectionContext = {
      tabId: "tab-2409-missing",
      bookId,
      bookHash: "c".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator,
      progression: 0.2,
      text: "Missing from region",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 230,
      },
      clearSelection: vi.fn(),
      clearNativeSelection: vi.fn(),
    }

    render(<SelectionToolbar selection={selection} capabilities={BASE_CAPS} />)
    await waitFor(() => {
      expect(
        tauriTestHost.isRegionSubscribed({ kind: "book_highlights", bookId })
      ).toBe(true)
    })

    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    const colorRow = screen.getByTestId("selection-toolbar-color-row")
    fireEvent.click(within(colorRow).getAllByRole("button")[1]!)

    notifyRustError({
      operationId: toolbarDupPayload.operationId,
      errorId: toolbarDupPayload.errorId,
      code: toolbarDupPayload.code,
      key: toolbarDupPayload.key,
      locale: "en",
      message: "Duplicate highlight",
      itemId: null,
    })
    rejectToolbarAdd(new CommandError(toolbarDupPayload))

    await waitFor(() => {
      expect(
        screen.queryByTestId("selection-toolbar-highlight-panel")
      ).not.toBeInTheDocument()
      expect(
        screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
      ).toHaveAttribute("aria-pressed", "false")
    })
    expect(restyleSpy).not.toHaveBeenCalled()
    expect(
      getErrorNotifications().map((item) => item.errorId)
    ).toContain(toolbarDupPayload.errorId)
  })

  it("renders concurrent Rule D-13(1) multi-bookmarks at the same locator and removes all with distinct commandIds on toggleBookmark", async () => {
    const bridge = createMockReaderBridge()
    const removeBookmarkSpy = vi.spyOn(bridge, "bookBookmarkRemove")
    setReaderBridgeForTest(bridge)

    const bookId = "book-multi-bm-d13"
    const sharedLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "cfi" as const, cfi: "epubcfi(/6/2[ch1]!/4/2/1:0)" },
    }
    const concurrentBookmarks = makeMultiBookmarksAtLocator(
      bookId,
      sharedLocator,
      2,
      {
        labels: ["Concurrent Bookmark A", "Concurrent Bookmark B"],
        progression: 0.25,
      }
    )
    expect(concurrentBookmarks).toHaveLength(2)
    expect(concurrentBookmarks[0]!.id).not.toBe(concurrentBookmarks[1]!.id)
    expect(concurrentBookmarks[0]!.id).toMatch(UUID_V7_REGEX)
    expect(concurrentBookmarks[1]!.id).toMatch(UUID_V7_REGEX)

    for (const bookmark of concurrentBookmarks) {
      await bridge.bookBookmarkAdd(
        {
          id: bookmark.id,
          bookId: bookmark.book_id,
          locator: bookmark.locator,
          progression: bookmark.progression,
          label: bookmark.label,
        },
        createCommandId()
      )
    }

    const openedDesktop: OpenDocumentParams[] = []
    vi.spyOn(readerEngineRegistry, "open").mockImplementation(
      async (_format, params) => {
        openedDesktop.push(params)
        return {
          format: "EPUB",
          capabilities: BASE_CAPS,
          metadata: {
            title: params.fallbackTitle,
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
    )

    const win = await bridge.readerOpenBook({
      bookId,
      bookHash: "d".repeat(64),
      title: "Multi Bookmark D13 Book",
      format: "EPUB",
      newWindow: true,
    })

    render(<DesktopReaderChrome windowId={win.windowId} />)

    await waitFor(() => {
      expect(openedDesktop.length).toBeGreaterThanOrEqual(1)
    })

    const reloc: RelocationSnapshot = {
      locator: sharedLocator,
      fraction: 0.25,
      unitOffset: 0.25,
      sectionIndex: 0,
      sectionTotal: 2,
      activeTocIndex: null,
      pageStats: null,
    }
    act(() => {
      openedDesktop[openedDesktop.length - 1]!.events.onRelocate(reloc)
    })

    // Open navigation panel and verify both same-locator bookmarks render simultaneously
    fireEvent.click(
      await screen.findByRole("button", { name: /Contents|目录/i })
    )
    const switcher = await screen.findByTestId("reader-nav-bottom-switcher")
    fireEvent.click(
      within(switcher).getByRole("button", { name: /Bookmarks|书签/i })
    )

    const bookmarksList = await screen.findByTestId("reader-bookmarks-list")
    expect(
      await within(bookmarksList).findByText("Concurrent Bookmark A")
    ).toBeInTheDocument()
    expect(
      await within(bookmarksList).findByText("Concurrent Bookmark B")
    ).toBeInTheDocument()

    // Toolbar toggleBookmark clears every bookmark at the current logical locator with independent commandIds
    const removeBtn = await waitFor(() => {
      const btn = screen
        .getAllByRole("button", { name: /Remove bookmark|移除书签/i })
        .find((candidate) => candidate.getAttribute("aria-pressed") === "true")
      expect(btn).toBeDefined()
      return btn!
    })
    fireEvent.click(removeBtn)

    await waitFor(() => {
      expect(removeBookmarkSpy).toHaveBeenCalledTimes(2)
      expect(bookAnnotationStore.getSnapshot(bookId).bookmarks).toHaveLength(0)
    })

    const removedIds = removeBookmarkSpy.mock.calls.map((call) => call[1])
    const commandIds = removeBookmarkSpy.mock.calls.map((call) => call[2])
    expect(removedIds).toEqual(
      expect.arrayContaining([
        concurrentBookmarks[0]!.id,
        concurrentBookmarks[1]!.id,
      ])
    )
    expect(commandIds[0]).toMatch(UUID_V7_REGEX)
    expect(commandIds[1]).toMatch(UUID_V7_REGEX)
    expect(commandIds[0]).not.toBe(commandIds[1])

    for (const bookmark of concurrentBookmarks) {
      expect(removeBookmarkSpy).toHaveBeenCalledWith(
        bookId,
        bookmark.id,
        expect.stringMatching(UUID_V7_REGEX)
      )
    }

    await waitFor(() => {
      expect(
        screen.queryByText("Concurrent Bookmark A")
      ).not.toBeInTheDocument()
      expect(
        screen.queryByText("Concurrent Bookmark B")
      ).not.toBeInTheDocument()
      expect(
        screen.getByRole("button", { name: /Add bookmark|添加书签/i })
      ).toBeInTheDocument()
    })
  })
})
