import { describe, expect, it, vi } from "vitest"
import {
  READER_ERROR_CODES,
  RUST_READER_SETTINGS_EVENT,
  RUST_READER_TAB_DROP_PREVIEW_EVENT,
  RUST_READER_WINDOW_STATE_EVENT,
  getCustomFontProtocolUrl,
  tauriReaderBridge,
  toArrayBuffer,
  type ReaderWindowSnapshot,
  type TabDropPreviewEvent,
} from "@shiro/ui-shared/api/reader-bridge"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { normalizeBookFormat } from "@shiro/ui-shared/features/reader/contracts/engine"
import type { ReaderSettingsSnapshot } from "@shiro/ui-shared/features/reader/contracts/settings"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { makeCommandErrorPayload } from "../../support/builders"
import { tauriTestHost } from "../../support/mock-tauri"

describe("reader-bridge", () => {
  it("normalizes ArrayBuffer and Uint8Array slices into standalone ArrayBuffers", () => {
    const raw = new Uint8Array([10, 20, 30, 40, 50])
    const view = raw.subarray(1, 4)
    const buf = toArrayBuffer(view)
    expect(buf).toBeInstanceOf(ArrayBuffer)
    expect([...new Uint8Array(buf)]).toEqual([20, 30, 40])

    const direct = new Uint8Array([7, 8, 9])
    expect(toArrayBuffer(direct)).toBe(direct.buffer)

    const numberArrBuf = toArrayBuffer([1, 2, 3])
    expect([...new Uint8Array(numberArrBuf)]).toEqual([1, 2, 3])

    expect(
      getCustomFontProtocolUrl("shiro-font://localhost/font", "abc123")
    ).toBe("shiro-font://localhost/font/abc123")
    expect(
      getCustomFontProtocolUrl("shiro-font://localhost/font/", "a/b")
    ).toBe("shiro-font://localhost/font/a%2Fb")
    expect(normalizeBookFormat("epub")).toBe("EPUB")
    expect(normalizeBookFormat(" PDF ")).toBe("PDF")
    expect(normalizeBookFormat("txt")).toBe("UNKNOWN")
  })

  it("maps IPC commands and converts binary responses for EPUB entries and custom fonts", async () => {
    tauriTestHost.onInvoke("epub_open", () => ({
      sessionId: "sess-1",
      bookId: "book-1",
      fileSize: 512,
      entries: { "OEBPS/ch1.xhtml": 64 },
    }))
    tauriTestHost.onInvoke("epub_read_entry", () => [65, 66, 67])
    tauriTestHost.onInvoke("reader_read_custom_font", () =>
      new Uint8Array([1, 2, 3, 4]).subarray(1, 3)
    )
    tauriTestHost.onInvoke("reader_open_book", () => ({
      windowId: "win-1",
      windowLabel: "reader-win-1",
      tabs: [],
      activeTabId: null,
      otherWindows: [],
      canCrossWindowPointerHitTest: true,
    }))
    tauriTestHost.onInvoke("reader_update_tab_state", () => undefined)
    tauriTestHost.onInvoke("book_navigation", () => ({
      toc: [],
      linear_units: [],
      total_weight: 0,
    }))

    const opened = await tauriReaderBridge.epubOpen("book-1")
    expect(opened.sessionId).toBe("sess-1")
    expect(tauriTestHost.invokeCalls("epub_open")[0]!.args).toEqual({
      bookId: "book-1",
    })

    const entryBuf = await tauriReaderBridge.epubReadEntry(
      "sess-1",
      "OEBPS/ch1.xhtml"
    )
    expect([...new Uint8Array(entryBuf)]).toEqual([65, 66, 67])

    const fontBuf = await tauriReaderBridge.readerReadCustomFont("font-1")
    expect([...new Uint8Array(fontBuf)]).toEqual([2, 3])

    await tauriReaderBridge.bookNavigation("book-1")
    expect(tauriTestHost.invokeCalls("book_navigation")[0]!.args).toEqual({
      id: "book-1",
    })

    await tauriReaderBridge.readerOpenBook({
      bookId: "book-1",
      newWindow: true,
    })
    expect(tauriTestHost.invokeCalls("reader_open_book")[0]!.args).toEqual({
      bookId: "book-1",
      bookHash: null,
      title: null,
      format: null,
      newWindow: true,
    })

    await tauriReaderBridge.readerUpdateTabState({
      windowId: "win-1",
      tabId: "tab-1",
      targetLanguage: null,
    })
    expect(
      tauriTestHost.invokeCalls("reader_update_tab_state")[0]!.args
    ).toEqual({
      windowId: "win-1",
      tabId: "tab-1",
      sessionId: null,
      currentLocator: null,
      fraction: null,
      translationMode: null,
      targetLanguage: "",
    })
  })

  it("wraps structured command errors into CommandError", async () => {
    const payload = makeCommandErrorPayload({
      code: READER_ERROR_CODES.ENTRY_NOT_FOUND,
      key: "client.reader.entry_not_found",
    })
    tauriTestHost.onInvoke("epub_read_entry", () => {
      throw payload
    })

    await expect(
      tauriReaderBridge.epubReadEntry("sess-1", "missing.xhtml")
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === READER_ERROR_CODES.ENTRY_NOT_FOUND
    )
  })

  it("subscribes to reader settings, window state, and tab drop preview events", async () => {
    const settingsEvents: ReaderSettingsSnapshot[] = []
    const windowEvents: ReaderWindowSnapshot[] = []
    const previewEvents: TabDropPreviewEvent[] = []

    const unlistenSettings = await tauriReaderBridge.listenReaderSettings(
      (snap) => settingsEvents.push(snap)
    )
    const unlistenWindow = await tauriReaderBridge.listenReaderWindowState(
      (snap) => windowEvents.push(snap)
    )
    const unlistenPreview = await tauriReaderBridge.listenReaderTabDropPreview(
      (ev) => previewEvents.push(ev)
    )

    const settingsSnap: ReaderSettingsSnapshot = {
      global: getDefaultReaderProfile(false),
      bookOverrides: {},
      customFonts: [],
      fontUrlBase: "shiro-font://localhost/font/",
      canEnumerateSystemFonts: true,
    }
    const windowSnap: ReaderWindowSnapshot = {
      windowId: "w1",
      windowLabel: "reader-w1",
      tabs: [],
      activeTabId: null,
      otherWindows: [],
      canCrossWindowPointerHitTest: true,
    }
    const previewEvent: TabDropPreviewEvent = {
      windowId: "w1",
      insertIndex: 1,
      draggingTabTitle: "Book",
    }

    tauriTestHost.emitEvent(RUST_READER_SETTINGS_EVENT, settingsSnap)
    tauriTestHost.emitEvent(RUST_READER_WINDOW_STATE_EVENT, windowSnap)
    tauriTestHost.emitEvent(RUST_READER_TAB_DROP_PREVIEW_EVENT, previewEvent)

    unlistenSettings()
    unlistenWindow()
    unlistenPreview()

    tauriTestHost.emitEvent(RUST_READER_SETTINGS_EVENT, settingsSnap)
    tauriTestHost.emitEvent(RUST_READER_WINDOW_STATE_EVENT, windowSnap)
    tauriTestHost.emitEvent(RUST_READER_TAB_DROP_PREVIEW_EVENT, previewEvent)

    expect(settingsEvents).toEqual([settingsSnap])
    expect(windowEvents).toEqual([windowSnap])
    expect(previewEvents).toEqual([previewEvent])
  })

  it("routes readerOpenExternalUrl to Android bridge when present and falls back to Tauri IPC otherwise", async () => {
    const prevBridge = window.__SHIRO_ANDROID_READER__
    try {
      const openExternalUrl = vi.fn().mockReturnValueOnce(true).mockReturnValueOnce(false)
      window.__SHIRO_ANDROID_READER__ = {
        setSuppressSelectionMenu: vi.fn(),
        openExternalUrl,
      }

      await tauriReaderBridge.readerOpenExternalUrl("https://example.com")
      expect(openExternalUrl).toHaveBeenCalledWith("https://example.com")
      expect(tauriTestHost.invokeCalls("reader_open_external_url")).toHaveLength(
        0
      )

      await expect(
        tauriReaderBridge.readerOpenExternalUrl("javascript:alert(1)")
      ).rejects.toThrow("Unsupported or invalid external URL")

      window.__SHIRO_ANDROID_READER__ = undefined
      tauriTestHost.onInvoke("reader_open_external_url", () => undefined)
      await tauriReaderBridge.readerOpenExternalUrl("https://example.org")
      expect(
        tauriTestHost.invokeCalls("reader_open_external_url")[0]!.args
      ).toEqual({ url: "https://example.org" })
    } finally {
      window.__SHIRO_ANDROID_READER__ = prevBridge
    }
  })
})
