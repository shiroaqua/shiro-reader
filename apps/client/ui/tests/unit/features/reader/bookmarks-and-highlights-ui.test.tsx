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
import { setReaderBridgeForTest } from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "@shiro/ui-shared/api/reader-mock"
import {
  bookAnnotationStore,
  resetBookAnnotationStoreForTest,
} from "@shiro/ui-shared/features/reader/annotations/book-annotation-store"
import {
  DEFAULT_HIGHLIGHT_COLOR,
  HIGHLIGHT_FILL_OPACITY,
  HIGHLIGHT_PALETTE,
} from "@shiro/ui-shared/features/reader/annotations/palette"
import { ReaderNavigationPanel } from "@shiro/ui-shared/features/reader/components/reader-navigation-panel"
import { ReaderViewport } from "@shiro/ui-shared/features/reader/components/reader-viewport"
import { SelectionToolbar } from "@shiro/ui-shared/features/reader/components/selection-toolbar"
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
import { Overlayer } from "@shiro/ui-shared/features/reader/engine/epub/overlayer-renderer"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"
import { makeBook } from "../../../support/builders"
import { renderWithProviders } from "../../../support/render"

const BASE_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
  supportsFullTextTranslation: true,
  supportsBilingualInterleave: true,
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
    setReaderBridgeForTest(createMockReaderBridge())
  })

  afterEach(() => {
    resetMobileReaderStoreForTest()
    vi.restoreAllMocks()
  })

  it("keeps SelectionToolbar compact initially, submits default yellow highlight on click while expanding single-row options, updates styles in real time, and toggles off on re-click", async () => {
    const bridge = createMockReaderBridge()
    const createSpy = vi.spyOn(bridge, "bookHighlightCreate")
    const changeSpy = vi.spyOn(bridge, "bookHighlightAppearanceChange")
    const deleteSpy = vi.spyOn(bridge, "bookHighlightDelete")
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
      textOrigin: "original",
      text: "Selected text",
      anchorBlockOriginalText: null,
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
      <SelectionToolbar selection={originalSelection} capabilities={BASE_CAPS} />
    )

    // 1. Compact initial state: Copy + single icon-only Highlight button, no color/style bottom panel
    const copyBtn = screen.getByRole("button", { name: /Copy|复制/i })
    expect(copyBtn.textContent?.trim()).toBe("")

    const highlightToggleBtn = screen.getByRole("button", {
      name: /^(Highlight|高亮)$/i,
    })
    expect(highlightToggleBtn.textContent?.trim()).toBe("")
    expect(highlightToggleBtn).toHaveAttribute("aria-pressed", "false")
    expect(highlightToggleBtn).toHaveAttribute("aria-expanded", "false")

    expect(
      screen.queryByRole("button", { name: /^(Underline|下划线)$/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /^(Wavy underline|波浪线)$/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /^(Strikethrough|删除线)$/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("selection-toolbar-color-row")
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("selection-toolbar-style-row")
    ).not.toBeInTheDocument()

    // 2. One-click Highlight immediately creates default Yamabuki Yellow highlight & expands bottom single-row panel
    fireEvent.click(highlightToggleBtn)

    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(1)
      expect(createSpy).toHaveBeenCalledWith({
        bookId: "book-hl-1",
        locator: originalSelection.locator,
        progression: 0.25,
        quote: "Selected text",
        appearance: {
          style: "highlight",
          color: DEFAULT_HIGHLIGHT_COLOR,
        },
      })
      expect(clearNativeSpy).toHaveBeenCalledTimes(1)
    })
    expect(clearSpy).not.toHaveBeenCalled()

    const activeToggleBtn = screen.getByRole("button", {
      name: /^(Remove highlight|取消高亮)$/i,
    })
    expect(activeToggleBtn).toHaveAttribute("aria-pressed", "true")
    expect(activeToggleBtn).toHaveAttribute("aria-expanded", "true")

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

    const createdId = bookAnnotationStore.getSnapshot("book-hl-1").highlights[0]!.id

    // 3. Real-time color and style switching inside expanded panel
    fireEvent.click(swatches[1]!)
    expect(swatches[1]).toHaveAttribute("aria-pressed", "true")
    await waitFor(() => {
      expect(changeSpy).toHaveBeenCalledTimes(1)
      expect(changeSpy).toHaveBeenLastCalledWith("book-hl-1", createdId, {
        style: "highlight",
        color: HIGHLIGHT_PALETTE[1]!.hex,
      })
    })
    // Clicking already-selected color does not emit redundant update
    fireEvent.click(swatches[1]!)
    expect(changeSpy).toHaveBeenCalledTimes(1)

    const wavyBtn = within(styleRow).getByRole("button", {
      name: /^(Wavy underline|波浪线)$/i,
    })
    fireEvent.click(wavyBtn)
    expect(wavyBtn).toHaveAttribute("aria-pressed", "true")
    await waitFor(() => {
      expect(changeSpy).toHaveBeenCalledTimes(2)
      expect(changeSpy).toHaveBeenLastCalledWith("book-hl-1", createdId, {
        style: "wavy_underline",
        color: HIGHLIGHT_PALETTE[1]!.hex,
      })
    })
    // Clicking already-selected style does not emit redundant update
    fireEvent.click(wavyBtn)
    expect(changeSpy).toHaveBeenCalledTimes(2)

    expect(
      bookAnnotationStore.getSnapshot("book-hl-1").highlights[0]?.appearance
    ).toEqual({
      style: "wavy_underline",
      color: `${HIGHLIGHT_PALETTE[1]!.hex}FF`,
    })

    // 4. Re-clicking top Highlight toggle deletes highlight and collapses panel while keeping toolbar open
    fireEvent.click(activeToggleBtn)
    await waitFor(() => {
      expect(deleteSpy).toHaveBeenCalledWith("book-hl-1", createdId)
      expect(
        bookAnnotationStore.getSnapshot("book-hl-1").highlights
      ).toHaveLength(0)
    })
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
    const resetToggleBtn = screen.getByRole("button", {
      name: /^(Highlight|高亮)$/i,
    })
    expect(resetToggleBtn).toHaveAttribute("aria-pressed", "false")
    expect(resetToggleBtn).toHaveAttribute("aria-expanded", "false")
    expect(clearSpy).not.toHaveBeenCalled()

    // Clicking Highlight again always starts fresh with default Yamabuki Yellow highlight
    fireEvent.click(resetToggleBtn)
    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledTimes(2)
      expect(createSpy).toHaveBeenLastCalledWith({
        bookId: "book-hl-1",
        locator: originalSelection.locator,
        progression: 0.25,
        quote: "Selected text",
        appearance: {
          style: "highlight",
          color: DEFAULT_HIGHLIGHT_COLOR,
        },
      })
    })

    // 5. Synthetic/translation selection without valid range CFI hides Highlight button and bottom panel
    rerender(
      <SelectionToolbar
        selection={{
          ...originalSelection,
          locator: null,
          textOrigin: "translation",
        }}
        capabilities={BASE_CAPS}
      />
    )
    expect(screen.getByRole("button", { name: /Copy|复制/i })).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /Highlight|高亮|Remove highlight|取消高亮/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()
  })

  it("reconciles rapid color and style switches queued while highlight creation is still pending", async () => {
    const bridge = createMockReaderBridge()
    const origCreate = bridge.bookHighlightCreate.bind(bridge)
    let releaseCreate!: () => void
    const createGate = new Promise<void>((resolve) => {
      releaseCreate = resolve
    })
    const createSpy = vi
      .spyOn(bridge, "bookHighlightCreate")
      .mockImplementation(async (input) => {
        await createGate
        return origCreate(input)
      })
    const changeSpy = vi.spyOn(bridge, "bookHighlightAppearanceChange")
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
      textOrigin: "original",
      text: "Pending create excerpt",
      anchorBlockOriginalText: null,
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
    fireEvent.click(within(colorRow).getAllByRole("button")[2]!)
    fireEvent.click(
      within(styleRow).getByRole("button", {
        name: /^(Underline|下划线)$/i,
      })
    )

    // Still pending create: appearance change has not started yet
    expect(changeSpy).not.toHaveBeenCalled()

    releaseCreate()

    await waitFor(() => {
      expect(changeSpy).toHaveBeenCalledTimes(1)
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

    // Pre-create one translucent highlight and one opaque underline in mock bridge
    const h1 = await bridge.bookHighlightCreate({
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
    })
    const h2 = await bridge.bookHighlightCreate({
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
    })
    expect(textNode.textContent).toContain("Alpha")

    const listSpy = vi.spyOn(bridge, "bookHighlightsList")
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
        onFatalError: () => {},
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
      expect(listSpy).toHaveBeenCalledWith("book-ov-1", {
        href: "OEBPS/ch1.xhtml",
      })
      expect(overlayer.element.children.length).toBe(2)
    })

    // Verify highlight uses translucent fill-opacity and underline stays 100% opaque
    const svgGroups = Array.from(overlayer.element.children)
    expect(svgGroups[0]).toHaveAttribute("fill", DEFAULT_HIGHLIGHT_COLOR)
    expect(svgGroups[0]).toHaveAttribute(
      "fill-opacity",
      String(HIGHLIGHT_FILL_OPACITY)
    )
    expect(svgGroups[1]).toHaveAttribute("fill", "#5896D2")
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
    expect(highlightTapEvents[0]?.highlightId).toBe(h2.id)
    expect(tapEvents).toHaveLength(0)

    // Modifying h1 makes its updated_at newer than h2 -> tapping overlap now prioritizes h1
    await act(async () => {
      await bookAnnotationStore.changeHighlightAppearance(
        "book-ov-1",
        h1.id,
        { style: "highlight", color: HIGHLIGHT_PALETTE[1]!.hex },
        bridge
      )
    })
    tapOverlap()
    expect(highlightTapEvents).toHaveLength(2)
    expect(highlightTapEvents[1]?.highlightId).toBe(h1.id)

    // Deleting h1 immediately removes it from Overlayer via store subscription
    await act(async () => {
      await bookAnnotationStore.deleteHighlight("book-ov-1", h1.id, bridge)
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

  it("edits existing highlight color/style, deletes via toggle, re-highlights, and dismisses on Escape via unified SelectionToolbar", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const locator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "ch1.xhtml",
      target: { cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)" },
    }
    const createdHighlight = await bookAnnotationStore.createHighlight(
      {
        bookId: "b-edit-1",
        locator,
        progression: 0.2,
        quote: "Editable highlight quote",
        appearance: {
          style: "underline",
          color: HIGHLIGHT_PALETTE[2]!.hex,
        },
      },
      bridge
    )

    const createSpy = vi.spyOn(bridge, "bookHighlightCreate")
    const changeSpy = vi.spyOn(bridge, "bookHighlightAppearanceChange")
    const deleteSpy = vi.spyOn(bridge, "bookHighlightDelete")
    const clearSpy = vi.fn()

    const selection: SelectionContext = {
      tabId: "tab-edit",
      bookId: "b-edit-1",
      bookHash: "e".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      locator,
      progression: 0.2,
      textOrigin: "original",
      text: "Editable highlight quote",
      anchorBlockOriginalText: null,
      anchor: {
        preferredPlacement: "top",
        anchorX: 240,
        topY: 160,
        bottomY: 190,
      },
      clearSelection: clearSpy,
    }

    render(
      <SelectionToolbar
        selection={selection}
        initialHighlight={createdHighlight}
        capabilities={BASE_CAPS}
      />
    )

    const toolbar = screen.getByTestId("selection-toolbar")
    expect(toolbar).toBeInTheDocument()
    const expandedPanel = screen.getByTestId(
      "selection-toolbar-highlight-panel"
    )
    const activeToggleBtn = screen.getByRole("button", {
      name: /^(Remove highlight|取消高亮)$/i,
    })
    expect(activeToggleBtn).toHaveAttribute("aria-pressed", "true")
    expect(activeToggleBtn).toHaveAttribute("aria-expanded", "true")

    const colorRow = within(expandedPanel).getByTestId(
      "selection-toolbar-color-row"
    )
    const styleRow = within(expandedPanel).getByTestId(
      "selection-toolbar-style-row"
    )
    expect(within(colorRow).getAllByRole("button")[2]).toHaveAttribute(
      "aria-pressed",
      "true"
    )
    expect(
      within(styleRow).getByRole("button", { name: /^(Underline|下划线)$/i })
    ).toHaveAttribute("aria-pressed", "true")

    fireEvent.click(
      within(styleRow).getByRole("button", {
        name: /^(Strikethrough|删除线)$/i,
      })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenCalledWith("b-edit-1", createdHighlight.id, {
        style: "strikethrough",
        color: HIGHLIGHT_PALETTE[2]!.hex,
      })
    })
    expect(createSpy).not.toHaveBeenCalled()

    fireEvent.click(
      within(colorRow).getByRole("button", {
        name: /Bamboo Green|若竹绿/i,
      })
    )
    await waitFor(() => {
      expect(changeSpy).toHaveBeenLastCalledWith(
        "b-edit-1",
        createdHighlight.id,
        {
          style: "strikethrough",
          color: HIGHLIGHT_PALETTE[3]!.hex,
        }
      )
    })
    expect(createSpy).not.toHaveBeenCalled()

    // Toggle off deletes existing highlight and collapses bottom bar
    fireEvent.click(activeToggleBtn)
    await waitFor(() => {
      expect(deleteSpy).toHaveBeenCalledWith("b-edit-1", createdHighlight.id)
      expect(
        bookAnnotationStore.getSnapshot("b-edit-1").highlights
      ).toHaveLength(0)
    })
    expect(
      screen.queryByTestId("selection-toolbar-highlight-panel")
    ).not.toBeInTheDocument()

    // Clicking Highlight again creates a fresh default yellow highlight
    fireEvent.click(
      screen.getByRole("button", { name: /^(Highlight|高亮)$/i })
    )
    await waitFor(() => {
      expect(createSpy).toHaveBeenCalledWith({
        bookId: "b-edit-1",
        locator,
        progression: 0.2,
        quote: "Editable highlight quote",
        appearance: {
          style: "highlight",
          color: DEFAULT_HIGHLIGHT_COLOR,
        },
      })
    })

    // Pressing Escape dismisses the unified toolbar
    fireEvent.keyDown(document, { key: "Escape" })
    expect(clearSpy).toHaveBeenCalledTimes(1)
  })

  it("renders bottom switcher in ReaderNavigationPanel with TOC, Bookmarks (edit/jump/delete), and Highlights (jump/delete)", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const bookmark = await bridge.bookBookmarkCreate({
      bookId: "nav-book-1",
      locator: {
        kind: "epub",
        spine_index: 1,
        href: "OEBPS/ch2.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/4[ch2]!/4/2/1:0)" },
      },
      progression: 0.35,
      label: null,
    })
    const highlight = await bridge.bookHighlightCreate({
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
    })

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
      expect.objectContaining({ id: bookmark.id })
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

    // Switch to Highlights, jump, then delete
    fireEvent.click(within(switcher).getByRole("button", { name: /Highlights|高亮/i }))
    const hlBtn = await screen.findByRole("button", {
      name: /Notable quote from chapter two/i,
    })
    fireEvent.click(hlBtn)
    expect(onSelectHighlight).toHaveBeenCalledWith(
      expect.objectContaining({ id: highlight.id })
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
      expect(screen.queryByText("Key Turning Point")).not.toBeInTheDocument()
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
          setViewState: vi.fn(),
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
    const mobileBook = makeBook({ id: "mob-bm-1", title: "Mobile BM", book_type: "epub" })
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
    await bridge.bookBookmarkCreate({
      bookId: "mob-bm-1",
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:2)" },
      },
      progression: 0.2,
      label: "Mobile Bookmark",
    })
    await bridge.bookHighlightCreate({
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
    })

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
          setViewState: vi.fn(),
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
        <DesktopReaderChrome windowId={win.windowId} embedded={true} />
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

    const hl = await bridge.bookHighlightCreate({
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
    })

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
          setViewState: vi.fn(),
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
      "default",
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
        highlightId: hl.id,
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
    expect(
      screen.getByRole("button", { name: /^(Remove highlight|取消高亮)$/i })
    ).toHaveAttribute("aria-pressed", "true")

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
        "default",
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
})
