import { describe, expect, it, vi } from "vitest"
import { createMockReaderBridge } from "../../../support/fake-reader"
import type {
  BookNavigationData,
  NavigationLocator,
  RelocationSnapshot,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import { TOC_FLAG_EXTERNAL_LINK } from "@shiro/ui-shared/features/reader/contracts/engine"
import type {
  CompiledReaderStyle,
  DetectedDocumentSurface,
} from "@shiro/ui-shared/features/reader/contracts/settings"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"
import {
  collapseUnicodeWhitespace,
  computeActiveTocIndex,
  computePageStats,
  FoliateEpubEngine,
  flattenFoliateToc,
} from "@shiro/ui-shared/features/reader/engine/epub/foliate-epub-engine"

const DEFAULT_TEST_STYLE: CompiledReaderStyle = {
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

function createStrictChapterDoc(): Document {
  const xhtml = `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <body>
    <p id="p-1">First original paragraph.</p>
    <p id="p-2">Second original paragraph.</p>
  </body>
</html>`
  return new DOMParser().parseFromString(xhtml, "application/xhtml+xml")
}

class FakeRenderer extends EventTarget {
  page = 2
  pages = 6
  scrolled = false
  size = 0
  start = 0
  end = 0
  viewSize = 0
  attrs = new Map<string, string>()
  styles: string | [string, string] | null = null
  renderCalls = 0
  lastGoToTarget: {
    index: number
    anchor?: ((doc: Document) => Range | Element | number | null) | undefined
  } | null = null
  docs: Array<{ index?: number | undefined; doc: Document }> = []

  getAttribute(name: string): string | null {
    return this.attrs.get(name) ?? null
  }
  setAttribute(name: string, value: string): void {
    this.attrs.set(name, value)
  }
  removeAttribute(name: string): void {
    this.attrs.delete(name)
  }
  hasAttribute(name: string): boolean {
    return this.attrs.has(name)
  }
  setStyles(styles: string | [string, string]): void {
    this.styles = styles
  }
  render(): void {
    this.renderCalls += 1
  }
  async goTo(target: {
    index: number
    anchor?: ((doc: Document) => Range | Element | number | null) | undefined
  }): Promise<void> {
    this.lastGoToTarget = target
  }
  getContents() {
    return this.docs
  }
}

interface FakeViewHandle extends HTMLElement {
  renderer: FakeRenderer
  book: unknown
  closed: boolean
  removed: boolean
  initOptions: unknown
  goLeftCalls: number
  goRightCalls: number
  open(book: unknown): Promise<void>
  init(options: unknown): Promise<void>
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

function createFakeView(): FakeViewHandle {
  const el = document.createElement("div") as unknown as FakeViewHandle
  el.renderer = new FakeRenderer()
  el.book = null
  el.closed = false
  el.removed = false
  el.initOptions = null
  el.goLeftCalls = 0
  el.goRightCalls = 0

  el.open = async (book: unknown) => {
    el.book = book
  }
  el.init = async (options: unknown) => {
    el.initOptions = options
  }
  el.close = () => {
    el.closed = true
  }
  const origRemove = el.remove.bind(el)
  el.remove = () => {
    el.removed = true
    origRemove()
  }
  el.goLeft = async () => {
    el.goLeftCalls += 1
  }
  el.goRight = async () => {
    el.goRightCalls += 1
  }
  el.prev = async () => {}
  el.next = async () => {}
  el.goTo = async () => {}
  el.goToFraction = async () => {}
  el.getCFI = () => "epubcfi(/6/4!/4/999)"
  el.resolveCFI = () => ({ index: 1, anchor: () => null })

  return el
}

class FakeViewCtor {}

describe("foliate-epub-engine helpers & lifecycle", () => {
  it("replicates Rust active_toc_index linear scan with non-monotonic TOC, external links, and non-linear units", () => {
    const nav: BookNavigationData = {
      total_weight: 300,
      linear_units: [
        {
          index: 0,
          is_linear: true,
          weight: 100,
          cumulative_weight: 0,
          display_label: "Ch1",
        },
        {
          index: 1,
          is_linear: true,
          weight: 100,
          cumulative_weight: 100,
          display_label: "Ch2",
        },
        {
          index: 2,
          is_linear: false,
          weight: 0,
          cumulative_weight: 200,
          display_label: "Appendix",
        },
        {
          index: 3,
          is_linear: true,
          weight: 100,
          cumulative_weight: 200,
          display_label: "Ch3",
        },
      ],
      toc: [
        {
          parent: null,
          depth: 0,
          subtree_end: 2,
          title: "Part 1",
          locator: null,
          unit_index: 0,
          unit_offset: 0,
          start_progression: 0,
          flags: 0,
        },
        {
          parent: 0,
          depth: 1,
          subtree_end: 2,
          title: "Part 1 Jump Ahead",
          locator: null,
          unit_index: 3,
          unit_offset: 0.2,
          start_progression: 0.73,
          flags: 0,
        },
        {
          parent: null,
          depth: 0,
          subtree_end: 3,
          title: "External Reference",
          locator: null,
          unit_index: null,
          unit_offset: 0,
          start_progression: null,
          flags: TOC_FLAG_EXTERNAL_LINK,
        },
        {
          parent: null,
          depth: 0,
          subtree_end: 4,
          title: "Chapter 2",
          locator: null,
          unit_index: 1,
          unit_offset: 0.5,
          start_progression: 0.5,
          flags: 0,
        },
      ],
    }

    expect(computeActiveTocIndex(nav, 0, 0.3)).toBe(0)
    expect(computeActiveTocIndex(nav, 1, 0.2)).toBe(0)
    expect(computeActiveTocIndex(nav, 1, 0.5)).toBe(3)
    expect(computeActiveTocIndex(nav, 3, 0.25)).toBe(1)
    expect(computeActiveTocIndex(nav, 2, 0)).toBeNull()
  })

  it("flattens fallback foliate TOC into preorder Arena nodes with exclusive cumulative weights and computes pageStats", () => {
    const flattened = flattenFoliateToc(
      [
        {
          label: "Chapter 1",
          href: "OEBPS/ch1.xhtml",
          subitems: [
            { label: "Section 1.1", href: "OEBPS/ch1.xhtml#sec-1" },
          ],
        },
        {
          label: "Author Site",
          href: "https://example.org",
        },
      ],
      {
        sections: [
          { id: "OEBPS/ch1.xhtml", size: 300 },
          { id: "OEBPS/ch2.xhtml", size: 700 },
        ],
        resolveHref: (href) =>
          href.startsWith("https:") ? null : { index: 0, anchor: () => null },
        isExternal: (href) => href.startsWith("https:"),
      }
    )

    expect(flattened.toc).toHaveLength(3)
    expect(flattened.toc[0]?.subtree_end).toBe(2)
    expect(flattened.toc[0]?.start_progression).toBeCloseTo(0, 5)
    expect(flattened.toc[1]?.parent).toBe(0)
    expect(flattened.toc[1]?.depth).toBe(1)
    expect(flattened.toc[1]?.locator).toEqual({
      kind: "epub",
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "fragment", fragment: "sec-1" },
    })
    expect(flattened.toc[2]?.flags).toBe(TOC_FLAG_EXTERNAL_LINK)
    expect(flattened.toc[2]?.external_url).toBe("https://example.org")
    expect(flattened.linear_units.map((u) => u.cumulative_weight)).toEqual([
      0, 300,
    ])
    expect(flattened.total_weight).toBe(1000)

    const renderer = new FakeRenderer()
    renderer.page = 3
    renderer.pages = 8
    expect(computePageStats(renderer as never, "paginated", false)).toEqual({
      current: 3,
      total: 6,
    })
    expect(computePageStats(renderer as never, "scrolled", false)).toBeNull()
    expect(computePageStats(renderer as never, "paginated", true)).toBeNull()
  })

  it("ignores raw detail.cfi on relocate, emits collapsed point CFI, routes goToLocator through canonicalCfiToRange, and intercepts external-link", async () => {
    const bridge = createMockReaderBridge()
    const fakeView = createFakeView()
    const fakeBook = {
      transformTarget: new EventTarget(),
      metadata: {
        title: { en: "Book Title" },
        author: [{ name: "Alice" }],
        language: ["en"],
      },
      dir: "rtl" as const,
      rendition: { layout: "reflowable" as const },
      toc: [],
      sections: [
        { id: "OEBPS/ch0.xhtml", size: 100, cfi: "/6/2[ch0]" },
        { id: "OEBPS/ch1.xhtml", size: 200, cfi: "/6/4[ch1]" },
      ],
      resolveHref: () => ({ index: 0, anchor: () => 0 }),
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const engine = new FoliateEpubEngine({
      bridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return fakeBook
          }
        } as never,
      }),
      createView: () => fakeView as never,
    })

    const relocations: RelocationSnapshot[] = []
    const externalLinks: string[] = []
    const container = document.createElement("div")

    const instance = await engine.open({
      tabId: "tab-1",
      bookId: "book-1",
      bookHash: "hash-1",
      fallbackTitle: "Fallback",
      preloadedNavigation: {
        toc: [
          {
            parent: null,
            depth: 0,
            subtree_end: 1,
            title: "Chapter 1",
            locator: null,
            unit_index: 1,
            unit_offset: 0,
            start_progression: 0,
            flags: 0,
          },
        ],
        linear_units: [
          {
            index: 0,
            is_linear: true,
            weight: 100,
            cumulative_weight: 100,
            display_label: null,
          },
          {
            index: 1,
            is_linear: true,
            weight: 200,
            cumulative_weight: 300,
            display_label: null,
          },
        ],
        total_weight: 300,
      },
      initialLocator: undefined,
      initialStyle: DEFAULT_TEST_STYLE,
      container,
      events: {
        onRelocate: (snap) => relocations.push(snap),
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: (url) => externalLinks.push(url),
        onKeyCommand: () => {},
      },
    })

    expect(instance.metadata).toEqual({
      title: "Book Title",
      author: "Alice",
      language: "en",
      direction: "rtl",
      isFixedLayout: false,
    })

    const doc = createStrictChapterDoc()
    fakeView.dispatchEvent(
      new CustomEvent("load", { detail: { doc, index: 1 } })
    )

    const p2 = doc.getElementById("p-2")!
    const visibleRange = doc.createRange()
    visibleRange.setStart(p2.firstChild!, 0)
    visibleRange.setEnd(p2.firstChild!, 6)

    fakeView.dispatchEvent(
      new CustomEvent("relocate", {
        detail: {
          cfi: "epubcfi(/6/4!/999/BOGUS)",
          fraction: 0.45,
          section: { current: 1, total: 2 },
          range: visibleRange,
        },
      })
    )

    expect(relocations).toHaveLength(1)
    const snap = relocations[0]!
    expect(snap.locator.kind).toBe("epub")
    if (snap.locator.kind === "epub") {
      expect(snap.locator.target.kind).toBe("cfi")
      if (snap.locator.target.kind === "cfi") {
        expect(snap.locator.target.cfi).not.toBe("epubcfi(/6/4!/999/BOGUS)")
        expect(snap.locator.target.cfi).toContain("epubcfi(/6/4[ch1]!")
        expect(snap.locator.target.cfi).not.toContain(",")
      }
    }
    expect(snap.activeTocIndex).toBe(0)
    expect(snap.pageStats).toEqual({ current: 2, total: 4 })

    const targetLocator: NavigationLocator = snap.locator
    await instance.goToLocator(targetLocator)
    expect(fakeView.renderer.lastGoToTarget?.index).toBe(1)
    expect(fakeView.renderer.lastGoToTarget?.anchor?.(doc)).toBeInstanceOf(Range)

    const extEvent = new CustomEvent("external-link", {
      cancelable: true,
      detail: { a: document.createElement("a"), href_: "https://shiro.example" },
    })
    fakeView.dispatchEvent(extEvent)
    expect(extEvent.defaultPrevented).toBe(true)
    expect(externalLinks).toEqual(["https://shiro.example"])

    await instance.goLeft()
    await instance.goRight()
    expect(fakeView.goLeftCalls).toBe(1)
    expect(fakeView.goRightCalls).toBe(1)

    await instance.destroy()
    expect(fakeView.closed).toBe(true)
    expect(fakeView.removed).toBe(true)
    expect(fakeBook.destroy).toHaveBeenCalledTimes(1)
  })

  it("cleans up DOM nodes and untracked sessions on StrictMode abort while preserving reattached coordinator session", async () => {
    const baseBridge = createMockReaderBridge()
    const epubCloseSpy = vi.fn(async () => {})
    let resolveOpen!: (res: Awaited<ReturnType<typeof baseBridge.epubOpen>>) => void
    const bridge = {
      ...baseBridge,
      epubOpen: () =>
        new Promise<Awaited<ReturnType<typeof baseBridge.epubOpen>>>((resolve) => {
          resolveOpen = resolve
        }),
      epubAttachOrOpen: async (bookId: string, sessionId: string | null) => ({
        sessionId: sessionId ?? "fallback-new",
        bookId,
        fileSize: 1024,
        entries: {},
      }),
      epubClose: epubCloseSpy,
    }

    const makeEngine = (b: typeof bridge) =>
      new FoliateEpubEngine({
        bridge: b,
        loadModules: async () => ({
          View: FakeViewCtor as never,
          EPUB: class {
            async init() {
              return { sections: [], toc: [] }
            }
          } as never,
        }),
        createView: () => createFakeView() as never,
      })

    // 1. Desktop fresh open aborted before onSessionChange -> closes untracked session and cleans container
    const c1 = new AbortController()
    const container1 = document.createElement("div")
    const p1 = makeEngine(bridge).open({
      tabId: "tab-desktop-1",
      bookId: "book-1",
      bookHash: "hash-1",
      fallbackTitle: "Desktop Fresh",
      preloadedNavigation: null,
      manageSessionLifecycleInFrontend: false,
      initialLocator: undefined,
      initialStyle: DEFAULT_TEST_STYLE,
      container: container1,
      signal: c1.signal,
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
        onSessionChange: () => {},
      },
    })
    c1.abort()
    resolveOpen({
      sessionId: "sess-desktop-untracked",
      bookId: "book-1",
      fileSize: 1024,
      entries: {},
    })
    await expect(p1).rejects.toMatchObject({ name: "AbortError" })
    await Promise.resolve()
    await Promise.resolve()
    expect(container1.childElementCount).toBe(0)
    expect(epubCloseSpy).toHaveBeenCalledWith("sess-desktop-untracked")

    // 2. Desktop reattach returning existing coordinator session aborted -> preserves coordinator session
    epubCloseSpy.mockClear()
    const c2 = new AbortController()
    let resolveNav!: (nav: BookNavigationData) => void
    const bridge2 = {
      ...bridge,
      bookNavigation: () =>
        new Promise<BookNavigationData>((resolve) => {
          resolveNav = resolve
        }),
    }
    const p2 = makeEngine(bridge2).open({
      tabId: "tab-desktop-2",
      bookId: "book-1",
      bookHash: "hash-1",
      fallbackTitle: "Desktop Reattach",
      preloadedNavigation: null,
      reattachSessionId: "sess-coordinator-owned",
      manageSessionLifecycleInFrontend: false,
      initialLocator: undefined,
      initialStyle: DEFAULT_TEST_STYLE,
      container: document.createElement("div"),
      signal: c2.signal,
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
        onSessionChange: () => {},
      },
    })
    await Promise.resolve()
    c2.abort()
    resolveNav({ toc: [], linear_units: [], total_weight: 0 })
    await expect(p2).rejects.toMatchObject({ name: "AbortError" })
    await Promise.resolve()
    await Promise.resolve()
    expect(epubCloseSpy).not.toHaveBeenCalled()
  })

  it("handles mixed author metadata, non-double-wrapped fake base CFI, bad initialLocator fallback, live scroll unitOffset, and internal link history", async () => {
    const bridge = createMockReaderBridge()
    const fakeView = createFakeView()
    fakeView.resolveCFI = () => ({ index: -1, anchor: () => null })
    fakeView.renderer.scrolled = true
    fakeView.renderer.start = 600
    fakeView.renderer.viewSize = 1000

    const fakeBook = {
      transformTarget: new EventTarget(),
      metadata: {
        title: "Mixed Authors Book",
        author: ["Alice", { name: { en: "Bob" } }, { ja: "夏目漱石" }],
        language: "en",
      },
      dir: "ltr" as const,
      rendition: { layout: "reflowable" as const },
      toc: [],
      sections: [
        { id: "OEBPS/ch0.xhtml", size: 100 },
        { id: "OEBPS/ch1.xhtml", size: 200 },
      ],
      resolveHref: () => null,
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const engine = new FoliateEpubEngine({
      bridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return fakeBook
          }
        } as never,
      }),
      createView: () => fakeView as never,
    })

    const relocations: RelocationSnapshot[] = []
    const internalLinks: Array<{ href: string; before: RelocationSnapshot | null }> = []

    const instance = await engine.open({
      tabId: "tab-2",
      bookId: "book-2",
      bookHash: "hash-2",
      fallbackTitle: "Fallback",
      preloadedNavigation: {
        toc: [
          {
            parent: null,
            depth: 0,
            subtree_end: 1,
            title: "Section 0 Start",
            locator: null,
            unit_index: 0,
            unit_offset: 0,
            start_progression: 0,
            flags: 0,
          },
          {
            parent: null,
            depth: 0,
            subtree_end: 2,
            title: "Section 0 Mid",
            locator: null,
            unit_index: 0,
            unit_offset: 0.5,
            start_progression: 0.25,
            flags: 0,
          },
        ],
        linear_units: [
          {
            index: 0,
            is_linear: true,
            weight: 100,
            cumulative_weight: 100,
            display_label: null,
          },
          {
            index: 1,
            is_linear: true,
            weight: 200,
            cumulative_weight: 300,
            display_label: null,
          },
        ],
        total_weight: 300,
      },
      initialLocator: {
        kind: "epub",
        spine_index: null,
        href: "missing.xhtml",
        target: {
          kind: "cfi",
          cfi: "epubcfi(/6/999!/4)",
        },
      },
      initialStyle: DEFAULT_TEST_STYLE,
      container: document.createElement("div"),
      events: {
        onRelocate: (snap) => relocations.push(snap),
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onInternalLink: (href, before) => internalLinks.push({ href, before }),
        onKeyCommand: () => {},
      },
    })

    expect(instance.metadata.author).toBe("Alice, Bob, 夏目漱石")
    expect(fakeView.initOptions).toEqual({ showTextStart: true })

    const doc = createStrictChapterDoc()
    fakeView.dispatchEvent(new CustomEvent("load", { detail: { doc, index: 0 } }))
    const p1 = doc.getElementById("p-1")!
    const visibleRange = doc.createRange()
    visibleRange.setStart(p1.firstChild!, 0)
    visibleRange.setEnd(p1.firstChild!, 4)

    fakeView.dispatchEvent(
      new CustomEvent("relocate", {
        detail: {
          fraction: 0.2,
          section: { current: 0, total: 2 },
          range: visibleRange,
        },
      })
    )

    expect(relocations).toHaveLength(1)
    if (relocations[0]!.locator.kind === "epub") {
      expect(relocations[0]!.locator.target.kind).toBe("cfi")
      if (relocations[0]!.locator.target.kind === "cfi") {
        expect(relocations[0]!.locator.target.cfi).toMatch(/^epubcfi\(\/6\/2!/)
        expect(relocations[0]!.locator.target.cfi).not.toContain("epubcfi(epubcfi(")
      }
    }
    expect(relocations[0]!.activeTocIndex).toBe(1)

    fakeView.dispatchEvent(
      new CustomEvent("link", {
        detail: { a: document.createElement("a"), href: "#footnote-1" },
      })
    )
    expect(internalLinks).toHaveLength(1)
    expect(internalLinks[0]!.href).toBe("#footnote-1")
    expect(internalLinks[0]!.before).toEqual(relocations[0])

    await instance.destroy()
  })

  it("uses iframe-realm FontFace with variable weight descriptors, guards stale async loads, replaces same-family fonts, and triggers render", async () => {
    const baseBridge = createMockReaderBridge()
    let resolveFontA!: (buf: ArrayBuffer) => void
    const bridge = {
      ...baseBridge,
      readerReadCustomFont: vi.fn((fontId: string) => {
        if (fontId === "font-a") {
          return new Promise<ArrayBuffer>((resolve) => {
            resolveFontA = resolve
          })
        }
        return Promise.resolve(new Uint8Array([1, 2, 3, 4]).buffer)
      }),
    }

    const fakeView = createFakeView()
    const fakeBook = {
      transformTarget: new EventTarget(),
      metadata: { title: "Font Test", language: "en" },
      dir: "ltr" as const,
      rendition: { layout: "reflowable" as const },
      toc: [],
      sections: [{ id: "OEBPS/ch0.xhtml", size: 100 }],
      resolveHref: () => null,
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const engine = new FoliateEpubEngine({
      bridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return fakeBook
          }
        } as never,
      }),
      createView: () => fakeView as never,
    })

    const styleWithFont = (fontId: string, family: string): CompiledReaderStyle => ({
      ...DEFAULT_TEST_STYLE,
      usesFontFaceFallback: true,
      customFontFace: {
        fontId,
        family,
        url: `shiro-font://localhost/font/${fontId}`,
        format: "ttf",
      },
    })

    const instance = await engine.open({
      tabId: "tab-font",
      bookId: "book-font",
      bookHash: "hash-font",
      fallbackTitle: "Font Test",
      preloadedNavigation: null,
      initialLocator: undefined,
      initialStyle: styleWithFont("font-a", "SharedFamily"),
      container: document.createElement("div"),
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
      },
    })

    const doc = createStrictChapterDoc()
    const constructed: Array<{
      family: string
      descriptors?: FontFaceDescriptors | undefined
    }> = []
    class FakeIframeFontFace {
      readonly family: string
      readonly descriptors?: FontFaceDescriptors | undefined
      constructor(
        family: string,
        _source: BufferSource | string,
        descriptors?: FontFaceDescriptors | undefined
      ) {
        this.family = family
        this.descriptors = descriptors
        constructed.push({ family, descriptors })
      }
      async load() {
        return this
      }
    }
    const addedFaces = new Set<FakeIframeFontFace>()
    Object.defineProperty(doc, "fonts", {
      value: {
        add: vi.fn((face: FakeIframeFontFace) => {
          addedFaces.add(face)
        }),
        delete: vi.fn((face: FakeIframeFontFace) => {
          addedFaces.delete(face)
        }),
      },
    })
    Object.defineProperty(doc, "defaultView", {
      value: {
        FontFace: FakeIframeFontFace,
        frameElement: null,
        getSelection: () => null,
      },
    })

    fakeView.dispatchEvent(new CustomEvent("load", { detail: { doc, index: 0 } }))
    instance.applyStyle(styleWithFont("font-b", "SharedFamily"))

    resolveFontA(new Uint8Array([9, 9]).buffer)
    await new Promise((r) => setTimeout(r, 0))

    expect(constructed).toHaveLength(1)
    expect(constructed[0]).toEqual({
      family: '"SharedFamily"',
      descriptors: { weight: "100 900", style: "normal" },
    })
    expect(addedFaces.size).toBe(1)
    expect(fakeView.renderer.renderCalls).toBeGreaterThanOrEqual(1)

    instance.applyStyle(styleWithFont("font-c", "SharedFamily"))
    await new Promise((r) => setTimeout(r, 0))
    expect(constructed).toHaveLength(2)
    expect(addedFaces.size).toBe(1)

    instance.applyStyle(styleWithFont("font-d", '123-Test"Font'))
    await new Promise((r) => setTimeout(r, 0))
    expect(constructed[2]?.family).toBe('"123-Test\\"Font"')

    await instance.destroy()
  })

  it("hydrates external TOC URLs from foliate book.toc when backend BookNavigation sets TOC_FLAG_EXTERNAL_LINK", async () => {
    const baseBridge = createMockReaderBridge()
    const fakeView = createFakeView()
    const fakeBook = {
      metadata: { title: "Ext Book", language: "en" },
      dir: "ltr" as const,
      sections: [{ id: "OEBPS/ch0.xhtml", cfi: "/6/2", size: 500 }],
      toc: [
        { label: "Chapter 1", href: "OEBPS/ch0.xhtml" },
        { label: "Author Website", href: "https://example.org/author" },
      ],
      resolveHref: () => ({ index: 0, anchor: () => null }),
      isExternal: (href: string) => /^https?:\/\//i.test(href),
      destroy: vi.fn(),
    }

    const engine = new FoliateEpubEngine({
      bridge: baseBridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return fakeBook
          }
        } as never,
      }),
      createView: () => fakeView as never,
    })

    const instance = await engine.open({
      tabId: "tab-ext",
      bookId: "book-ext",
      bookHash: "hash-ext",
      fallbackTitle: "Ext Book",
      preloadedNavigation: {
        toc: [
          {
            parent: null,
            depth: 0,
            subtree_end: 1,
            title: "Chapter 1",
            locator: {
              kind: "epub",
              spine_index: 0,
              href: "OEBPS/ch0.xhtml",
              target: { kind: "start" },
            },
            unit_index: 0,
            unit_offset: 0,
            start_progression: 0,
            flags: 0,
          },
          {
            parent: null,
            depth: 0,
            subtree_end: 2,
            title: "Author Website",
            locator: null,
            unit_index: null,
            unit_offset: 0,
            start_progression: null,
            flags: TOC_FLAG_EXTERNAL_LINK,
          },
        ],
        linear_units: [
          {
            index: 0,
            is_linear: true,
            weight: 500,
            cumulative_weight: 0,
            display_label: "OEBPS/ch0.xhtml",
          },
        ],
        total_weight: 500,
      },
      initialLocator: undefined,
      initialStyle: DEFAULT_TEST_STYLE,
      container: document.createElement("div"),
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
      },
    })

    expect(instance.navigation.toc[1]?.external_url).toBe(
      "https://example.org/author"
    )
    await instance.destroy()
  })

  it("skips non-linear spine sections on boundary switch, strips inline publisher backgrounds on reflowable sections, and reattaches on seamlessScroll exit", async () => {
    const baseBridge = createMockReaderBridge()
    const view = createFakeView()
    view.renderer.scrolled = true
    view.renderer.start = 500
    view.renderer.size = 400
    view.renderer.end = 900
    view.renderer.viewSize = 900

    const goToCalls: Array<{ index: number; anchorResult: unknown }> = []
    const origGoTo = view.renderer.goTo.bind(view.renderer)
    view.renderer.goTo = async (target: {
      index: number
      anchor?: ((doc: Document) => Range | Element | number | null) | undefined
    }) => {
      goToCalls.push({
        index: target.index,
        anchorResult: target.anchor?.(document),
      })
      await origGoTo(target)
    }

    const styledXhtml = `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" style="background: rgb(228, 222, 204) !important;">
  <body bgcolor="#f9f9f9" background="old.jpg" style="background: rgb(228, 222, 204) url('old-paper.jpg') !important; color: #111;">
    <p id="p-bg" style="background-color: rgb(123, 190, 238) !important; background-image: url('bg.png'); margin-top: 4px;">Text</p>
    <p id="p-attr" bgcolor="#f9f9f9" background="bg2.png">Legacy attr</p>
    <hr id="hr-keep" style="background-color: rgb(153, 153, 153);" />
    <img id="img-keep" alt="x" style="background-color: rgb(255, 255, 255);" />
  </body>
</html>`
    const sectionDoc = new DOMParser().parseFromString(
      styledXhtml,
      "application/xhtml+xml"
    )
    view.renderer.docs = [{ index: 0, doc: sectionDoc }]

    const book = {
      transformTarget: new EventTarget(),
      metadata: { title: "Scroll & Bg Book", language: "zh" },
      dir: "ltr" as const,
      rendition: { layout: "reflowable" as const },
      toc: [],
      sections: [
        { id: "OEBPS/ch0.xhtml", size: 100, cfi: "/6/2!", linear: null },
        { id: "OEBPS/notes.xhtml", size: 50, cfi: "/6/4!", linear: "no" },
        { id: "OEBPS/ch1.xhtml", size: 200, cfi: "/6/6!", linear: null },
      ],
      resolveHref: () => ({ index: 0, anchor: () => 0 }),
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const fakeContinuous = {
      scrolled: true,
      render: vi.fn(),
      setStyles: vi.fn(),
      applyLayout: vi.fn(),
      goTo: vi.fn().mockResolvedValue(undefined),
      goToFraction: vi.fn().mockResolvedValue(undefined),
      scrollByPage: vi.fn().mockResolvedValue(undefined),
      getContents: vi.fn(() => []),
      destroy: vi.fn(),
    }

    let nowMs = 1000
    const engine = new FoliateEpubEngine({
      bridge: baseBridge,
      now: () => nowMs,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return book
          }
        } as never,
      }),
      createView: () => view as never,
      createContinuousRenderer: () => fakeContinuous as never,
    })

    const scrolledStyle: CompiledReaderStyle = {
      ...DEFAULT_TEST_STYLE,
      paginatorAttributes: {
        ...DEFAULT_TEST_STYLE.paginatorAttributes,
        flow: "scrolled",
      },
      seamlessScroll: false,
    }

    const instance = await engine.open({
      tabId: "tab-scroll-bg",
      bookId: "book-scroll-bg",
      bookHash: "hash-scroll-bg",
      fallbackTitle: "Scroll & Bg Book",
      preloadedNavigation: null,
      initialLocator: undefined,
      initialStyle: scrolledStyle,
      container: document.createElement("div"),
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
      },
    })

    view.dispatchEvent(
      new CustomEvent("load", { detail: { doc: sectionDoc, index: 0 } })
    )
    expect(sectionDoc.documentElement.style.getPropertyValue("background")).toBe("")
    expect(sectionDoc.body.style.getPropertyValue("background")).toBe("")
    expect(sectionDoc.body.getAttribute("bgcolor")).toBeNull()
    expect(sectionDoc.body.getAttribute("background")).toBeNull()
    expect(sectionDoc.body.style.color).toBeTruthy()
    const pEl = sectionDoc.getElementById("p-bg") as HTMLElement
    expect(pEl.style.backgroundColor).toBe("")
    expect(pEl.style.marginTop).toBe("4px")
    const pAttrEl = sectionDoc.getElementById("p-attr") as HTMLElement
    expect(pAttrEl.getAttribute("bgcolor")).toBeNull()
    expect(pAttrEl.getAttribute("background")).toBeNull()
    expect(
      (sectionDoc.getElementById("hr-keep") as HTMLElement).style.backgroundColor
    ).toBe("rgb(153, 153, 153)")
    expect(
      (sectionDoc.getElementById("img-keep") as HTMLElement).style.backgroundColor
    ).toBe("rgb(255, 255, 255)")

    view.dispatchEvent(
      new CustomEvent("relocate", {
        detail: {
          cfi: "/6/2!",
          fraction: 0.95,
          section: { current: 0, total: 3 },
        },
      })
    )

    // Boundary overscroll skips linear="no" section 1 -> goes directly to section 2
    nowMs += 300
    sectionDoc.dispatchEvent(
      new WheelEvent("wheel", { deltaY: 100, cancelable: true })
    )
    await vi.waitFor(() => {
      expect(goToCalls).toEqual([{ index: 2, anchorResult: 0 }])
    })

    // Enter & exit seamlessScroll -> reattaches and cleans reused sectionDoc
    instance.applyStyle({ ...scrolledStyle, seamlessScroll: true })
    await vi.waitFor(() => {
      expect(fakeContinuous.goTo).toHaveBeenCalledWith(
        expect.objectContaining({ index: 0 })
      )
    })
    expect(view.style.display).toBe("none")

    sectionDoc.body.style.setProperty("background", "rgb(228, 222, 204)", "important")
    instance.applyStyle(scrolledStyle)
    await vi.waitFor(() => {
      expect(fakeContinuous.destroy).toHaveBeenCalledTimes(1)
      expect(sectionDoc.body.style.getPropertyValue("background")).toBe("")
    })
    expect(view.style.display).toBe("block")

    await instance.destroy()
  })

  it("promotes pre-paginated spine items to fixed-layout capabilities, suppresses reflow attributes, collapses Unicode TOC whitespace, and extracts EPUB3 footnotes", async () => {
    expect(collapseUnicodeWhitespace("  第一章\u00a0\u3000引言\u2002 ")).toBe(
      "第一章 引言"
    )

    const baseBridge = createMockReaderBridge()
    const notesXhtml = `<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops">
  <body>
    <aside id="fn-1" epub:type="footnote">
      <p>Footnote body text. <a epub:type="backlink" href="ch0.xhtml#ref-1">↩</a></p>
    </aside>
  </body>
</html>`

    const bridge: typeof baseBridge = {
      ...baseBridge,
      async epubOpen(bookId) {
        const opened = await baseBridge.epubOpen(bookId)
        return {
          ...opened,
          entries: {
            ...opened.entries,
            "OEBPS/notes.xhtml": notesXhtml.length,
          },
        }
      },
      async epubReadEntry(sessionId, path) {
        if (path === "OEBPS/notes.xhtml") {
          return new TextEncoder().encode(notesXhtml).buffer
        }
        return baseBridge.epubReadEntry(sessionId, path)
      },
    }

    const view = createFakeView()
    const book = {
      transformTarget: new EventTarget(),
      metadata: { title: "Compat Book", language: "ja" },
      dir: "rtl" as const,
      rendition: {},
      resources: {
        manifest: [
          { id: "c0", href: "OEBPS/ch1.xhtml", mediaType: "application/xhtml+xml" },
          { id: "n1", href: "OEBPS/notes.xhtml", mediaType: "application/xhtml+xml" },
        ],
        spine: [
          { idref: "c0", linear: "yes", properties: ["rendition:layout-pre-paginated"] },
          { idref: "n1", linear: "yes", properties: ["rendition:layout-pre-paginated"] },
        ],
      },
      toc: [{ label: "Preface\u00a0\u30001", href: "OEBPS/ch1.xhtml" }],
      sections: [
        { id: "OEBPS/ch1.xhtml", size: 100, cfi: "/6/2!", linear: "yes", createDocument: vi.fn() },
        { id: "OEBPS/notes.xhtml", size: 100, cfi: "/6/4!", linear: "yes", createDocument: vi.fn() },
      ],
      resolveHref: (href: string) => {
        if (href.startsWith("OEBPS/notes.xhtml")) {
          const frag = href.split("#")[1] ?? ""
          return {
            index: 1,
            anchor: (doc: Document) => (frag ? doc.getElementById(frag) : 0),
          }
        }
        return { index: 0, anchor: () => 0 }
      },
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const footnotes: Array<{ readonly text: string; readonly kind: string; readonly html: string }> = []
    const engine = new FoliateEpubEngine({
      bridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return book
          }
        } as never,
      }),
      createView: () => view as never,
    })

    const instance = await engine.open({
      tabId: "t-compat",
      bookId: "b-compat",
      bookHash: "d".repeat(64),
      fallbackTitle: "Fallback",
      preloadedNavigation: null,
      initialLocator: undefined,
      initialStyle: DEFAULT_TEST_STYLE,
      container: document.createElement("div"),
      events: {
        onRelocate: vi.fn(),
        onSelectionChange: vi.fn(),
        onViewportTap: vi.fn(),
        onExternalLink: vi.fn(),
        onFootnote: (fn) => footnotes.push(fn),
        onKeyCommand: vi.fn(),
      },
    })

    expect(instance.metadata.isFixedLayout).toBe(true)
    expect(instance.metadata.direction).toBe("rtl")
    expect(instance.capabilities).toEqual({
      supportsReflowTypography: false,
      supportsPublisherStyleOverride: false,
      supportsFlowSwitch: false,
      supportsColumnSwitch: false,
      supportsTextSelection: true,
      supportsToc: true,
      supportsFixedZoom: true,
    })
    expect(view.renderer.getAttribute("flow")).toBeNull()
    expect(view.renderer.getAttribute("max-column-count")).toBeNull()
    expect(view.renderer.getAttribute("zoom")).toBe("fit-page")
    instance.setFixedZoom?.(1.5)
    expect(view.renderer.getAttribute("zoom")).toBe("1.5")
    expect(instance.getFixedZoom?.()).toBe(1.5)

    expect(book.toc[0]?.label).toBe("Preface 1")

    const linkHost = document.createElement("div")
    linkHost.innerHTML = '<a id="ref-1" epub:type="noteref" href="notes.xhtml#fn-1">1</a>'
    const anchor = linkHost.querySelector("a")!
    const linkEvent = new CustomEvent("link", {
      cancelable: true,
      detail: { a: anchor, href: "OEBPS/notes.xhtml#fn-1" },
    })
    view.dispatchEvent(linkEvent)
    expect(linkEvent.defaultPrevented).toBe(true)

    await vi.waitFor(() => {
      expect(footnotes).toHaveLength(1)
    })
    expect(footnotes[0]?.kind).toBe("footnote")
    expect(footnotes[0]?.text).toContain("Footnote body text.")
    expect(footnotes[0]?.html).not.toContain("backlink")

    await instance.destroy()
  })

  it("detects EPUB surface in default theme, preserves descendant inline backgrounds, syncs iframe color-scheme, and round-trips preset <-> default without losing detected surface", async () => {
    const baseBridge = createMockReaderBridge()
    const view = createFakeView()

    const attachFakeFrame = (doc: Document, frame: HTMLIFrameElement) => {
      Object.defineProperty(doc, "defaultView", {
        value: {
          frameElement: frame,
          getComputedStyle: (el: Element) => getComputedStyle(el),
          getSelection: () => null,
        },
        configurable: true,
      })
    }

    const solidDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml" style="background: #ffffff !important;">
        <body style="background-color: #e4decc !important; color: #2b2620;">
          <p id="callout" style="background-color: rgb(123, 190, 238) !important; margin-top: 6px;">Note</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    const solidFrame = document.createElement("iframe")
    attachFakeFrame(solidDoc, solidFrame)

    const texturedDarkDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #16181d; background-image: url('blob:http://localhost/dark-tex'); color: #e2e8f0;">
          <p id="dark-p">Dark textured</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    const texturedFrame = document.createElement("iframe")
    attachFakeFrame(texturedDarkDoc, texturedFrame)

    const book = {
      transformTarget: new EventTarget(),
      metadata: { title: "Default Surface Book", language: "en" },
      dir: "ltr" as const,
      rendition: { layout: "reflowable" as const },
      toc: [],
      sections: [
        { id: "OEBPS/ch0.xhtml", size: 100, cfi: "/6/2!", linear: null },
        { id: "OEBPS/ch1.xhtml", size: 100, cfi: "/6/4!", linear: null },
      ],
      resolveHref: () => ({ index: 0, anchor: () => 0 }),
      isExternal: () => false,
      destroy: vi.fn(),
    }

    const engine = new FoliateEpubEngine({
      bridge: baseBridge,
      loadModules: async () => ({
        View: FakeViewCtor as never,
        EPUB: class {
          async init() {
            return book
          }
        } as never,
      }),
      createView: () => view as never,
    })

    const baseProfile = getDefaultReaderProfile(false)
    const defaultStyle = compileReaderStyle(
      baseProfile,
      [],
      "shiro-font://localhost/font/",
      false,
      1024
    )
    const sepiaStyle = compileReaderStyle(
      { ...baseProfile, appearance: { surface: "sepia_warm" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1024
    )
    const nightStyle = compileReaderStyle(
      { ...baseProfile, appearance: { surface: "night_dark" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1024
    )

    const detectedEvents: Array<DetectedDocumentSurface | null> = []
    const instance = await engine.open({
      tabId: "tab-default-surface",
      bookId: "book-default-surface",
      bookHash: "e".repeat(64),
      fallbackTitle: "Default Surface Book",
      preloadedNavigation: null,
      initialLocator: undefined,
      initialStyle: defaultStyle,
      container: document.createElement("div"),
      events: {
        onRelocate: () => {},
        onSelectionChange: () => {},
        onViewportTap: () => {},
        onExternalLink: () => {},
        onKeyCommand: () => {},
        onDocumentSurfaceChange: (s) => detectedEvents.push(s),
      },
    })

    view.renderer.docs = [{ index: 0, doc: solidDoc }]
    view.dispatchEvent(
      new CustomEvent("load", { detail: { doc: solidDoc, index: 0 } })
    )

    expect(detectedEvents.at(-1)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#e4decc",
      backgroundImage: null,
      isDark: false,
      foregroundColorHex: "#2b2620",
    })
    expect(solidFrame.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect(solidFrame.style.colorScheme).toBe("light")
    expect(solidDoc.documentElement.style.colorScheme).toBe("light")
    expect(solidDoc.documentElement.style.getPropertyValue("background")).toBe("")
    expect(solidDoc.body.style.getPropertyValue("background-color")).toBe("")
    const callout = solidDoc.getElementById("callout") as HTMLElement
    expect(callout.style.backgroundColor).toBe("rgb(123, 190, 238)")

    // Switch default -> sepia_warm -> default -> night_dark -> default
    instance.applyStyle(sepiaStyle)
    expect(solidFrame.style.backgroundColor).toBe("rgb(246, 239, 226)")
    expect(callout.style.backgroundColor).toBe("")

    instance.applyStyle(defaultStyle)
    expect(solidFrame.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect(callout.style.backgroundColor).toBe("rgb(123, 190, 238)")

    instance.applyStyle(nightStyle)
    expect(solidFrame.style.backgroundColor).toBe("rgb(28, 29, 33)")
    expect(solidFrame.style.colorScheme).toBe("dark")
    expect(callout.style.backgroundColor).toBe("")

    instance.applyStyle(defaultStyle)
    expect(solidFrame.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect(solidFrame.style.colorScheme).toBe("light")
    expect(callout.style.backgroundColor).toBe("rgb(123, 190, 238)")

    // Textured dark chapter makes iframe transparent with matching dark color-scheme
    view.renderer.docs = [{ index: 1, doc: texturedDarkDoc }]
    view.dispatchEvent(
      new CustomEvent("load", { detail: { doc: texturedDarkDoc, index: 1 } })
    )
    expect(detectedEvents.at(-1)).toMatchObject({
      hasPublisherBackground: true,
      backgroundColorHex: "#16181d",
      backgroundImage: 'url("blob:http://localhost/dark-tex")',
      isDark: true,
    })
    expect(texturedFrame.style.backgroundColor).toBe("transparent")
    expect(texturedFrame.style.colorScheme).toBe("dark")
    expect(texturedDarkDoc.documentElement.style.colorScheme).toBe("dark")

    await instance.destroy()
  })
})
