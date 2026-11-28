import { describe, expect, it, vi } from "vitest"
import {
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  LOCATOR_ERROR_CODES,
  READER_ERROR_CODES,
  getCustomFontProtocolUrl,
  toArrayBuffer,
} from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "@shiro/ui-shared/api/reader-mock"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { normalizeBookFormat } from "@shiro/ui-shared/features/reader/contracts/engine"

describe("reader-bridge helpers & mock bridge", () => {
  it("normalizes ArrayBuffer and Uint8Array slices into standalone ArrayBuffers", () => {
    const raw = new Uint8Array([10, 20, 30, 40, 50])
    const view = raw.subarray(1, 4)
    const buf = toArrayBuffer(view)
    expect(buf).toBeInstanceOf(ArrayBuffer)
    expect([...new Uint8Array(buf)]).toEqual([20, 30, 40])
    expect(getCustomFontProtocolUrl("shiro-font://localhost/font", "abc123")).toBe(
      "shiro-font://localhost/font/abc123"
    )
    expect(normalizeBookFormat("epub")).toBe("EPUB")
    expect(normalizeBookFormat(" PDF ")).toBe("PDF")
    expect(normalizeBookFormat("txt")).toBe("UNKNOWN")
  })

  it("opens mock EPUB, decodes container.xml, reattaches live session, and maps 3101/3102 errors", async () => {
    const bridge = createMockReaderBridge()
    const opened = await bridge.epubOpen("book-1")
    expect(opened.sessionId.length).toBeGreaterThan(0)
    expect(opened.entries["META-INF/container.xml"]).toBeGreaterThan(0)
    expect(opened.entries["OEBPS/content.opf"]).toBeGreaterThan(0)
    expect(opened.entries["OEBPS/ch1.xhtml"]).toBeGreaterThan(0)
    expect(opened.entries["OEBPS/ch2.xhtml"]).toBeGreaterThan(0)
    expect(opened.entries["OEBPS/ch3.xhtml"]).toBeGreaterThan(0)

    const containerBuf = await bridge.epubReadEntry(
      opened.sessionId,
      "META-INF/container.xml"
    )
    const containerXml = new TextDecoder().decode(containerBuf)
    expect(containerXml).toContain("rootfile")
    expect(containerXml).toContain("OEBPS/content.opf")

    const reattached = await bridge.epubAttachOrOpen("book-1", opened.sessionId)
    expect(reattached.sessionId).toBe(opened.sessionId)

    const mismatch = await bridge.epubAttachOrOpen("book-2", opened.sessionId)
    expect(mismatch.sessionId).not.toBe(opened.sessionId)

    await expect(
      bridge.epubReadEntry(opened.sessionId, "META-INF/encryption.xml")
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === READER_ERROR_CODES.ENTRY_NOT_FOUND
    )

    await bridge.epubClose(opened.sessionId)
    await expect(
      bridge.epubReadEntry(opened.sessionId, "mimetype")
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === READER_ERROR_CODES.SESSION_NOT_FOUND
    )
  })

  it("provides mock navigation and notifies settings listeners on global/book override changes", async () => {
    const bridge = createMockReaderBridge()
    const nav = await bridge.bookNavigation("book-1")
    expect(nav.toc).toHaveLength(3)
    expect(nav.linear_units).toHaveLength(3)
    expect(nav.linear_units.map((u) => u.cumulative_weight)).toEqual([0, 350, 720])
    expect(nav.total_weight).toBe(1000)

    const listener = vi.fn()
    const unlisten = await bridge.listenReaderSettings(listener)

    const initial = await bridge.readerGetSettings()
    expect(initial.global.typography.fontSizePx).toBe(18)

    const updatedGlobal = await bridge.readerUpdateGlobalSettings({
      ...initial.global,
      typography: {
        ...initial.global.typography,
        fontSizePx: 22,
      },
    })
    expect(updatedGlobal.global.typography.fontSizePx).toBe(22)
    expect(listener).toHaveBeenCalledTimes(1)

    const bookHash = "AB".repeat(32)
    const withOverride = await bridge.readerSetBookOverride(bookHash, {
      typography: { lineHeight: 2.0 },
    })
    expect(
      withOverride.bookOverrides[bookHash.toLowerCase()]?.typography?.lineHeight
    ).toBe(2.0)

    const reset = await bridge.readerResetBookOverride(bookHash)
    expect(reset.bookOverrides[bookHash.toLowerCase()]).toBeUndefined()
    unlisten()
  })

  it("manages mock bookmarks with href normalization, deduplication, label updates, and errors", async () => {
    const bridge = createMockReaderBridge()

    const created = await bridge.bookBookmarkCreate({
      bookId: "book-1",
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "./OEBPS/ch1.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)" },
      },
      progression: 0.12,
      label: "Start",
    })
    expect(created.locator.kind).toBe("epub")
    if (created.locator.kind === "epub") {
      expect(created.locator.href).toBe("OEBPS/ch1.xhtml")
    }

    const filtered = await bridge.bookBookmarksList("book-1", {
      href: "/OEBPS/ch1.xhtml",
    })
    expect(filtered).toEqual([created])

    await expect(
      bridge.bookBookmarksList("book-1", { href: "OEBPS/ch1.xhtml", pageIndex: 0 })
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === LOCATOR_ERROR_CODES.CONFLICTING_SECTION_FILTER
    )

    await expect(
      bridge.bookBookmarkCreate({
        bookId: "book-1",
        locator: {
          kind: "epub",
          spine_index: 0,
          href: "OEBPS/ch1.xhtml",
          target: { kind: "cfi", cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)" },
        },
      })
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === BOOKMARK_ERROR_CODES.ALREADY_EXISTS
    )

    const updated = await bridge.bookBookmarkLabelChange(
      "book-1",
      created.id,
      "Updated"
    )
    expect(updated.label).toBe("Updated")

    await expect(
      bridge.bookBookmarkLabelChange("book-1", created.id, "Updated")
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === BOOKMARK_ERROR_CODES.LABEL_UNCHANGED
    )

    const cleared = await bridge.bookBookmarkLabelClear("book-1", created.id)
    expect(cleared.label).toBeNull()

    await expect(
      bridge.bookBookmarkGet("other-book", created.id)
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === BOOKMARK_ERROR_CODES.NOT_FOUND
    )

    await bridge.bookBookmarkDelete("book-1", created.id)
    expect(await bridge.bookBookmarksList("book-1")).toEqual([])
  })

  it("manages mock highlights with color normalization, merge-on-update, and cross-page PDF filtering", async () => {
    const bridge = createMockReaderBridge()
    const epubLocator = {
      kind: "epub",
      spine_index: 0,
      href: "./OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:8)" },
    } as const

    const h1 = await bridge.bookHighlightCreate({
      bookId: "epub-1",
      locator: epubLocator,
      progression: 0.2,
      quote: "Hello world",
      appearance: { style: "highlight", color: "#ffeb3b" },
    })
    expect(h1.appearance.color).toBe("#FFEB3BFF")

    const idempotent = await bridge.bookHighlightCreate({
      bookId: "epub-1",
      locator: { ...epubLocator, href: "OEBPS/ch1.xhtml" },
      progression: 0.2,
      quote: "Hello world",
      appearance: { style: "highlight", color: "#FFEB3BFF" },
    })
    expect(idempotent.id).toBe(h1.id)

    const h2 = await bridge.bookHighlightCreate({
      bookId: "epub-1",
      locator: epubLocator,
      quote: "Hello world",
      appearance: { style: "underline", color: "#2196f3" },
    })
    expect(h2.id).not.toBe(h1.id)

    await expect(
      bridge.bookHighlightCreate({
        bookId: "epub-1",
        locator: epubLocator,
        quote: "Bad alpha",
        appearance: { style: "highlight", color: "#FF000010" },
      })
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === HIGHLIGHT_ERROR_CODES.COLOR_TOO_TRANSPARENT
    )

    await expect(
      bridge.bookHighlightAppearanceChange("epub-1", h2.id, {
        style: "underline",
        color: null,
      })
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === HIGHLIGHT_ERROR_CODES.MISSING_COLOR
    )

    const merged = await bridge.bookHighlightAppearanceChange(
      "epub-1",
      h2.id,
      {
        style: "highlight",
        color: "#FFEB3B",
      }
    )
    expect(merged.id).toBe(h1.id)
    await expect(
      bridge.bookHighlightGet("epub-1", h2.id)
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === HIGHLIGHT_ERROR_CODES.NOT_FOUND
    )

    const pdfHighlight = await bridge.bookHighlightCreate({
      bookId: "pdf-1",
      locator: {
        kind: "pdf",
        page_index: 2,
        target: {
          rects: [{ left: 0.1, top: 0.7, width: 0.6, height: 0.04 }],
          extra_pages: [
            {
              page_index: 3,
              rects: [{ left: 0.1, top: 0.1, width: 0.5, height: 0.04 }],
            },
          ],
        },
      },
      quote: "Spanning two pages",
      appearance: { style: "strikethrough", color: null },
    })

    expect(
      await bridge.bookHighlightsList("pdf-1", { pageIndex: 2 })
    ).toEqual([pdfHighlight])
    expect(
      await bridge.bookHighlightsList("pdf-1", { pageIndex: 3 })
    ).toEqual([pdfHighlight])
    expect(
      await bridge.bookHighlightsList("pdf-1", { pageIndex: 4 })
    ).toEqual([])

    await bridge.bookHighlightDelete("pdf-1", pdfHighlight.id)
    expect(await bridge.bookHighlightsList("pdf-1")).toEqual([])
  })
})
