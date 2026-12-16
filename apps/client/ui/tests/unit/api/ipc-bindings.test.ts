import { Channel } from "@tauri-apps/api/core"
import { describe, expect, it, vi } from "vitest"
import fakeReaderSource from "../../support/fake-reader.ts?raw"
import { commands, events } from "@shiro/ui-shared/api/bindings"
import {
  BOOK_FILE_ERROR_CODES,
  BOOKMARK_ERROR_CODES,
  HIGHLIGHT_ERROR_CODES,
  LOCATOR_ERROR_CODES,
  READER_ERROR_CODES,
} from "@shiro/ui-shared/api/error-codes"
import {
  CommandError,
  getCommandErrorCode,
  getCommandErrorId,
  getCommandErrorPayload,
  isCommandErrorPayload,
  reportUnknownIpcError,
} from "@shiro/ui-shared/api/ipc-error"
import {
  getBookCoverProtocolUrl,
  getCustomFontProtocolUrl,
  normalizeWorkspaceSwitchTarget,
  openReaderExternalUrl,
  setCoverUrlBase,
  toArrayBuffer,
} from "@shiro/ui-shared/api/ipc-helpers"
import { library } from "@shiro/ui-shared/api/library"
import {
  READER_COMMAND_ERROR_BY_CODE,
  READER_COMMAND_ERROR_BY_KEY,
} from "@shiro/ui-shared/features/reader/components/reader-viewport"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { enLocal } from "@shiro/ui-shared/lib/locales/en/local"
import { zhLocal } from "@shiro/ui-shared/lib/locales/zh/local"
import { makeCommandErrorPayload } from "../../support/builders"
import { FakeLibrary } from "../../support/fake-library"
import { installFakeReader } from "../../support/fake-reader"
import { tauriTestHost } from "../../support/mock-tauri"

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

