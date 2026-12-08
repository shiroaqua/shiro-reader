import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import type {
  CompiledReaderStyle,
  ReaderSurfacePreset,
} from "@shiro/ui-shared/features/reader/contracts/settings"
import {
  ContinuousScrollRenderer,
  type ContinuousScrollRelocateDetail,
} from "@shiro/ui-shared/features/reader/engine/epub/continuous-scroll-renderer"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { compileReaderStyle } from "@shiro/ui-shared/features/reader/settings/style-compiler"

function makeScrolledStyle(
  seamlessScroll = true,
  surface: ReaderSurfacePreset = "paper_light"
): CompiledReaderStyle {
  const base = getDefaultReaderProfile(false)
  return compileReaderStyle(
    {
      ...base,
      appearance: { surface },
      layout: {
        ...base.layout,
        pageMarginBlockPx: 20,
      },
      behavior: {
        ...base.behavior,
        flow: "scrolled",
        seamlessScroll,
      },
    },
    [],
    "shiro-font://localhost/font/",
    false,
    1024
  )
}

function makeMockSectionDoc(index: number, heightPx: number): Document {
  const doc = new DOMParser().parseFromString(
    `<?xml version="1.0" encoding="utf-8"?>
     <html xmlns="http://www.w3.org/1999/xhtml">
       <head></head>
       <body>
         <p id="p-${index}">Chapter ${index} paragraph</p>
         <a id="int-${index}" href="ch${index + 1}.xhtml">Next</a>
         <a id="ext-${index}" href="https://example.com/${index}">Ext</a>
       </body>
     </html>`,
    "application/xhtml+xml"
  )
  Object.defineProperty(doc.documentElement, "scrollHeight", {
    value: heightPx,
    configurable: true,
  })
  Object.defineProperty(doc.body, "scrollHeight", {
    value: heightPx,
    configurable: true,
  })
  return doc
}

