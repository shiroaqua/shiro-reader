import { describe, expect, it, vi } from "vitest"
import fakeReaderSource from "../../support/fake-reader.ts?raw"
import {
  BOOK_FILE_ERROR_CODES,
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  LOCATOR_ERROR_CODES,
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
import {
  CommandError,
  RUST_BOOK_EVICTION_EVENT,
} from "@shiro/ui-shared/api/tauri-bridge"
import type {
  BookEvictionNotice,
  BookLatestPosition,
  CrossDeviceProgressPrompt,
  TelemetryEventInput,
} from "@shiro/ui-shared/lib/types"
import {
  READER_COMMAND_ERROR_BY_CODE,
  READER_COMMAND_ERROR_BY_KEY,
} from "@shiro/ui-shared/features/reader/components/reader-viewport"
import { normalizeBookFormat } from "@shiro/ui-shared/features/reader/contracts/engine"
import type { ReaderSettingsSnapshot } from "@shiro/ui-shared/features/reader/contracts/settings"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { enLocal } from "@shiro/ui-shared/lib/locales/en/local"
import { zhLocal } from "@shiro/ui-shared/lib/locales/zh/local"
import { makeCommandErrorPayload } from "../../support/builders"
import { createMockReaderBridge } from "../../support/fake-reader"
import { tauriTestHost } from "../../support/mock-tauri"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

interface CatalogParsedEntry {
  readonly variant: string
  readonly code: number
  readonly key: string
  readonly zh: string
  readonly en: string
}

interface NodeBuiltinFs {
  readFileSync(path: string, encoding: string): string
}

interface NodeBuiltinPath {
  resolve(...paths: string[]): string
}

function readErrorCatalogSource(): string {
  const proc = (
    globalThis as unknown as {
      process: {
        cwd(): string
        getBuiltinModule(id: string): unknown
      }
    }
  ).process
  const fs = proc.getBuiltinModule("node:fs") as NodeBuiltinFs
  const path = proc.getBuiltinModule("node:path") as NodeBuiltinPath
  return fs.readFileSync(
    path.resolve(proc.cwd(), "../../../crates/error-catalog/src/catalog.rs"),
    "utf8"
  )
}

function parseRustErrorCatalog(): ReadonlyMap<number, CatalogParsedEntry> {
  const catalogSource = readErrorCatalogSource()
  const byCode = new Map<number, CatalogParsedEntry>()
  const lineRegex =
    /^\s*([A-Za-z0-9_]+)\s*=>\s*\(\s*(\d+)\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)/gm
  let match: RegExpExecArray | null
  while ((match = lineRegex.exec(catalogSource)) !== null) {
    const code = Number.parseInt(match[2]!, 10)
    byCode.set(code, {
      variant: match[1]!,
      code,
      key: match[3]!,
      zh: match[4]!,
      en: match[5]!,
    })
  }
  return byCode
}

describe("reader-bridge", () => {
  it("normalizes ArrayBuffer and Uint8Array slices into standalone ArrayBuffers and removes annotation list methods", () => {
    const raw = new Uint8Array([10, 20, 30, 40, 50])
    const view = raw.subarray(1, 4)
    const buf = toArrayBuffer(view)
    expect(buf).toBeInstanceOf(ArrayBuffer)
    expect([...new Uint8Array(buf)]).toEqual([20, 30, 40])

    const direct = new Uint8Array([7, 8, 9])
    expect(toArrayBuffer(direct)).toBe(direct.buffer)
    expect(toArrayBuffer(direct.buffer)).toBe(direct.buffer)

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

    expect("bookBookmarksList" in tauriReaderBridge).toBe(false)
    expect("bookHighlightsList" in tauriReaderBridge).toBe(false)
    expect("CONFLICTING_SECTION_FILTER" in LOCATOR_ERROR_CODES).toBe(false)
    expect(BOOK_FILE_ERROR_CODES).toEqual({
      NOT_FOUND: 2105,
    })
  })

  it("maps session, void annotation write commands with caller-generated UUIDs, settings/fonts, and multi-window/tab/drag IPC commands accurately", async () => {
    const emptyWindowSnap: ReaderWindowSnapshot = {
      windowId: "win-1",
      windowLabel: "reader-win-1",
      tabs: [],
      activeTabId: null,
      otherWindows: [],
      canCrossWindowPointerHitTest: true,
    }
    const defaultSettingsSnap: ReaderSettingsSnapshot = {
      global: getDefaultReaderProfile(false),
      bookOverrides: {},
      customFonts: [],
      fontUrlBase: "shiro-font://localhost/font/",
      canEnumerateSystemFonts: true,
    }
    const sampleBookmarkLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "cfi" as const, cfi: "epubcfi(/6/2!/4/2/1:0)" },
    }
    const sampleHighlightLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)" },
    }

    // Register IPC handlers
    tauriTestHost.onInvoke("epub_open", () => ({
      sessionId: "sess-1",
      bookId: "book-1",
      fileSize: 512,
      entries: { "OEBPS/ch1.xhtml": 64 },
    }))
    tauriTestHost.onInvoke("epub_attach_or_open", () => ({
      sessionId: "sess-reattached",
      bookId: "book-1",
      fileSize: 512,
      entries: {},
    }))
    tauriTestHost.onInvoke("epub_read_entry", () => [65, 66, 67])
    tauriTestHost.onInvoke("epub_close", () => undefined)
    tauriTestHost.onInvoke("book_navigation", () => ({
      toc: [],
      linear_units: [],
      total_weight: 0,
    }))
    tauriTestHost.onInvoke("book_bookmark_add", () => undefined)
    tauriTestHost.onInvoke("book_bookmark_label_change", () => undefined)
    tauriTestHost.onInvoke("book_bookmark_label_clear", () => undefined)
    tauriTestHost.onInvoke("book_bookmark_remove", () => undefined)
    tauriTestHost.onInvoke("book_highlight_add", () => undefined)
    tauriTestHost.onInvoke("book_highlight_restyle", () => undefined)
    tauriTestHost.onInvoke("book_highlight_remove", () => undefined)
    tauriTestHost.onInvoke("reader_get_settings", () => defaultSettingsSnap)
    tauriTestHost.onInvoke(
      "reader_update_global_settings",
      () => defaultSettingsSnap
    )
    tauriTestHost.onInvoke(
      "reader_set_book_override",
      () => defaultSettingsSnap
    )
    tauriTestHost.onInvoke(
      "reader_reset_book_override",
      () => defaultSettingsSnap
    )
    tauriTestHost.onInvoke("reader_list_system_fonts", () => [
      { family: "Inter" },
    ])
    tauriTestHost.onInvoke(
      "reader_pick_and_import_font",
      () => defaultSettingsSnap
    )
    tauriTestHost.onInvoke(
      "reader_delete_custom_font",
      () => defaultSettingsSnap
    )
    tauriTestHost.onInvoke("reader_read_custom_font", () =>
      new Uint8Array([1, 2, 3, 4]).subarray(1, 3)
    )
    tauriTestHost.onInvoke("reader_open_book", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_get_window_snapshot", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_activate_tab", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_reorder_tabs", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_close_tab", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_update_tab_state", () => undefined)
    tauriTestHost.onInvoke("reader_report_tab_strip_metrics", () => undefined)
    tauriTestHost.onInvoke("reader_move_tab_to_window", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_tear_off_tab", () => emptyWindowSnap)
    tauriTestHost.onInvoke("reader_drag_start", () => undefined)
    tauriTestHost.onInvoke("reader_drag_over", () => undefined)
    tauriTestHost.onInvoke("reader_drag_commit", () => undefined)
    tauriTestHost.onInvoke("reader_drag_cancel", () => undefined)

    // 1. Session lifecycle
    const opened = await tauriReaderBridge.epubOpen("book-1")
    expect(opened.sessionId).toBe("sess-1")
    expect(tauriTestHost.invokeCalls("epub_open")[0]!.args).toEqual({
      bookId: "book-1",
    })

    await tauriReaderBridge.epubAttachOrOpen("book-1", "sess-prev")
    await tauriReaderBridge.epubAttachOrOpen("book-1", null)
    expect(
      tauriTestHost.invokeCalls("epub_attach_or_open").map((c) => c.args)
    ).toEqual([
      { bookId: "book-1", sessionId: "sess-prev" },
      { bookId: "book-1", sessionId: null },
    ])

    const entryBuf = await tauriReaderBridge.epubReadEntry(
      "sess-1",
      "OEBPS/ch1.xhtml"
    )
    expect([...new Uint8Array(entryBuf)]).toEqual([65, 66, 67])

    await tauriReaderBridge.epubClose("sess-1")
    expect(tauriTestHost.invokeCalls("epub_close")[0]!.args).toEqual({
      sessionId: "sess-1",
    })

    // 2. Navigation, Bookmarks, and Highlights write commands
    await tauriReaderBridge.bookNavigation("book-1")
    expect(tauriTestHost.invokeCalls("book_navigation")[0]!.args).toEqual({
      id: "book-1",
    })

    const generatedBmId = createCommandId()
    expect(generatedBmId).toMatch(UUID_V7_REGEX)
    const bmAddCmd1 = createCommandId()
    const bmAddCmd2 = createCommandId()
    const bmLabelCmd = createCommandId()
    const bmClearCmd = createCommandId()
    const bmRemoveCmd = createCommandId()

    expect(
      await tauriReaderBridge.bookBookmarkAdd(
        {
          id: generatedBmId,
          bookId: "book-1",
          locator: sampleBookmarkLocator,
        },
        bmAddCmd1
      )
    ).toBeUndefined()
    expect(
      await tauriReaderBridge.bookBookmarkAdd(
        {
          id: "custom-bm-id",
          bookId: "book-1",
          locator: sampleBookmarkLocator,
          progression: 0.4,
          label: "Chapter mark",
        },
        bmAddCmd2
      )
    ).toBeUndefined()

    const bmAddCalls = tauriTestHost.invokeCalls("book_bookmark_add")
    expect(bmAddCalls).toHaveLength(2)
    expect(bmAddCalls[0]!.args).toEqual({
      commandId: bmAddCmd1,
      id: generatedBmId,
      bookId: "book-1",
      locator: sampleBookmarkLocator,
      progression: null,
      label: null,
    })
    expect(bmAddCalls[1]!.args).toEqual({
      commandId: bmAddCmd2,
      id: "custom-bm-id",
      bookId: "book-1",
      locator: sampleBookmarkLocator,
      progression: 0.4,
      label: "Chapter mark",
    })

    expect(
      await tauriReaderBridge.bookBookmarkLabelChange(
        "book-1",
        "bm-1",
        "Renamed",
        bmLabelCmd
      )
    ).toBeUndefined()
    expect(
      tauriTestHost.invokeCalls("book_bookmark_label_change")[0]!.args
    ).toEqual({
      commandId: bmLabelCmd,
      bookId: "book-1",
      bookmarkId: "bm-1",
      label: "Renamed",
    })

    expect(
      await tauriReaderBridge.bookBookmarkLabelClear(
        "book-1",
        "bm-1",
        bmClearCmd
      )
    ).toBeUndefined()
    expect(
      tauriTestHost.invokeCalls("book_bookmark_label_clear")[0]!.args
    ).toEqual({
      commandId: bmClearCmd,
      bookId: "book-1",
      bookmarkId: "bm-1",
    })

    expect(
      await tauriReaderBridge.bookBookmarkRemove("book-1", "bm-1", bmRemoveCmd)
    ).toBeUndefined()
    expect(tauriTestHost.invokeCalls("book_bookmark_remove")[0]!.args).toEqual({
      commandId: bmRemoveCmd,
      bookId: "book-1",
      bookmarkId: "bm-1",
    })

    const generatedHlId = createCommandId()
    expect(generatedHlId).toMatch(UUID_V7_REGEX)
    const hlAddCmd1 = createCommandId()
    const hlAddCmd2 = createCommandId()
    const hlRestyleCmd = createCommandId()
    const hlRemoveCmd = createCommandId()

    expect(
      await tauriReaderBridge.bookHighlightAdd(
        {
          id: generatedHlId,
          bookId: "book-1",
          locator: sampleHighlightLocator,
          quote: "Hello",
          appearance: { style: "highlight", color: "#F6C445" },
        },
        hlAddCmd1
      )
    ).toBeUndefined()
    expect(
      await tauriReaderBridge.bookHighlightAdd(
        {
          id: "custom-hl-id",
          bookId: "book-1",
          locator: sampleHighlightLocator,
          progression: 0.25,
          quote: "World",
          appearance: { style: "underline", color: "#E06C75" },
        },
        hlAddCmd2
      )
    ).toBeUndefined()

    const hlAddCalls = tauriTestHost.invokeCalls("book_highlight_add")
    expect(hlAddCalls).toHaveLength(2)
    expect(hlAddCalls[0]!.args).toEqual({
      commandId: hlAddCmd1,
      id: generatedHlId,
      bookId: "book-1",
      locator: sampleHighlightLocator,
      progression: null,
      quote: "Hello",
      appearance: { style: "highlight", color: "#F6C445" },
    })
    expect(hlAddCalls[1]!.args).toEqual({
      commandId: hlAddCmd2,
      id: "custom-hl-id",
      bookId: "book-1",
      locator: sampleHighlightLocator,
      progression: 0.25,
      quote: "World",
      appearance: { style: "underline", color: "#E06C75" },
    })

    expect(
      await tauriReaderBridge.bookHighlightRestyle(
        "book-1",
        "hl-1",
        {
          style: "underline",
          color: "#E06C75",
        },
        hlRestyleCmd
      )
    ).toBeUndefined()
    expect(
      tauriTestHost.invokeCalls("book_highlight_restyle")[0]!.args
    ).toEqual({
      commandId: hlRestyleCmd,
      bookId: "book-1",
      highlightId: "hl-1",
      appearance: { style: "underline", color: "#E06C75" },
    })

    expect(
      await tauriReaderBridge.bookHighlightRemove("book-1", "hl-1", hlRemoveCmd)
    ).toBeUndefined()
    expect(
      tauriTestHost.invokeCalls("book_highlight_remove")[0]!.args
    ).toEqual({
      commandId: hlRemoveCmd,
      bookId: "book-1",
      highlightId: "hl-1",
    })

    // 3. Reader settings, system fonts, and custom fonts
    await tauriReaderBridge.readerGetSettings()
    expect(tauriTestHost.invokeCalls("reader_get_settings")).toHaveLength(1)

    await tauriReaderBridge.readerUpdateGlobalSettings(
      defaultSettingsSnap.global
    )
    expect(
      tauriTestHost.invokeCalls("reader_update_global_settings")[0]!.args
    ).toEqual({ settings: defaultSettingsSnap.global })

    await tauriReaderBridge.readerSetBookOverride("hash-1", {
      typography: { fontSizePx: 22 },
    })
    expect(
      tauriTestHost.invokeCalls("reader_set_book_override")[0]!.args
    ).toEqual({
      bookHash: "hash-1",
      patch: { typography: { fontSizePx: 22 } },
    })

    await tauriReaderBridge.readerResetBookOverride("hash-1")
    expect(
      tauriTestHost.invokeCalls("reader_reset_book_override")[0]!.args
    ).toEqual({ bookHash: "hash-1" })

    const sysFonts = await tauriReaderBridge.readerListSystemFonts()
    expect(sysFonts).toEqual([{ family: "Inter" }])

    await tauriReaderBridge.readerPickAndImportFont()
    expect(
      tauriTestHost.invokeCalls("reader_pick_and_import_font")
    ).toHaveLength(1)

    await tauriReaderBridge.readerDeleteCustomFont("font-del")
    expect(
      tauriTestHost.invokeCalls("reader_delete_custom_font")[0]!.args
    ).toEqual({ fontId: "font-del" })

    const fontBuf = await tauriReaderBridge.readerReadCustomFont("font-1")
    expect([...new Uint8Array(fontBuf)]).toEqual([2, 3])

    // 4. Desktop multi-window, tab strip, and drag IPC commands
    await tauriReaderBridge.readerOpenBook({
      bookId: "book-1",
      newWindow: true,
    })
    await tauriReaderBridge.readerOpenBook({
      bookId: "book-1",
      bookHash: "hash-1",
      title: "Tea",
      format: "EPUB",
      newWindow: false,
    })
    expect(
      tauriTestHost.invokeCalls("reader_open_book").map((c) => c.args)
    ).toEqual([
      {
        bookId: "book-1",
        bookHash: null,
        title: null,
        format: null,
        newWindow: true,
      },
      {
        bookId: "book-1",
        bookHash: "hash-1",
        title: "Tea",
        format: "EPUB",
        newWindow: false,
      },
    ])

    await tauriReaderBridge.readerGetWindowSnapshot("win-1")
    expect(
      tauriTestHost.invokeCalls("reader_get_window_snapshot")[0]!.args
    ).toEqual({ windowId: "win-1" })

    await tauriReaderBridge.readerActivateTab("win-1", "tab-2")
    expect(tauriTestHost.invokeCalls("reader_activate_tab")[0]!.args).toEqual({
      windowId: "win-1",
      tabId: "tab-2",
    })

    await tauriReaderBridge.readerReorderTabs("win-1", ["tab-2", "tab-1"])
    expect(tauriTestHost.invokeCalls("reader_reorder_tabs")[0]!.args).toEqual({
      windowId: "win-1",
      tabIds: ["tab-2", "tab-1"],
    })

    await tauriReaderBridge.readerCloseTab("win-1", "tab-1")
    expect(tauriTestHost.invokeCalls("reader_close_tab")[0]!.args).toEqual({
      windowId: "win-1",
      tabId: "tab-1",
    })

    await tauriReaderBridge.readerUpdateTabState({
      windowId: "win-1",
      tabId: "tab-1",
      sessionId: "sess-1",
      fraction: 0.5,
    })
    expect(
      tauriTestHost.invokeCalls("reader_update_tab_state")[0]!.args
    ).toEqual({
      windowId: "win-1",
      tabId: "tab-1",
      sessionId: "sess-1",
      currentLocator: null,
      fraction: 0.5,
      translationMode: null,
      targetLanguage: null,
    })

    await tauriReaderBridge.readerReportTabStripMetrics("win-1", 38, 120)
    expect(
      tauriTestHost.invokeCalls("reader_report_tab_strip_metrics")[0]!.args
    ).toEqual({ windowId: "win-1", heightPx: 38, dragWidthPx: 120 })

    await tauriReaderBridge.readerMoveTabToWindow("win-1", "tab-1", "win-2")
    await tauriReaderBridge.readerMoveTabToWindow("win-1", "tab-1", "win-2", 1)
    expect(
      tauriTestHost.invokeCalls("reader_move_tab_to_window").map((c) => c.args)
    ).toEqual([
      {
        sourceWindowId: "win-1",
        tabId: "tab-1",
        targetWindowId: "win-2",
        targetIndex: null,
      },
      {
        sourceWindowId: "win-1",
        tabId: "tab-1",
        targetWindowId: "win-2",
        targetIndex: 1,
      },
    ])

    await tauriReaderBridge.readerTearOffTab("win-1", "tab-1")
    await tauriReaderBridge.readerTearOffTab("win-1", "tab-1", 400, 220)
    expect(
      tauriTestHost.invokeCalls("reader_tear_off_tab").map((c) => c.args)
    ).toEqual([
      {
        sourceWindowId: "win-1",
        tabId: "tab-1",
        screenX: null,
        screenY: null,
      },
      {
        sourceWindowId: "win-1",
        tabId: "tab-1",
        screenX: 400,
        screenY: 220,
      },
    ])

    await tauriReaderBridge.readerDragStart("win-1", "tab-1")
    await tauriReaderBridge.readerDragOver("win-1", 120, 18)
    await tauriReaderBridge.readerDragCommit("win-1", 140, 20)
    await tauriReaderBridge.readerDragCancel("win-1")
    expect(tauriTestHost.invokeCalls("reader_drag_start")[0]!.args).toEqual({
      windowId: "win-1",
      tabId: "tab-1",
    })
    expect(tauriTestHost.invokeCalls("reader_drag_over")[0]!.args).toEqual({
      windowId: "win-1",
      clientX: 120,
      clientY: 18,
    })
    expect(tauriTestHost.invokeCalls("reader_drag_commit")[0]!.args).toEqual({
      windowId: "win-1",
      clientX: 140,
      clientY: 20,
    })
    expect(tauriTestHost.invokeCalls("reader_drag_cancel")[0]!.args).toEqual({
      windowId: "win-1",
    })
  })

  it("rejects opening missing local files with 2105 in MockReaderBridge", async () => {
    const bridge = createMockReaderBridge({
      missingLocalFileBookIds: ["local-missing-1"],
    })

    await expect(bridge.epubOpen("local-missing-1")).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === BOOK_FILE_ERROR_CODES.NOT_FOUND &&
        err.payload.key === "library.book.file.not_found"
    )
    await expect(
      bridge.readerOpenBook({ bookId: "local-missing-1", newWindow: false })
    ).rejects.toSatisfy(
      (err: unknown) =>
        err instanceof CommandError &&
        err.payload.code === BOOK_FILE_ERROR_CODES.NOT_FOUND
    )
  })

  it("wraps structured command errors without local notification and notifies local.common.error.unknown on unstructured exceptions", async () => {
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
    expect(getErrorNotifications()).toHaveLength(0)

    tauriTestHost.onInvoke("epub_open", () => {
      throw new Error("IPC channel disconnected")
    })
    await expect(tauriReaderBridge.epubOpen("book-1")).rejects.toThrow(
      "IPC channel disconnected"
    )
    expect(getErrorNotifications()).toHaveLength(1)
    expect(getErrorNotifications()[0]!.translation).toEqual({
      source: "local",
      key: "local.common.error.unknown",
    })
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

  it("maps local resume, cross-device progress, telemetry, book-close flush, and book eviction events", async () => {
    const localResume: BookLatestPosition = {
      bookId: "book-1",
      updatedAt: "2026-04-12T08:00:00Z",
      locator: {
        kind: "epub",
        spine_index: 1,
        href: "OEBPS/ch2.xhtml",
        target: { kind: "cfi", cfi: "epubcfi(/6/4!/4/2/1:0)" },
      },
      progression: 0.42,
    }
    const crossDevicePrompt: CrossDeviceProgressPrompt = {
      bookId: "book-1",
      newerRemoteDevices: [
        {
          deviceId: "dev-remote-1",
          deviceModel: "Pixel Tablet",
          deviceAlias: "Reading Tablet",
          platform: "android",
          updatedAt: "2026-04-12T09:15:00Z",
          locator: {
            kind: "epub",
            spine_index: 2,
            href: "OEBPS/ch3.xhtml",
            target: { kind: "start" },
          },
          progression: 0.68,
        },
      ],
    }
    const telemetrySample: TelemetryEventInput = {
      bookId: "book-1",
      sessionId: "sess-telemetry-1",
      monotonicMs: 1200,
      payload: {
        stream: "interaction_event",
        data: {
          kind: {
            event: "page_turn",
            detail: { direction: "forward", page_delta: 1 },
          },
        },
      },
    }
    const closeTail: TelemetryEventInput = {
      bookId: "book-1",
      sessionId: "sess-telemetry-1",
      monotonicMs: 4800,
      payload: {
        stream: "progress_sample",
        data: {
          locator: {
            format: "epub",
            resource_path: "OEBPS/ch2.xhtml",
            fragment: null,
            target: { kind: "cfi", value: "epubcfi(/6/4!/4/2/1:0)" },
          },
          chapter_index: 1,
          progression: 0.42,
          visible_start_offset: 0,
          visible_end_offset: 640,
          render_mode: "paginated",
          is_closing_flush: true,
        },
      },
    }
    const evictionNotice: BookEvictionNotice = {
      book_ids: ["book-1"],
      reason: "workspace_switched",
    }

    tauriTestHost.onInvoke("reader_get_local_resume", () => localResume)
    tauriTestHost.onInvoke(
      "reader_query_cross_device_progress",
      () => crossDevicePrompt
    )
    tauriTestHost.onInvoke("reader_record_telemetry", () => undefined)
    tauriTestHost.onInvoke("reader_flush_book_close", () => undefined)

    expect(tauriReaderBridge.readerGetLocalResume).toBeDefined()
    expect(tauriReaderBridge.readerQueryCrossDeviceProgress).toBeDefined()
    expect(tauriReaderBridge.readerRecordTelemetry).toBeDefined()
    expect(tauriReaderBridge.readerFlushBookClose).toBeDefined()
    expect(tauriReaderBridge.listenBookEviction).toBeDefined()

    expect(await tauriReaderBridge.readerGetLocalResume?.("book-1")).toEqual(
      localResume
    )
    expect(
      await tauriReaderBridge.readerQueryCrossDeviceProgress?.("book-1")
    ).toEqual(crossDevicePrompt)
    expect(
      await tauriReaderBridge.readerRecordTelemetry?.(telemetrySample)
    ).toBeUndefined()
    expect(
      await tauriReaderBridge.readerFlushBookClose?.("book-1", closeTail)
    ).toBeUndefined()

    expect(
      tauriTestHost.invokeCalls("reader_get_local_resume")[0]!.args
    ).toEqual({ bookId: "book-1" })
    expect(
      tauriTestHost.invokeCalls("reader_query_cross_device_progress")[0]!.args
    ).toEqual({ bookId: "book-1" })
    expect(
      tauriTestHost.invokeCalls("reader_record_telemetry")[0]!.args
    ).toEqual({ input: telemetrySample })
    expect(
      tauriTestHost.invokeCalls("reader_flush_book_close")[0]!.args
    ).toEqual({ bookId: "book-1", tail: closeTail })

    const evictionEvents: BookEvictionNotice[] = []
    const unlistenEviction = await tauriReaderBridge.listenBookEviction?.(
      (notice) => evictionEvents.push(notice)
    )
    tauriTestHost.emitEvent(RUST_BOOK_EVICTION_EVENT, evictionNotice)
    unlistenEviction?.()
    tauriTestHost.emitEvent(RUST_BOOK_EVICTION_EVENT, {
      book_ids: ["book-2"],
      reason: "deleted",
    })

    expect(evictionEvents).toEqual([evictionNotice])
  })

  it("routes readerOpenExternalUrl to Android bridge when present and falls back to Tauri IPC otherwise", async () => {
    const prevBridge = window.__SHIRO_ANDROID_READER__
    try {
      const openExternalUrl = vi
        .fn()
        .mockReturnValueOnce(true)
        .mockReturnValueOnce(false)
      window.__SHIRO_ANDROID_READER__ = {
        setSuppressSelectionMenu: vi.fn(),
        openExternalUrl,
      }

      await tauriReaderBridge.readerOpenExternalUrl("https://example.org")
      expect(openExternalUrl).toHaveBeenCalledWith("https://example.org")
      expect(
        tauriTestHost.invokeCalls("reader_open_external_url")
      ).toHaveLength(0)

      await expect(
        tauriReaderBridge.readerOpenExternalUrl("javascript:alert(1)")
      ).rejects.toThrow("Unsupported or invalid external URL")

      delete window.__SHIRO_ANDROID_READER__
      tauriTestHost.onInvoke("reader_open_external_url", () => undefined)
      await tauriReaderBridge.readerOpenExternalUrl("mailto:hi@example.org")
      expect(
        tauriTestHost.invokeCalls("reader_open_external_url")[0]!.args
      ).toEqual({
        url: "mailto:hi@example.org",
      })
    } finally {
      window.__SHIRO_ANDROID_READER__ = prevBridge
    }
  })

  it("matches crates/error-catalog/src/catalog.rs 100% across reader-bridge, fake-reader, and reader-viewport locales", () => {
    const catalog = parseRustErrorCatalog()
    expect(catalog.size).toBeGreaterThan(50)

    const assertCodeBlockMatchesPrefix = (
      codeMap: Readonly<Record<string, number>>,
      prefix: string,
      minCode: number,
      maxCode: number
    ) => {
      const catalogInRange = [...catalog.values()]
        .filter((entry) => entry.code >= minCode && entry.code <= maxCode)
        .map((entry) => entry.code)
        .sort((a, b) => a - b)

      const tsCodes = Object.values(codeMap).sort((a, b) => a - b)
      expect(tsCodes).toEqual(catalogInRange)

      for (const [name, code] of Object.entries(codeMap)) {
        const entry = catalog.get(code)
        expect(entry, `Missing catalog entry for ${name}=${code}`).toBeDefined()
        expect(entry!.key).toBe(`${prefix}${name.toLowerCase()}`)
      }
    }

    assertCodeBlockMatchesPrefix(
      READER_ERROR_CODES,
      "client.reader.",
      3101,
      3108
    )
    assertCodeBlockMatchesPrefix(
      LOCATOR_ERROR_CODES,
      "library.book.",
      2301,
      2310
    )
    assertCodeBlockMatchesPrefix(
      BOOKMARK_ERROR_CODES,
      "library.bookmark.",
      2351,
      2355
    )
    assertCodeBlockMatchesPrefix(
      HIGHLIGHT_ERROR_CODES,
      "library.highlight.",
      2401,
      2409
    )

    for (const [name, code] of Object.entries(BOOK_FILE_ERROR_CODES)) {
      const entry = catalog.get(code)
      expect(entry, `Missing catalog entry for ${name}=${code}`).toBeDefined()
      expect(entry!.key).toBe(`library.book.file.${name.toLowerCase()}`)
    }

    // Verify every createReaderCommandError(code, key) in tests/support/fake-reader.ts matches catalog.rs
    const constLookup: Record<string, number> = {}
    for (const [k, v] of Object.entries(BOOK_FILE_ERROR_CODES)) {
      constLookup[`BOOK_FILE_ERROR_CODES.${k}`] = v
    }
    for (const [k, v] of Object.entries(READER_ERROR_CODES)) {
      constLookup[`READER_ERROR_CODES.${k}`] = v
    }
    for (const [k, v] of Object.entries(LOCATOR_ERROR_CODES)) {
      constLookup[`LOCATOR_ERROR_CODES.${k}`] = v
    }
    for (const [k, v] of Object.entries(BOOKMARK_ERROR_CODES)) {
      constLookup[`BOOKMARK_ERROR_CODES.${k}`] = v
    }
    for (const [k, v] of Object.entries(HIGHLIGHT_ERROR_CODES)) {
      constLookup[`HIGHLIGHT_ERROR_CODES.${k}`] = v
    }

    const callRegex =
      /createReaderCommandError\(\s*([A-Z_]+_ERROR_CODES\.[A-Z_]+|\d+)\s*,\s*"([^"]+)"\s*\)/g
    let callMatch: RegExpExecArray | null
    let verifiedCalls = 0
    while ((callMatch = callRegex.exec(fakeReaderSource)) !== null) {
      const rawCode = callMatch[1]!
      const key = callMatch[2]!
      const code = /^\d+$/.test(rawCode)
        ? Number.parseInt(rawCode, 10)
        : constLookup[rawCode]
      expect(code, `Unresolved code token ${rawCode}`).toBeTypeOf("number")
      const entry = catalog.get(code!)
      expect(entry, `Unknown fake-reader error code ${code}`).toBeDefined()
      expect(entry!.key).toBe(key)
      verifiedCalls += 1
    }
    expect(verifiedCalls).toBeGreaterThanOrEqual(15)

    // Verify reader-viewport CommandError code/key mappings & zh/en localized copy match catalog.rs 100%
    for (const codeValue of Object.values(READER_ERROR_CODES)) {
      expect(READER_COMMAND_ERROR_BY_CODE[codeValue]).toBeDefined()
    }
    for (const [rawCode, localeKey] of Object.entries(
      READER_COMMAND_ERROR_BY_CODE
    )) {
      const code = Number.parseInt(rawCode, 10)
      const entry = catalog.get(code)
      expect(entry, `Missing catalog entry for mapped code ${code}`).toBeDefined()
      expect(READER_COMMAND_ERROR_BY_KEY[entry!.key]).toBe(localeKey)
      expect(zhLocal[localeKey]).toBe(entry!.zh)
      expect(enLocal[localeKey]).toBe(entry!.en)
    }
  })
})