describe("tauri-specta IPC bindings, helpers, and error parity", () => {
  describe("ipc-helpers", () => {
    it("normalizes trailing slashes, ignores blank cover bases, and encodes IDs", () => {
      expect(getBookCoverProtocolUrl("book 1/2")).toBe(
        "shiro-cover://localhost/book/book%201%2F2"
      )
      setCoverUrlBase("http://127.0.0.1:4123/covers")
      expect(getBookCoverProtocolUrl("abc")).toBe(
        "http://127.0.0.1:4123/covers/abc"
      )
      setCoverUrlBase("   ")
      expect(getBookCoverProtocolUrl("abc")).toBe(
        "http://127.0.0.1:4123/covers/abc"
      )
      expect(
        getCustomFontProtocolUrl("shiro-font://localhost/font", "font/1")
      ).toBe("shiro-font://localhost/font/font%2F1")
    })

    it("normalizes ArrayBuffer, full/sliced Uint8Array, and byte arrays into standalone ArrayBuffers", () => {
      const rawBuf = new Uint8Array([10, 20, 30]).buffer
      expect(toArrayBuffer(rawBuf)).toBe(rawBuf)

      const fullU8 = new Uint8Array([1, 2, 3])
      expect(toArrayBuffer(fullU8)).toBe(fullU8.buffer)

      const sliced = new Uint8Array([9, 10, 11, 12]).subarray(1, 3)
      const slicedBuf = toArrayBuffer(sliced)
      expect([...new Uint8Array(slicedBuf)]).toEqual([10, 11])

      const arrBuf = toArrayBuffer([7, 8, 9])
      expect([...new Uint8Array(arrBuf)]).toEqual([7, 8, 9])

      expect(() => toArrayBuffer("invalid")).toThrow(
        "Unexpected binary IPC response payload"
      )
      expect(() => toArrayBuffer(["bad"])).toThrow(
        "Expected numeric byte array from binary IPC response"
      )
    })

    it("normalizes workspace switch targets without leaking server_url", () => {
      expect(
        normalizeWorkspaceSwitchTarget({ mode: "unbound_local" })
      ).toEqual({ mode: "unbound_local" })
      expect(
        normalizeWorkspaceSwitchTarget({
          mode: "bound_remote",
          server_id: "srv-1",
          user_id: "usr-1",
          server_url: "https://sync.example.com",
        })
      ).toEqual({
        mode: "bound_remote",
        server_id: "srv-1",
        user_id: "usr-1",
      })
    })

    it("routes openReaderExternalUrl to Android bridge when present and falls back to Tauri IPC otherwise", async () => {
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

        await openReaderExternalUrl("https://example.org")
        expect(openExternalUrl).toHaveBeenCalledWith("https://example.org")
        expect(
          tauriTestHost.invokeCalls("reader_open_external_url")
        ).toHaveLength(0)

        await expect(
          openReaderExternalUrl("javascript:alert(1)")
        ).rejects.toThrow("Unsupported or invalid external URL")

        delete window.__SHIRO_ANDROID_READER__
        tauriTestHost.onInvoke("reader_open_external_url", () => undefined)
        await openReaderExternalUrl("mailto:hi@example.org")
        expect(
          tauriTestHost.invokeCalls("reader_open_external_url")[0]!.args
        ).toEqual({
          url: "mailto:hi@example.org",
        })
      } finally {
        window.__SHIRO_ANDROID_READER__ = prevBridge
      }
    })
  })

  describe("ipc-error", () => {
    it("recognizes valid CommandErrorPayload shapes and extracts code/errorId uniformly", () => {
      const valid = makeCommandErrorPayload({
        code: 2006,
        key: "library.book.not_found",
        errorId: "err-1",
      })
      const wrapped = new CommandError(valid)

      expect(isCommandErrorPayload(valid)).toBe(true)
      expect(isCommandErrorPayload(wrapped)).toBe(false)
      expect(isCommandErrorPayload({ code: 2006 })).toBe(false)
      expect(isCommandErrorPayload(null)).toBe(false)

      expect(getCommandErrorPayload(valid)).toBe(valid)
      expect(getCommandErrorPayload(wrapped)).toBe(valid)
      expect(getCommandErrorCode(valid)).toBe(2006)
      expect(getCommandErrorCode(wrapped)).toBe(2006)
      expect(getCommandErrorId(valid)).toBe("err-1")
      expect(getCommandErrorId(wrapped)).toBe("err-1")
    })

    it("suppresses local toast for structured payloads and notifies unknown error for unstructured errors", () => {
      const payload = makeCommandErrorPayload({
        code: 2006,
        key: "library.book.not_found",
      })
      reportUnknownIpcError(payload)
      reportUnknownIpcError(new CommandError(payload))
      expect(getErrorNotifications()).toHaveLength(0)

      reportUnknownIpcError(new Error("transport crashed"))
      expect(getErrorNotifications()).toHaveLength(1)
      expect(getErrorNotifications()[0]!.translation.key).toBe(
        "local.common.error.unknown"
      )
    })
  })

  describe("library facade and generated commands/events", () => {
    it("removes legacy pull commands from library facade and normalizes metadata patch fields", async () => {
      expect("listBooks" in library.bookshelf).toBe(false)
      expect("listArchivedBooks" in library.bookshelf).toBe(false)
      expect("listGroups" in library.group).toBe(false)
      expect("listTags" in library.tag).toBe(false)
      expect("getBookDetail" in library.bookshelf.book).toBe(false)

      const cmdIds: string[] = []
      tauriTestHost.onInvoke("book_metadata_edit", (args) => {
        cmdIds.push(String(args?.commandId ?? ""))
      })
      tauriTestHost.onInvoke("merge_books", (args) => {
        const input = args?.input as { readonly commandId?: unknown }
        cmdIds.push(String(input?.commandId ?? ""))
      })

      await library.bookshelf.book.editMetadata(
        "book-1",
        {
          subtitle: "   ",
          authors: ["Author One"],
          publisher: "Press",
        },
        "cmd-meta-1"
      )
      expect(tauriTestHost.invokeCalls("book_metadata_edit")[0]!.args).toEqual({
        commandId: "cmd-meta-1",
        id: "book-1",
        patch: {
          subtitle: null,
          authors: ["Author One"],
          publisher: "Press",
        },
      })

      const mergeCmd = createCommandId()
      await library.bookshelf.book.merge(
        {
          keepBookId: "keep-1",
          mergeBookIds: ["src-1", "src-2"],
        },
        mergeCmd
      )
      const mergeCalls = tauriTestHost.invokeCalls("merge_books")
      expect(mergeCalls).toHaveLength(2)
      expect(mergeCalls[0]!.args).toEqual({
        input: {
          commandId: mergeCmd,
          sourceBookId: "src-1",
          targetBookId: "keep-1",
        },
      })
      expect(cmdIds[2]).not.toBe(mergeCmd)

      tauriTestHost.onInvoke("book_rename", () => {
        throw new Error("boom")
      })
      await expect(library.bookshelf.book.rename("book-1", "X")).rejects.toThrow(
        "boom"
      )
      expect(getErrorNotifications()).toHaveLength(1)
    })

    it("dispatches generated commands with exact camelCase Tauri wire payloads", async () => {
      const fakeLib = new FakeLibrary()
      tauriTestHost.attachLibrary(fakeLib)
      installFakeReader()

      const receivedFrames: unknown[] = []
      const channel = new Channel((frame) => {
        receivedFrames.push(frame)
      })
      await commands.librarySessionConnect(channel as never)
      expect(
        tauriTestHost.invokeCalls("library_session_connect")[0]!.args
      ).toHaveProperty("channel")

      const cmdId = createCommandId()
      const win = await commands.readerOpenBook(
        "book-1",
        "h".repeat(64),
        "Sample Book",
        "EPUB",
        true
      )
      expect(win.tabs).toHaveLength(1)
      expect(tauriTestHost.invokeCalls("reader_open_book")[0]!.args).toEqual({
        bookId: "book-1",
        bookHash: "h".repeat(64),
        title: "Sample Book",
        format: "EPUB",
        newWindow: true,
      })

      await commands.readerUpdateTabState(
        win.windowId,
        win.tabs[0]!.tabId,
        "sess-1",
        null,
        0.5,
        null,
        null
      )
      expect(
        tauriTestHost.invokeCalls("reader_update_tab_state")[0]!.args
      ).toEqual({
        windowId: win.windowId,
        tabId: win.tabs[0]!.tabId,
        sessionId: "sess-1",
        currentLocator: null,
        fraction: 0.5,
        translationMode: null,
        targetLanguage: null,
      })

      await commands.syncLogin(cmdId, {
        serverUrl: "https://sync.shiro.local",
        username: "alice",
        password: "secret",
        deviceModel: "ShiroReader",
        deviceAlias: null,
      })
      expect(tauriTestHost.invokeCalls("sync_login")[0]!.args).toEqual({
        commandId: cmdId,
        input: {
          serverUrl: "https://sync.shiro.local",
          username: "alice",
          password: "secret",
          deviceModel: "ShiroReader",
          deviceAlias: null,
        },
      })
    })

    it("forwards typed Tauri events and honors unlisten", async () => {
      const errorPayloads: unknown[] = []
      const evictionPayloads: unknown[] = []
      const windowPayloads: unknown[] = []

      const unlistenErr = await events.shiroError.listen((e) => {
        errorPayloads.push(e.payload)
      })
      const unlistenEvict = await events.shiroBookEviction.listen((e) => {
        evictionPayloads.push(e.payload)
      })
      const unlistenWin = await events.shiroReaderWindowState.listen((e) => {
        windowPayloads.push(e.payload)
      })

      tauriTestHost.emitRustError({
        operationId: "op-1",
        errorId: "err-1",
        code: 2006,
        key: "library.book.not_found",
        locale: "en",
        message: "Book not found",
        itemId: null,
      })
      tauriTestHost.emitBookEviction({
        book_ids: ["b-1"],
        reason: "deleted",
      })
      tauriTestHost.emitReaderWindowState({
        windowId: "w-1",
        windowLabel: "reader-w-1",
        tabs: [],
        activeTabId: null,
        otherWindows: [],
        canCrossWindowPointerHitTest: true,
      })

      expect(errorPayloads).toHaveLength(1)
      expect(evictionPayloads).toEqual([{ book_ids: ["b-1"], reason: "deleted" }])
      expect(windowPayloads).toHaveLength(1)

      unlistenErr()
      unlistenEvict()
      unlistenWin()

      tauriTestHost.emitBookEviction({
        book_ids: ["b-2"],
        reason: "deleted",
      })
      expect(evictionPayloads).toHaveLength(1)
    })

    it("rejects opening missing local files with 2105 in FakeReader", async () => {
      installFakeReader({
        missingLocalFileBookIds: ["missing-book"],
      })

      await expect(
        commands.readerOpenBook("missing-book", null, null, "EPUB", true)
      ).rejects.toMatchObject({
        code: BOOK_FILE_ERROR_CODES.NOT_FOUND,
        key: "library.book.file.not_found",
      })
    })
  })

  describe("Rust error-catalog parity", () => {
    it("matches crates/error-catalog/src/catalog.rs 100% across error-codes, fake-reader, and reader-viewport locales", () => {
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
})