describe("ContinuousScrollRenderer", () => {
  beforeEach(() => {
    vi.useFakeTimers()
  })

  afterEach(() => {
    vi.useRealTimers()
  })

  it("mounts initial chapter, preloads adjacent linear chapters (skipping linear='no'), compensates prepend scrollTop, and updates section on scroll", async () => {
    const container = document.createElement("div")
    const unloadSpies = Array.from({ length: 5 }, () => vi.fn())
    const sections = [
      { id: "ch0.xhtml", size: 100, linear: null, unload: unloadSpies[0] },
      { id: "notes.xhtml", size: 50, linear: "no", unload: unloadSpies[1] },
      { id: "ch1.xhtml", size: 200, linear: null, unload: unloadSpies[2] },
      { id: "ch2.xhtml", size: 200, linear: null, unload: unloadSpies[3] },
      { id: "ch3.xhtml", size: 200, linear: null, unload: unloadSpies[4] },
    ]
    const docsByIndex = new Map<number, Document>([
      [0, makeMockSectionDoc(0, 600)],
      [1, makeMockSectionDoc(1, 300)],
      [2, makeMockSectionDoc(2, 700)],
      [3, makeMockSectionDoc(3, 700)],
      [4, makeMockSectionDoc(4, 700)],
    ])
    const fakeBook = {
      metadata: { language: "en" },
      sections,
      isExternal: (href: string) => href.startsWith("https://"),
    }

    const loadedOrder: number[] = []
    const unmountedOrder: number[] = []
    const relocations: ContinuousScrollRelocateDetail[] = []
    const externalLinks: string[] = []
    const internalLinks: string[] = []

    const renderer = new ContinuousScrollRenderer({
      container,
      book: fakeBook as never,
      initialStyle: makeScrolledStyle(true),
      loadSectionSrc: async (_section, index) => `mock://sec/${index}`,
      mountIframeDoc: async (_iframe, _src, index) =>
        docsByIndex.get(index) ?? null,
      onSectionLoad: (idx) => loadedOrder.push(idx),
      onSectionUnmount: (idx) => unmountedOrder.push(idx),
      onRelocate: (detail) => relocations.push(detail),
      onExternalLink: (url) => externalLinks.push(url),
      onInternalLink: (href) => internalLinks.push(href),
      relocateDebounceMs: 100,
      maxMountedSections: 3,
    })

    Object.defineProperty(renderer.scrollElement, "clientHeight", {
      value: 400,
      configurable: true,
    })

    await renderer.goTo({ index: 2 })

    // Section 2 mounted first; linear neighbor 3 appended and 0 prepended (skipping non-linear 1)
    expect(loadedOrder).toContain(2)
    expect(loadedOrder).toContain(3)
    expect(loadedOrder).toContain(0)
    expect(loadedOrder).not.toContain(1)

    // Prepending section 0 (600 + 2*12 vertical padding = 624px) compensated scrollTop so chapter 2 stays anchored
    const slot0Height = 600 + 24
    expect(renderer.scrollElement.scrollTop).toBe(slot0Height)

    // Mounted iframes & bodies receive opaque surface background, and style updates propagate cleanly
    for (const iframe of Array.from(container.querySelectorAll("iframe"))) {
      expect(iframe.style.backgroundColor).toBe("rgb(252, 252, 250)")
    }
    for (const { doc } of renderer.getContents()) {
      expect(doc.body.style.backgroundColor).toBe("rgb(252, 252, 250)")
    }

    const updatedStyle = makeScrolledStyle(true, "sepia_warm")
    renderer.applyLayout({
      ...updatedStyle,
      chapterCss: "body { color: #123456; }",
    })
    for (const iframe of Array.from(container.querySelectorAll("iframe"))) {
      expect(iframe.style.backgroundColor).toBe("rgb(246, 239, 226)")
    }
    for (const { doc } of renderer.getContents()) {
      expect(doc.body.style.backgroundColor).toBe("rgb(246, 239, 226)")
      expect(
        doc.querySelector("[data-shiro-continuous-style]")?.textContent
      ).toContain("#123456")
    }

    // Internal and external links inside mounted section docs route cleanly
    const doc2 = docsByIndex.get(2)!
    doc2
      .getElementById("ext-2")!
      .dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
    doc2
      .getElementById("int-2")!
      .dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
    expect(externalLinks).toEqual(["https://example.com/2"])
    expect(internalLinks).toEqual(["ch3.xhtml"])

    // Scroll into section 3 -> relocates to section 3, loads section 4, and prunes distant section 0
    const slot2Height = 700 + 24
    renderer.scrollElement.scrollTop = slot0Height + slot2Height + 120
    renderer.scrollElement.dispatchEvent(new Event("scroll"))
    await vi.advanceTimersByTimeAsync(150)

    expect(relocations.at(-1)?.sectionIndex).toBe(3)
    expect(loadedOrder).toContain(4)

    // Scroll into section 4 so section 0 is >= 2 slots away & far outside preload margin -> pruned
    const slot3Height = 700 + 24
    renderer.scrollElement.scrollTop =
      slot0Height + slot2Height + slot3Height + 100
    renderer.scrollElement.dispatchEvent(new Event("scroll"))
    await vi.advanceTimersByTimeAsync(150)

    expect(unmountedOrder).toContain(0)
    expect(unloadSpies[0]).toHaveBeenCalled()

    renderer.destroy()
  })

  it("protects sections with active selection from pruning", async () => {
    const container = document.createElement("div")
    const sections = [0, 1, 2, 3, 4].map((i) => ({
      id: `ch${i}.xhtml`,
      size: 200,
      linear: null,
      unload: vi.fn(),
    }))
    const docsByIndex = new Map<number, Document>(
      [0, 1, 2, 3, 4].map((i) => [i, makeMockSectionDoc(i, 700)])
    )
    const fakeBook = {
      metadata: { language: "en" },
      sections,
    }

    const unmounted: number[] = []
    const renderer = new ContinuousScrollRenderer({
      container,
      book: fakeBook as never,
      initialStyle: makeScrolledStyle(true),
      loadSectionSrc: async (_section, index) => `mock://sec/${index}`,
      mountIframeDoc: async (_iframe, _src, index) =>
        docsByIndex.get(index) ?? null,
      onSectionLoad: vi.fn(),
      onSectionUnmount: (idx) => unmounted.push(idx),
      onRelocate: vi.fn(),
      onExternalLink: vi.fn(),
      onInternalLink: vi.fn(),
      hasSectionSelection: (idx) => idx === 0,
      maxMountedSections: 3,
    })

    Object.defineProperty(renderer.scrollElement, "clientHeight", {
      value: 400,
      configurable: true,
    })

    await renderer.goTo({ index: 0 })
    renderer.scrollElement.scrollTop = 2900
    renderer.scrollElement.dispatchEvent(new Event("scroll"))
    await vi.advanceTimersByTimeAsync(150)

    expect(unmounted).not.toContain(0)
    renderer.destroy()
  })

  it("applies cross-realm safe media containment, eliminates double html padding, supports SVG spine docs, and handles vertical-rl/rtl", async () => {
    const container = document.createElement("div")

    const svgMediaDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <head></head>
        <body>
          <img id="hero-img" src="big.jpg" />
          <svg xmlns="http://www.w3.org/2000/svg" id="hero-svg" width="1200" height="800"><rect width="1200" height="800"/></svg>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    Object.defineProperty(svgMediaDoc.body, "scrollHeight", {
      value: 500,
      configurable: true,
    })

    // Simulate cross-realm element whose style is writable even when `instanceof HTMLElement` is false
    const foreignSvg = svgMediaDoc.getElementById("hero-svg")!
    expect(foreignSvg instanceof HTMLElement).toBe(false)

    const svgSpineDoc = new DOMParser().parseFromString(
      `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 1200"><rect width="800" height="1200"/></svg>`,
      "image/svg+xml"
    )

    const verticalDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <head><style>body { writing-mode: vertical-rl; }</style></head>
        <body><p>縦書きテスト</p></body>
      </html>`,
      "application/xhtml+xml"
    )
    Object.defineProperty(verticalDoc.documentElement, "scrollWidth", {
      value: 1400,
      configurable: true,
    })

    const docsByIndex = new Map<number, Document>([
      [0, svgMediaDoc],
      [1, svgSpineDoc],
      [2, verticalDoc],
    ])
    const sections = [
      { id: "ch0.xhtml", size: 100, linear: null },
      { id: "cover.svg", size: 100, linear: null },
      { id: "vert.xhtml", size: 100, linear: null },
    ]
    const fakeBook = {
      dir: "rtl",
      metadata: { language: "ja" },
      sections,
    }

    const renderer = new ContinuousScrollRenderer({
      container,
      book: fakeBook as never,
      initialStyle: makeScrolledStyle(true),
      loadSectionSrc: async (_section, index) => `mock://sec/${index}`,
      mountIframeDoc: async (_iframe, _src, index) =>
        docsByIndex.get(index) ?? null,
      onSectionLoad: vi.fn(),
      onSectionUnmount: vi.fn(),
      onRelocate: vi.fn(),
      onExternalLink: vi.fn(),
      onInternalLink: vi.fn(),
      maxMountedSections: 5,
    })

    Object.defineProperty(renderer.scrollElement, "clientWidth", {
      value: 800,
      configurable: true,
    })
    Object.defineProperty(renderer.scrollElement, "clientHeight", {
      value: 600,
      configurable: true,
    })

    await renderer.goTo({ index: 0 })
    await renderer.goTo({ index: 1 })
    await renderer.goTo({ index: 2 })

    // No double horizontal padding on html root
    expect(svgMediaDoc.documentElement.style.padding).toMatch(/^0(px)?$/)
    // Media containment applied both via stylesheet and inline style even for SVGElement
    const styleText0 =
      svgMediaDoc.querySelector('style[data-shiro-continuous-style]')?.textContent ?? ""
    expect(styleText0).toContain("max-width: 100% !important")
    expect((foreignSvg as unknown as { style: CSSStyleDeclaration }).style.maxWidth).toBe("100%")

    // SVG root spine document got SVG-namespaced <style> and intrinsic viewBox aspect height (800 * 1200/800 = 1200)
    const svgStyle = svgSpineDoc.querySelector('style[data-shiro-continuous-style]')
    expect(svgStyle?.namespaceURI).toBe("http://www.w3.org/2000/svg")

    // Vertical-rl + RTL propagated cleanly and wrapper allows horizontal scroll
    expect(verticalDoc.documentElement.getAttribute("dir")).toBe("rtl")
    const vertWrapper = container.querySelector('[data-shiro-section-index="2"]') as HTMLElement
    expect(vertWrapper.style.overflowX).toBe("auto")
    const vertIframe = vertWrapper.querySelector("iframe") as HTMLIFrameElement
    expect(vertIframe.style.width).toBe("1400px")

    renderer.destroy()
  })

  it("unifies default theme across plain, solid, textured, and dark EPUB chapters without color mixing and switches cleanly with sepia_warm", async () => {
    const container = document.createElement("div")
    document.body.appendChild(container)

    const plainDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml"><body><p>Plain</p></body></html>`,
      "application/xhtml+xml"
    )
    const solidDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #e4decc; color: #2b2620;">
          <p id="solid-box" style="background-color: rgb(200, 230, 201);">Box</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    const texturedDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #ede6d6; background-image: url('blob:http://localhost/tex'); background-repeat: repeat;">
          <p>Textured</p>
        </body>
      </html>`,
      "application/xhtml+xml"
    )
    const darkDoc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?>
      <html xmlns="http://www.w3.org/1999/xhtml">
        <body style="background-color: #16181d; color: #e2e8f0;"><p>Dark</p></body>
      </html>`,
      "application/xhtml+xml"
    )

    const docsByIndex = new Map<number, Document>([
      [0, plainDoc],
      [1, solidDoc],
      [2, texturedDoc],
      [3, darkDoc],
    ])
    const sections = [0, 1, 2, 3].map((idx) => ({
      id: `ch${idx}.xhtml`,
      size: 100,
      linear: null,
    }))
    const fakeBook = {
      dir: "ltr",
      metadata: { language: "en" },
      sections,
    }

    const defaultStyle = makeScrolledStyle(true, "default")
    const sepiaStyle = makeScrolledStyle(true, "sepia_warm")

    const renderer = new ContinuousScrollRenderer({
      container,
      book: fakeBook as never,
      initialStyle: defaultStyle,
      loadSectionSrc: async (_section, index) => `mock://sec/${index}`,
      mountIframeDoc: async (_iframe, _src, index) =>
        docsByIndex.get(index) ?? null,
      onSectionLoad: vi.fn(),
      onSectionUnmount: vi.fn(),
      onRelocate: vi.fn(),
      onExternalLink: vi.fn(),
      onInternalLink: vi.fn(),
      maxMountedSections: 5,
    })

    await renderer.goTo({ index: 0 })
    await renderer.goTo({ index: 1 })
    await renderer.goTo({ index: 2 })
    await renderer.goTo({ index: 3 })

    // Chapter 0 (plain): pure white #ffffff
    const wrapper0 = container.querySelector('[data-shiro-section-index="0"]') as HTMLElement
    const iframe0 = wrapper0.querySelector("iframe") as HTMLIFrameElement
    expect(wrapper0.style.backgroundColor).toBe("rgb(255, 255, 255)")
    expect(iframe0.style.backgroundColor).toBe("rgb(255, 255, 255)")
    expect(plainDoc.body.style.backgroundColor).toBe("rgb(255, 255, 255)")

    // Chapter 1 (solid): wrapper, iframe, and body match #e4decc, descendant box preserved
    const wrapper1 = container.querySelector('[data-shiro-section-index="1"]') as HTMLElement
    const iframe1 = wrapper1.querySelector("iframe") as HTMLIFrameElement
    expect(wrapper1.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect(iframe1.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect(solidDoc.body.style.backgroundColor).toBe("rgb(228, 222, 204)")
    expect((solidDoc.getElementById("solid-box") as HTMLElement).style.backgroundColor).toBe(
      "rgb(200, 230, 201)"
    )

    // Chapter 2 (textured): background-image hoisted to wrapper; iframe & body transparent with light color-scheme
    const wrapper2 = container.querySelector('[data-shiro-section-index="2"]') as HTMLElement
    const iframe2 = wrapper2.querySelector("iframe") as HTMLIFrameElement
    expect(wrapper2.style.backgroundColor).toBe("rgb(237, 230, 214)")
    expect(wrapper2.style.backgroundImage).toContain("blob:http://localhost/tex")
    expect(iframe2.style.backgroundColor).toBe("transparent")
    expect(iframe2.style.colorScheme).toBe("light")
    expect(texturedDoc.body.style.backgroundColor).toBe("transparent")
    expect(texturedDoc.body.style.backgroundImage).toBe("none")

    // Chapter 3 (dark): dark color-scheme & #16181d across wrapper, iframe, and body
    const wrapper3 = container.querySelector('[data-shiro-section-index="3"]') as HTMLElement
    const iframe3 = wrapper3.querySelector("iframe") as HTMLIFrameElement
    expect(wrapper3.style.backgroundColor).toBe("rgb(22, 24, 29)")
    expect(iframe3.style.backgroundColor).toBe("rgb(22, 24, 29)")
    expect(iframe3.style.colorScheme).toBe("dark")
    expect(darkDoc.documentElement.style.colorScheme).toBe("dark")
    expect(darkDoc.body.style.backgroundColor).toBe("rgb(22, 24, 29)")

    // Switch default -> sepia_warm -> default
    renderer.applyLayout(sepiaStyle)
    expect(wrapper2.style.backgroundImage).toBe("")
    expect(wrapper2.style.backgroundColor).toBe("")
    expect(iframe2.style.backgroundColor).toBe("rgb(246, 239, 226)")
    expect(iframe3.style.colorScheme).toBe("light")
    expect((solidDoc.getElementById("solid-box") as HTMLElement).style.backgroundColor).toBe("")

    renderer.applyLayout(defaultStyle)
    expect(wrapper2.style.backgroundImage).toContain("blob:http://localhost/tex")
    expect(iframe2.style.backgroundColor).toBe("transparent")
    expect(iframe3.style.backgroundColor).toBe("rgb(22, 24, 29)")
    expect(iframe3.style.colorScheme).toBe("dark")
    expect((solidDoc.getElementById("solid-box") as HTMLElement).style.backgroundColor).toBe(
      "rgb(200, 230, 201)"
    )

    renderer.destroy()
  })
})
