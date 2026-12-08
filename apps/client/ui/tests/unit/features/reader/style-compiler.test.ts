import { describe, expect, it, vi } from "vitest"
import { setReaderBridgeForTest } from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "../../../support/fake-reader"
import type { CustomFontMeta } from "@shiro/ui-shared/features/reader/contracts/settings"
import {
  getDefaultReaderProfile,
  READER_SURFACE_PRESETS,
} from "@shiro/ui-shared/features/reader/settings/defaults"
import {
  deleteCustomFont,
  ensureReaderSettingsLoaded,
  flushPendingReaderSettingsWrites,
  getReaderSettingsSnapshot,
  loadSharedCustomFontBuffer,
  pickAndImportCustomFont,
  resetBookReaderOverrides,
  setBookReaderOverrideField,
  shouldUseFontFaceFallback,
  updateGlobalReaderField,
} from "@shiro/ui-shared/features/reader/settings/reader-settings-store"
import {
  SHIRO_READER_STYLE_MARKER,
  compileReaderStyle,
  escapeCssString,
  escapeCssUrl,
  resolveEffectiveViewportSurface,
} from "@shiro/ui-shared/features/reader/settings/style-compiler"

describe("StyleCompiler and reader settings store", () => {
  it("compiles complete CSS variables for all 6 independent presets and defaults to default", () => {
    const base = getDefaultReaderProfile(false)
    expect(base.appearance.surface).toBe("default")
    expect(READER_SURFACE_PRESETS).toEqual([
      "default",
      "paper_light",
      "sepia_warm",
      "eye_green",
      "night_dark",
      "amoled_black",
    ])

    for (const preset of READER_SURFACE_PRESETS) {
      const compiled = compileReaderStyle(
        { ...base, appearance: { surface: preset } },
        [],
        "shiro-font://localhost/font/",
        false,
        1200
      )
      expect(compiled.viewportCssVars["--reader-bg"]).toBeTruthy()
      expect(compiled.viewportCssVars["--reader-fg"]).toBeTruthy()
      expect(compiled.viewportCssVars["--reader-muted"]).toBeTruthy()
      expect(compiled.viewportCssVars["--reader-border"]).toBeTruthy()
      expect(compiled.viewportCssVars["--reader-selection-bg"]).toBeTruthy()
      expect(compiled.viewportCssVars["--reader-selection-fg"]).toBeTruthy()
      if (preset === "default") {
        expect(compiled.isDarkSurface).toBe(false)
        expect(compiled.surfaceBackgroundHex).toBe("#ffffff")
        expect(compiled.chapterCss).toContain(SHIRO_READER_STYLE_MARKER)
        expect(compiled.chapterCss).toContain("--theme-bg-color: transparent;")
        expect(compiled.chapterCss).toContain(":where(::selection)")
        expect(compiled.chapterCss).not.toContain("color-scheme:")
      } else {
        expect(compiled.chapterCss).toContain(
          `::selection {\n  background-color: ${compiled.viewportCssVars["--reader-selection-bg"]};\n  color: ${compiled.viewportCssVars["--reader-selection-fg"]};`
        )
      }
      if (preset === "night_dark" || preset === "amoled_black") {
        expect(compiled.isDarkSurface).toBe(true)
        expect(compiled.chapterCss).toContain("color-scheme: dark")
        expect(compiled.viewportCssVars["--background"]).toBeTruthy()
        expect(compiled.viewportCssVars["--foreground"]).toBeTruthy()
        expect(compiled.viewportCssVars["--popover"]).toBeTruthy()
        expect(compiled.viewportCssVars["--muted"]).toBeTruthy()
        expect(compiled.viewportCssVars["--border"]).toBeTruthy()
        expect(compiled.viewportCssVars["--primary"]).toBeTruthy()
        expect(compiled.viewportCssVars["--destructive"]).toBe("#f87171")
        expect(compiled.viewportCssVars["--sidebar"]).toBeTruthy()
      } else {
        expect(compiled.isDarkSurface).toBe(false)
        expect(compiled.viewportCssVars["--background"]).toBeTruthy()
        expect(compiled.viewportCssVars["--primary"]).toBeTruthy()
        expect(compiled.viewportCssVars["--primary-foreground"]).toBe("#ffffff")
      }
    }
  })

  it("generates shiro-font @font-face rules with strict CSS string/URL escaping and rejects disallowed URL schemes", () => {
    // Disallowed schemes in escapeCssUrl must fall back to about:blank
    expect(escapeCssUrl("javascript:alert(1)")).toBe("about:blank")
    expect(escapeCssUrl("  DATA:font/ttf;base64,AAAA ")).toBe("about:blank")
    expect(escapeCssUrl("vbscript:msgbox(1)")).toBe("about:blank")
    expect(escapeCssUrl("file:///etc/passwd")).toBe("about:blank")
    expect(escapeCssUrl("blob:https://example.org/id")).toBe("about:blank")

    // Allowed schemes escape CSS delimiter & control characters
    expect(escapeCssUrl('shiro-font://localhost/font/id(1)"\nx')).toBe(
      'shiro-font://localhost/font/id\\(1\\)\\"%0Ax'
    )
    expect(escapeCssUrl("http://shiro-font.localhost/font/abc")).toBe(
      "http://shiro-font.localhost/font/abc"
    )
    expect(escapeCssUrl("https://fonts.example/font.otf")).toBe(
      "https://fonts.example/font.otf"
    )
    expect(escapeCssUrl("/local/font'1.ttf")).toBe("/local/font\\'1.ttf")

    const base = getDefaultReaderProfile(false)
    const maliciousName = `Evil"Font\\Name';}</style><script>`
    const customFonts: CustomFontMeta[] = [
      {
        fontId: "font-abc",
        familyName: maliciousName,
        fileName: "evil.otf",
        format: "otf",
        sizeBytes: 12345,
      },
    ]

    const profile = {
      ...base,
      typography: {
        ...base.typography,
        font: { kind: "custom" as const, fontId: "font-abc" },
      },
    }

    const compiled = compileReaderStyle(
      profile,
      customFonts,
      "shiro-font://localhost/font/",
      false,
      1280
    )

    expect(compiled.customFontFace).toEqual({
      family: maliciousName,
      fontId: "font-abc",
      url: "shiro-font://localhost/font/font-abc",
      format: "otf",
    })
    const escaped = escapeCssString(maliciousName)
    expect(compiled.chapterCss).toContain("@font-face")
    expect(compiled.chapterCss).toContain(`font-family: "${escaped}";`)
    expect(compiled.chapterCss).toContain(
      `url("shiro-font://localhost/font/font-abc") format("opentype")`
    )

    const fallbackCompiled = compileReaderStyle(
      profile,
      customFonts,
      "shiro-font://localhost/font/",
      false,
      1280,
      { useFontFaceFallback: true }
    )
    expect(fallbackCompiled.customFontFace).not.toBeNull()
    expect(fallbackCompiled.usesFontFaceFallback).toBe(true)
    expect(fallbackCompiled.chapterCss).not.toContain("@font-face")
    expect(compiled.usesFontFaceFallback).toBe(false)
  })

  it("handles Linux shiro-font FontFace fallback detection, protocol fetch fallback, and load-failure cache eviction", async () => {
    const uaSpy = vi
      .spyOn(window.navigator, "userAgent", "get")
      .mockReturnValue("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15")
    const platformSpy = vi
      .spyOn(window.navigator, "platform", "get")
      .mockReturnValue("Linux x86_64")
    try {
      expect(shouldUseFontFaceFallback("shiro-font://localhost/font/")).toBe(true)
      expect(
        shouldUseFontFaceFallback("http://shiro-font.localhost/font/")
      ).toBe(false)

      platformSpy.mockReturnValue("Win32")
      uaSpy.mockReturnValue("Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
      expect(shouldUseFontFaceFallback("shiro-font://localhost/font/")).toBe(
        false
      )
    } finally {
      uaSpy.mockRestore()
      platformSpy.mockRestore()
    }

    // 1. IPC readerReadCustomFont rejects -> falls back to fetch(url) and caches resolved ArrayBuffer
    const bridge = createMockReaderBridge()
    const ipcReadSpy = vi
      .spyOn(bridge, "readerReadCustomFont")
      .mockRejectedValue(new Error("IPC font read unavailable"))
    const fetchSpy = vi
      .spyOn(globalThis, "fetch")
      .mockResolvedValueOnce(
        new Response(new Uint8Array([0x00, 0x01, 0x00, 0x00]), { status: 200 })
      )
      .mockResolvedValueOnce(new Response("Not Found", { status: 404 }))
      .mockResolvedValueOnce(
        new Response(new Uint8Array([0x4f, 0x54, 0x54, 0x4f]), { status: 200 })
      )

    try {
      const buf1 = await loadSharedCustomFontBuffer(
        "font-fetch-ok",
        "http://shiro-font.localhost/font/font-fetch-ok",
        bridge
      )
      const buf1Cached = await loadSharedCustomFontBuffer(
        "font-fetch-ok",
        "http://shiro-font.localhost/font/font-fetch-ok",
        bridge
      )
      expect([...new Uint8Array(buf1)]).toEqual([0x00, 0x01, 0x00, 0x00])
      expect(buf1Cached).toBe(buf1)
      expect(ipcReadSpy).toHaveBeenCalledTimes(1)
      expect(fetchSpy).toHaveBeenCalledTimes(1)

      // 2. Both IPC and fetch fail -> entry evicted from cache so subsequent retry succeeds
      await expect(
        loadSharedCustomFontBuffer(
          "font-transient-err",
          "http://shiro-font.localhost/font/font-transient-err",
          bridge
        )
      ).rejects.toThrow("Font fetch failed with status 404")

      const recovered = await loadSharedCustomFontBuffer(
        "font-transient-err",
        "http://shiro-font.localhost/font/font-transient-err",
        bridge
      )
      expect([...new Uint8Array(recovered)]).toEqual([0x4f, 0x54, 0x54, 0x4f])
      expect(ipcReadSpy).toHaveBeenCalledTimes(3)
      expect(fetchSpy).toHaveBeenCalledTimes(3)
    } finally {
      fetchSpy.mockRestore()
    }
  })

  it("protects code/pre/rt under overridePublisherStyles, keeps zero inline padding in scrolled mode, and compiles 3-state columnCount", () => {
    const base = getDefaultReaderProfile(false)

    const scrolledOverride = compileReaderStyle(
      {
        ...base,
        typography: { ...base.typography, overridePublisherStyles: true },
        behavior: { ...base.behavior, flow: "scrolled" },
      },
      [],
      "shiro-font://localhost/font/",
      false,
      1280
    )
    expect(scrolledOverride.viewportPaddingInlinePx).toBe(0)
    expect(scrolledOverride.paginatorAttributes.flow).toBe("scrolled")
    expect(scrolledOverride.chapterCss).toContain("padding-inline:")
    expect(scrolledOverride.chapterCss).toContain("box-sizing: border-box;")
    expect(scrolledOverride.chapterCss).toContain(
      "pre, pre *, code, code *, kbd, kbd *, samp, samp *"
    )
    expect(scrolledOverride.chapterCss).toContain("math, math *, svg, svg *")
    expect(scrolledOverride.chapterCss).toContain("rt, rt *, rp, rp *")

    // columnCount: 1 | auto | 2 (landscape clamp vs portrait un-clamped) and mobile forcing 1
    const col1 = compileReaderStyle(
      { ...base, layout: { ...base.layout, columnCount: 1 } },
      [],
      "shiro-font://localhost/font/",
      false,
      1280
    )
    expect(col1.paginatorAttributes.maxColumnCount).toBe("1")
    expect(col1.paginatorAttributes.maxInlineSize).toBe("760px")

    const colAuto = compileReaderStyle(
      { ...base, layout: { ...base.layout, columnCount: "auto" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1280
    )
    expect(colAuto.paginatorAttributes.maxColumnCount).toBe("2")
    expect(colAuto.paginatorAttributes.maxInlineSize).toBe("760px")

    const col2LandscapeNarrow = compileReaderStyle(
      {
        ...base,
        layout: { ...base.layout, columnCount: 2, maxInlineSizePx: 760 },
      },
      [],
      "shiro-font://localhost/font/",
      false,
      1000,
      { viewportHeightPx: 700 }
    )
    expect(col2LandscapeNarrow.paginatorAttributes.maxColumnCount).toBe("2")
    expect(col2LandscapeNarrow.paginatorAttributes.maxInlineSize).toBe("499px")

    const col2PortraitNarrow = compileReaderStyle(
      {
        ...base,
        layout: { ...base.layout, columnCount: 2, maxInlineSizePx: 760 },
      },
      [],
      "shiro-font://localhost/font/",
      false,
      800,
      { viewportHeightPx: 1200 }
    )
    expect(col2PortraitNarrow.paginatorAttributes.maxColumnCount).toBe("2")
    expect(col2PortraitNarrow.paginatorAttributes.maxInlineSize).toBe("760px")

    const mobileCol2 = compileReaderStyle(
      { ...base, layout: { ...base.layout, columnCount: 2 } },
      [],
      "shiro-font://localhost/font/",
      true,
      1000
    )
    expect(mobileCol2.paginatorAttributes.maxColumnCount).toBe("1")

    // Fixed-layout EPUB always coerces effective flow to paginated with zero inline padding
    const fxlWithScrolledPref = compileReaderStyle(
      { ...base, behavior: { ...base.behavior, flow: "scrolled" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1280,
      { isFixedLayout: true }
    )
    expect(fxlWithScrolledPref.paginatorAttributes.flow).toBe("paginated")
    expect(fxlWithScrolledPref.viewportPaddingInlinePx).toBe(0)

    // Mobile inline margin scales through full 8..120px range without a 96..120px dead zone
    const mobileMargin96 = compileReaderStyle(
      { ...base, layout: { ...base.layout, pageMarginInlinePx: 96 } },
      [],
      "shiro-font://localhost/font/",
      true,
      400
    )
    const mobileMargin120 = compileReaderStyle(
      { ...base, layout: { ...base.layout, pageMarginInlinePx: 120 } },
      [],
      "shiro-font://localhost/font/",
      true,
      400
    )
    expect(mobileMargin96.viewportPaddingInlinePx).toBe(48)
    expect(mobileMargin120.viewportPaddingInlinePx).toBe(60)
  })

  it("ensures overridePublisherStyles beats publisher !important without clobbering code weights, svg/math fonts, or ruby alignment", () => {
    const base = getDefaultReaderProfile(false)
    const compiled = compileReaderStyle(
      {
        ...base,
        typography: {
          ...base.typography,
          font: { kind: "preset", preset: "serif" },
          fontWeight: 400,
          lineHeight: 2,
          letterSpacingEm: 0.12,
          wordSpacingEm: 0.2,
          textAlign: "justify",
          overridePublisherStyles: true,
        },
      },
      [],
      "shiro-font://localhost/font/",
      false,
      1280
    )

    expect(compiled.chapterCss).toContain("body,\np:not(")
    expect(compiled.chapterCss).not.toContain(":where(body,")
    expect(compiled.chapterCss).not.toContain("font-family: initial !important;")

    const publisherStyleEl = document.createElement("style")
    publisherStyleEl.textContent = `
      p { line-height: 1.2 !important; }
      .kw { font-weight: 700; }
      svg text { font-family: Georgia; }
      rt { font-family: "RubyFont"; }
    `
    const styleEl = document.createElement("style")
    styleEl.textContent = compiled.chapterCss
    const host = document.createElement("div")
    host.innerHTML = `<p id="prose"><span id="prose-span">Prose</span></p><pre><code><span id="code-span" class="kw">const</span></code></pre><svg><text id="svg-text">SVG</text></svg><math><mi id="math-mi">x</mi></math><ruby>漢<rt id="rt-el"><span id="rt-span">かん</span></rt></ruby>`
    document.head.appendChild(publisherStyleEl)
    document.head.appendChild(styleEl)
    document.body.appendChild(host)
    try {
      const prose = host.querySelector("#prose")!
      const proseSpan = host.querySelector("#prose-span")!
      const codeSpan = host.querySelector("#code-span")!
      const svgText = host.querySelector("#svg-text")!
      const mathMi = host.querySelector("#math-mi")!
      const rtEl = host.querySelector("#rt-el")!
      const rtSpan = host.querySelector("#rt-span")!
      const proseComputed = getComputedStyle(proseSpan)
      const codeComputed = getComputedStyle(codeSpan)
      const svgComputed = getComputedStyle(svgText)
      const mathComputed = getComputedStyle(mathMi)
      const rtElComputed = getComputedStyle(rtEl)
      const rtComputed = getComputedStyle(rtSpan)

      // User override beats publisher `p { line-height: 1.2 !important }` (18px * 2 = 36px)
      expect(getComputedStyle(prose).lineHeight).toBe("36px")
      expect(proseComputed.textAlign).toBe("justify")
      expect(proseComputed.fontWeight).toBe("400")
      // Code syntax highlight bold weight & monospace preserved
      expect(codeComputed.fontFamily).toContain("monospace")
      expect(codeComputed.fontWeight).toBe("700")
      expect(codeComputed.letterSpacing).toBe("normal")
      expect(codeComputed.textAlign).toBe("start")
      // SVG and Math fonts not forced to `initial !important`
      expect(svgComputed.fontFamily).toBe("Georgia")
      expect(mathComputed.fontFamily).not.toBe("initial")
      // Ruby keeps publisher font-family and center alignment
      expect(rtElComputed.fontFamily).toContain("RubyFont")
      expect(rtComputed.textAlign).toBe("center")
      expect(rtComputed.letterSpacing).toBe("normal")
      // 18px * 1.2 = 21.6px (not overridden by body 2 => 36px)
      expect(rtComputed.lineHeight).toBe("21.6px")
    } finally {
      publisherStyleEl.remove()
      styleEl.remove()
      host.remove()
    }
  })

  it("provides 0ms optimistic updates and 200ms debounced IPC writes in reader-settings-store", async () => {
    vi.useFakeTimers()
    const baseBridge = createMockReaderBridge()
    const updateGlobalSpy = vi.spyOn(baseBridge, "readerUpdateGlobalSettings")
    const setOverrideSpy = vi.spyOn(baseBridge, "readerSetBookOverride")
    setReaderBridgeForTest(baseBridge)

    await ensureReaderSettingsLoaded()

    // Rapid slider changes trigger 0ms optimistic snapshot updates without immediate IPC calls
    updateGlobalReaderField("typography", "fontSizePx", 20)
    updateGlobalReaderField("typography", "fontSizePx", 22)
    updateGlobalReaderField("typography", "fontSizePx", 24)
    expect(getReaderSettingsSnapshot().global.typography.fontSizePx).toBe(24)
    expect(updateGlobalSpy).not.toHaveBeenCalled()

    setBookReaderOverrideField("book-hash-1", "appearance", "surface", "night_dark")
    expect(
      getReaderSettingsSnapshot().bookOverrides["book-hash-1"]?.appearance?.surface
    ).toBe("night_dark")
    expect(setOverrideSpy).not.toHaveBeenCalled()

    await vi.advanceTimersByTimeAsync(200)
    await flushPendingReaderSettingsWrites()

    expect(updateGlobalSpy).toHaveBeenCalledTimes(1)
    expect(updateGlobalSpy.mock.calls[0]?.[0].typography.fontSizePx).toBe(24)
    expect(setOverrideSpy).toHaveBeenCalledTimes(1)
    expect(setOverrideSpy).toHaveBeenCalledWith("book-hash-1", {
      appearance: { surface: "night_dark" },
    })
  })

  it("clears pending global state and recovers authoritative snapshot when persistence rejects", async () => {
    vi.useFakeTimers()
    const baseBridge = createMockReaderBridge()
    const authoritativeGlobal = getDefaultReaderProfile(false)
    let shouldFail = true
    const updateGlobalSpy = vi
      .spyOn(baseBridge, "readerUpdateGlobalSettings")
      .mockImplementation(async (profile) => {
        if (shouldFail) {
          throw new Error("simulated IPC failure")
        }
        return {
          ...(await baseBridge.readerGetSettings()),
          global: profile,
        }
      })
    setReaderBridgeForTest(baseBridge)

    await ensureReaderSettingsLoaded()

    updateGlobalReaderField("typography", "fontSizePx", 28)
    expect(getReaderSettingsSnapshot().global.typography.fontSizePx).toBe(28)

    await vi.advanceTimersByTimeAsync(200)
    await flushPendingReaderSettingsWrites()
    await Promise.resolve()
    await Promise.resolve()

    expect(updateGlobalSpy).toHaveBeenCalledTimes(1)
    expect(getReaderSettingsSnapshot().global.typography.fontSizePx).toBe(
      authoritativeGlobal.typography.fontSizePx
    )

    // Subsequent edit succeeds without replaying stale rejected write
    shouldFail = false
    updateGlobalReaderField("typography", "fontSizePx", 21)
    await vi.advanceTimersByTimeAsync(200)
    await flushPendingReaderSettingsWrites()

    expect(updateGlobalSpy).toHaveBeenCalledTimes(2)
    expect(getReaderSettingsSnapshot().global.typography.fontSizePx).toBe(21)
  })

  it("rolls back failed resetBookReaderOverrides, normalizes bookHash, sanitizes pending deleted font refs, and evicts peer font buffers", async () => {
    vi.useFakeTimers()
    const baseBridge = createMockReaderBridge()
    setReaderBridgeForTest(baseBridge)
    await ensureReaderSettingsLoaded()

    setBookReaderOverrideField("BOOK-HASH-UPPER", "typography", "fontSizePx", 26)
    await vi.advanceTimersByTimeAsync(200)
    await flushPendingReaderSettingsWrites()
    expect(
      getReaderSettingsSnapshot().bookOverrides["book-hash-upper"]?.typography?.fontSizePx
    ).toBe(26)

    const resetSpy = vi
      .spyOn(baseBridge, "readerResetBookOverride")
      .mockRejectedValueOnce(new Error("simulated reset failure"))

    await expect(resetBookReaderOverrides("BOOK-HASH-UPPER")).rejects.toThrow(
      "simulated reset failure"
    )
    await Promise.resolve()
    await Promise.resolve()
    expect(resetSpy).toHaveBeenCalledWith("book-hash-upper")
    expect(
      getReaderSettingsSnapshot().bookOverrides["book-hash-upper"]?.typography?.fontSizePx
    ).toBe(26)

    const fontId = "font-del-1"
    const baseSnap = await baseBridge.readerGetSettings()
    vi.spyOn(baseBridge, "readerPickAndImportFont").mockResolvedValueOnce({
      ...baseSnap,
      customFonts: [
        {
          fontId,
          familyName: "Mock Custom",
          fileName: "mock.ttf",
          format: "ttf",
          sizeBytes: 8,
        },
      ],
    })
    const readFontSpy = vi
      .spyOn(baseBridge, "readerReadCustomFont")
      .mockResolvedValue(new Uint8Array([1, 2, 3, 4]).buffer)
    vi.spyOn(baseBridge, "readerDeleteCustomFont").mockResolvedValueOnce({
      ...baseSnap,
      customFonts: [],
    })

    await pickAndImportCustomFont()
    await loadSharedCustomFontBuffer(
      fontId,
      `shiro-font://localhost/font/${fontId}`,
      baseBridge
    )
    expect(readFontSpy).toHaveBeenCalledTimes(1)

    updateGlobalReaderField("typography", "font", { kind: "custom", fontId })
    await deleteCustomFont(fontId)
    expect(getReaderSettingsSnapshot().global.typography.font).toEqual({
      kind: "publisher",
    })

    await loadSharedCustomFontBuffer(
      fontId,
      `shiro-font://localhost/font/${fontId}`,
      baseBridge
    )
    expect(readFontSpy).toHaveBeenCalledTimes(2)
  })

  it("prevents stale in-flight commitGlobalSettings from resurrecting a deleted font and shields resetBookReaderOverrides from push events", async () => {
    vi.useFakeTimers()
    const baseBridge = createMockReaderBridge()
    const initialSnap = await baseBridge.readerGetSettings()
    const deletedFontId = "font-race-1"
    const withFontSnap = {
      ...initialSnap,
      customFonts: [
        {
          fontId: deletedFontId,
          familyName: "RaceFont",
          fileName: "race.ttf",
          format: "ttf" as const,
          sizeBytes: 16,
        },
      ],
    }

    const pushSettingsRef: {
      current: ((incoming: typeof initialSnap) => void) | null
    } = { current: null }
    vi.spyOn(baseBridge, "listenReaderSettings").mockImplementation(
      async (handler) => {
        pushSettingsRef.current = handler
        return () => {
          pushSettingsRef.current = null
        }
      }
    )

    let resolveStaleGlobal!: (snap: typeof initialSnap) => void
    vi.spyOn(baseBridge, "readerUpdateGlobalSettings").mockImplementation(
      () =>
        new Promise((resolve) => {
          resolveStaleGlobal = resolve
        })
    )

    let serverFonts = [...withFontSnap.customFonts]
    const getSettingsSpy = vi
      .spyOn(baseBridge, "readerGetSettings")
      .mockImplementation(async () => ({
        ...initialSnap,
        customFonts: serverFonts,
      }))
    vi.spyOn(baseBridge, "readerDeleteCustomFont").mockImplementation(async () => {
      serverFonts = []
      return {
        ...initialSnap,
        customFonts: [],
      }
    })

    setReaderBridgeForTest(baseBridge)
    await ensureReaderSettingsLoaded()
    expect(getReaderSettingsSnapshot().customFonts).toHaveLength(1)

    updateGlobalReaderField("typography", "fontSizePx", 23)
    await vi.advanceTimersByTimeAsync(200)
    await deleteCustomFont(deletedFontId)
    expect(getReaderSettingsSnapshot().customFonts).toHaveLength(0)

    resolveStaleGlobal({
      ...withFontSnap,
      global: {
        ...withFontSnap.global,
        typography: { ...withFontSnap.global.typography, fontSizePx: 23 },
      },
    })
    await Promise.resolve()
    await Promise.resolve()
    expect(getSettingsSpy).toHaveBeenCalledTimes(2)
    expect(getReaderSettingsSnapshot().customFonts).toHaveLength(0)

    setBookReaderOverrideField("race-book", "typography", "fontSizePx", 25)
    await vi.advanceTimersByTimeAsync(200)
    await flushPendingReaderSettingsWrites()

    let resolveReset!: (snap: typeof initialSnap) => void
    vi.spyOn(baseBridge, "readerResetBookOverride").mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveReset = resolve
        })
    )
    const resetPromise = resetBookReaderOverrides("race-book")
    expect(getReaderSettingsSnapshot().bookOverrides["race-book"]).toBeUndefined()

    pushSettingsRef.current?.({
      ...initialSnap,
      customFonts: [],
      bookOverrides: {
        "race-book": { typography: { fontSizePx: 25 } },
      },
    })
    expect(getReaderSettingsSnapshot().bookOverrides["race-book"]).toBeUndefined()

    resolveReset({ ...initialSnap, customFonts: [], bookOverrides: {} })
    await resetPromise
    expect(getReaderSettingsSnapshot().bookOverrides["race-book"]).toBeUndefined()
  })

  it("unifies reflowable EPUB backgrounds with opaque html/body and transparent descendants, beats high-specificity !important rules, and spares fixed-layout EPUBs", () => {
    const base = getDefaultReaderProfile(true)

    const lightCompiled = compileReaderStyle(
      {
        ...base,
        appearance: { surface: "sepia_warm" },
        typography: { ...base.typography, overridePublisherStyles: false },
        behavior: { ...base.behavior, flow: "scrolled", seamlessScroll: false },
      },
      [],
      "http://shiro-font.localhost/font/",
      true,
      390
    )
    expect(lightCompiled.chapterCss).toContain("--theme-bg-color: #f6efe2;")
    expect(lightCompiled.chapterCss).toContain("html:root:not(#__shiro_bg_a):not(#__shiro_bg_b)")

    const darkCompiled = compileReaderStyle(
      {
        ...base,
        appearance: { surface: "night_dark" },
        typography: { ...base.typography, overridePublisherStyles: true },
        behavior: { ...base.behavior, flow: "scrolled", seamlessScroll: false },
      },
      [],
      "http://shiro-font.localhost/font/",
      true,
      390
    )
    expect(darkCompiled.chapterCss).toContain("--theme-bg-color: #1c1d21;")
    expect(darkCompiled.chapterCss).toContain("pre, code, kbd, samp, mark")
    expect(darkCompiled.chapterCss).toContain("table, table *")
    expect(darkCompiled.chapterCss).toContain("svg:has(image)")
    expect(darkCompiled.chapterCss).toContain("svg:not(:has(image))")

    const fxlCompiled = compileReaderStyle(
      {
        ...base,
        appearance: { surface: "sepia_warm" },
      },
      [],
      "http://shiro-font.localhost/font/",
      true,
      390,
      { isFixedLayout: true }
    )
    expect(fxlCompiled.chapterCss).toContain("--theme-bg-color: #f6efe2;")
    expect(fxlCompiled.chapterCss).not.toContain("body *:not(")

    const publisherStyleEl = document.createElement("style")
    publisherStyleEl.textContent = `
      body { background: rgb(228, 222, 204) url('old-paper.jpg') !important; }
      body.calibre.page { background: #f9f9f9 !important; }
      #chapter p.body.text { background: #f9f9f9 !important; }
      .title1 { background: #e4decc !important; }
      .un { background: rgb(228, 222, 204); }
      p span { background: rgb(123, 190, 238); }
      blockquote { background: #F9F0C9 url('Old-paper2.jpg'); }
      hr { background-color: rgb(153, 153, 153); }
    `
    const styleEl = document.createElement("style")
    styleEl.textContent = lightCompiled.chapterCss

    const container = document.createElement("div")
    container.id = "chapter"
    container.innerHTML = `
      <p class="title1">1</p>
      <p class="un">hidden</p>
      <p class="body text">high-specificity</p>
      <p><span id="book-span">note</span></p>
      <blockquote><p>quote</p></blockquote>
      <hr />
    `
    const prevBodyClass = document.body.className
    document.body.className = "calibre page"
    document.head.appendChild(publisherStyleEl)
    document.head.appendChild(styleEl)
    document.body.appendChild(container)
    try {
      const rootStyle = getComputedStyle(document.documentElement)
      const bodyStyle = getComputedStyle(document.body)
      const title1Style = getComputedStyle(container.querySelector(".title1")!)
      const unStyle = getComputedStyle(container.querySelector(".un")!)
      const highSpecStyle = getComputedStyle(container.querySelector(".body.text")!)
      const spanStyle = getComputedStyle(container.querySelector("#book-span")!)
      const quoteStyle = getComputedStyle(container.querySelector("blockquote")!)
      const hrStyle = getComputedStyle(container.querySelector("hr")!)

      expect(rootStyle.backgroundColor).toBe("rgb(246, 239, 226)")
      expect(rootStyle.backgroundImage).toBe("none")
      expect(bodyStyle.backgroundColor).toBe("rgb(246, 239, 226)")
      expect(bodyStyle.backgroundImage).toBe("none")

      for (const s of [
        title1Style,
        unStyle,
        highSpecStyle,
        spanStyle,
        quoteStyle,
      ]) {
        expect(["rgba(0, 0, 0, 0)", "transparent"]).toContain(s.backgroundColor)
        expect(s.backgroundImage).toBe("none")
      }

      expect(hrStyle.backgroundColor).toBe("rgb(153, 153, 153)")
    } finally {
      document.body.className = prevBodyClass
      publisherStyleEl.remove()
      styleEl.remove()
      container.remove()
    }
  })

  it("preserves publisher descendant styles/colors in default theme, yields :where(:root) color to EPUB rules, and resolves effective viewport surface", () => {
    const base = getDefaultReaderProfile(false)
    const defaultReflow = compileReaderStyle(
      { ...base, appearance: { surface: "default" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1024
    )
    expect(defaultReflow.chapterCss).toContain(SHIRO_READER_STYLE_MARKER)
    expect(defaultReflow.chapterCss).toContain("--theme-bg-color: transparent;")
    expect(defaultReflow.chapterCss).toContain(":where(:root) {\n  color: #1f1f1d;\n}")
    expect(defaultReflow.chapterCss).toContain("background-color: transparent !important;")
    expect(defaultReflow.chapterCss).not.toContain("body *:not(")
    expect(defaultReflow.chapterCss).not.toContain(":where(pre, code, kbd, samp) {\n  background-color:")
    expect(defaultReflow.chapterCss).not.toContain(":where(mark) {\n  background-color:")
    expect(defaultReflow.chapterCss).toContain(":where(::selection)")

    const defaultFxl = compileReaderStyle(
      { ...base, appearance: { surface: "default" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1024,
      { isFixedLayout: true }
    )
    expect(defaultFxl.chapterCss).not.toContain("background-color: transparent !important;")

    const publisherStyleEl = document.createElement("style")
    publisherStyleEl.textContent = `
      body { color: rgb(58, 47, 35); }
      .title1 { background: #e4decc !important; }
      p span { background: rgb(123, 190, 238); }
      blockquote { background: #f9f0c9; }
      code { background: #f3f4f6; }
      mark { background: #fde047; color: #111827; }
    `
    const styleEl = document.createElement("style")
    styleEl.textContent = defaultReflow.chapterCss
    const container = document.createElement("div")
    container.innerHTML = `
      <p class="title1">Title</p>
      <p><span id="book-span">Note</span></p>
      <blockquote><p>Quote</p></blockquote>
      <code>const x = 1</code>
      <mark>Marked</mark>
    `
    document.head.appendChild(publisherStyleEl)
    document.head.appendChild(styleEl)
    document.body.appendChild(container)
    try {
      expect(getComputedStyle(document.body).color).toBe("rgb(58, 47, 35)")
      expect(getComputedStyle(container.querySelector(".title1")!).backgroundColor).toBe(
        "rgb(228, 222, 204)"
      )
      expect(getComputedStyle(container.querySelector("#book-span")!).backgroundColor).toBe(
        "rgb(123, 190, 238)"
      )
      expect(getComputedStyle(container.querySelector("blockquote")!).backgroundColor).toBe(
        "rgb(249, 240, 201)"
      )
      expect(getComputedStyle(container.querySelector("code")!).backgroundColor).toBe(
        "rgb(243, 244, 246)"
      )
      expect(getComputedStyle(container.querySelector("mark")!).backgroundColor).toBe(
        "rgb(253, 224, 71)"
      )
    } finally {
      publisherStyleEl.remove()
      styleEl.remove()
      container.remove()
    }

    // resolveEffectiveViewportSurface adapts in default mode and is overridden by explicit presets
    expect(resolveEffectiveViewportSurface(defaultReflow, null)).toMatchObject({
      isDarkSurface: false,
      backgroundColorHex: "#ffffff",
      backgroundImage: null,
    })

    const darkDetected = {
      hasPublisherBackground: true,
      backgroundColorHex: "#15171c",
      backgroundImage: 'url("blob:http://localhost/dark-paper")',
      backgroundRepeat: "repeat",
      backgroundPosition: "0% 0%",
      backgroundSize: "auto",
      isDark: true,
      foregroundColorHex: "#e2e8f0",
    } as const
    const effectiveDark = resolveEffectiveViewportSurface(
      defaultReflow,
      darkDetected
    )
    expect(effectiveDark.isDarkSurface).toBe(true)
    expect(effectiveDark.backgroundColorHex).toBe("#15171c")
    expect(effectiveDark.backgroundImage).toBe('url("blob:http://localhost/dark-paper")')
    expect(effectiveDark.viewportCssVars["--reader-bg"]).toBe("#15171c")
    expect(effectiveDark.viewportCssVars["--reader-fg"]).toBe("#e2e8f0")
    expect(effectiveDark.viewportCssVars["--reader-muted"]).toBe("#9498a4")

    const sepiaCompiled = compileReaderStyle(
      { ...base, appearance: { surface: "sepia_warm" } },
      [],
      "shiro-font://localhost/font/",
      false,
      1024
    )
    expect(resolveEffectiveViewportSurface(sepiaCompiled, darkDetected)).toMatchObject({
      isDarkSurface: false,
      backgroundColorHex: "#f6efe2",
      backgroundImage: null,
    })
  })
})
