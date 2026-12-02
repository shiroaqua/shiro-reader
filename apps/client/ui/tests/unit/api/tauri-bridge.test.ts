import { describe, expect, it } from "vitest"
import {
  CommandError,
  getBookCoverProtocolUrl,
  isCommandErrorPayload,
  listenImportState,
  listenRuntimeState,
  listenRustErrors,
  setCoverUrlBase,
  tauriBridge,
} from "@shiro/ui-shared/api/tauri-bridge"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import {
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  readyLocalState,
} from "../../support/builders"
import { tauriTestHost } from "../../support/mock-tauri"

describe("tauri-bridge", () => {
  describe("cover URL helpers", () => {
    it("normalizes trailing slashes, ignores blank bases, and encodes book IDs", () => {
      setCoverUrlBase("http://127.0.0.1:8080/covers")
      expect(getBookCoverProtocolUrl("book/1?a=1")).toBe(
        "http://127.0.0.1:8080/covers/book%2F1%3Fa%3D1"
      )

      setCoverUrlBase("   ")
      expect(getBookCoverProtocolUrl("abc")).toBe(
        "http://127.0.0.1:8080/covers/abc"
      )
    })
  })

  describe("error handling and CommandError", () => {
    it("recognizes valid CommandErrorPayload shapes and rejects incomplete values", () => {
      expect(isCommandErrorPayload(makeCommandErrorPayload())).toBe(true)
      expect(
        isCommandErrorPayload(makeCommandErrorPayload({ itemId: "book-1" }))
      ).toBe(true)
      expect(isCommandErrorPayload(null)).toBe(false)
      expect(isCommandErrorPayload({ key: "x" })).toBe(false)
      expect(
        isCommandErrorPayload({
          operationId: "op",
          errorId: "err",
          code: "4000",
          key: "k",
          itemId: null,
        })
      ).toBe(false)
    })

    it("wraps structured command errors into CommandError without emitting duplicate local notifications", async () => {
      const payload = makeCommandErrorPayload({ key: "library.book.not_found" })
      tauriTestHost.onInvoke("books_list", () => {
        throw payload
      })

      await expect(tauriBridge.booksList()).rejects.toThrow(CommandError)
      await expect(tauriBridge.booksList()).rejects.toMatchObject({ payload })
      expect(getErrorNotifications()).toHaveLength(0)
    })

    it("notifies unknown local error when invoke rejects with an unstructured error", async () => {
      tauriTestHost.onInvoke("books_list", () => {
        throw new Error("IPC pipe closed")
      })

      await expect(tauriBridge.booksList()).rejects.toThrow("IPC pipe closed")
      expect(getErrorNotifications()).toHaveLength(1)
      expect(getErrorNotifications()[0]!.translation).toEqual({
        source: "local",
        key: "local.common.error.unknown",
      })
    })
  })

  describe("command argument mapping and event listeners", () => {
    it("maps snake_case tag and binding fields to camelCase Tauri arguments", async () => {
      tauriTestHost.onInvoke("tag_define", () => ({
        id: "t1",
        name: "Author",
        parent_id: "root",
        color: "#000000",
        value_type: "text",
        value_regex: "[A-Z]+",
        created_at: "2026-01-15T10:00:00.000Z",
        updated_at: "2026-01-15T10:00:00.000Z",
      }))
      tauriTestHost.onInvoke("book_tag_bind", () => undefined)

      await tauriBridge.tagDefine({
        name: "Author",
        parent_id: "root",
        color: "#000000",
        value_type: "text",
      })
      await tauriBridge.bookTagBind("b1", { tag_id: "t1", value: "Alice" })

      expect(tauriTestHost.invokeCalls("tag_define")[0]!.args).toEqual({
        name: "Author",
        parentId: "root",
        color: "#000000",
        valueType: "text",
      })
      expect(tauriTestHost.invokeCalls("book_tag_bind")[0]!.args).toEqual({
        bookId: "b1",
        tagId: "t1",
        value: "Alice",
      })
    })

    it("maps complete book metadata edits to one IPC request", async () => {
      const metaPayload = {
        book_id: "b1",
        subtitle: "Annotated Edition",
        authors: ["Alice", "Bob"],
        publisher: "Shiro Press",
        published_date: "2025-08",
        language: "zh-TW",
        description: "Summary",
        identifier: "9780306406157",
        book_type: "EPUB",
        file_size: 1024,
        page_count: null,
        created_at: "2026-01-15T10:00:00.000Z",
        updated_at: "2026-01-15T10:00:00.000Z",
      }
      const editable = {
        subtitle: "Annotated Edition",
        authors: ["Alice", "Bob"],
        publisher: "Shiro Press",
        published_date: "2025-08",
        language: "zh-TW",
        description: "Summary",
        identifier: "9780306406157",
      }
      tauriTestHost.onInvoke("book_metadata_get", () => metaPayload)
      tauriTestHost.onInvoke("book_metadata_edit", () => undefined)

      expect(await tauriBridge.bookMetadataGet("b1")).toEqual(metaPayload)
      await tauriBridge.bookMetadataEdit("b1", editable)

      expect(
        tauriTestHost.invokeCalls("book_metadata_get")[0]!.args
      ).toEqual({ id: "b1" })
      expect(
        tauriTestHost.invokeCalls("book_metadata_edit")[0]!.args
      ).toEqual({ id: "b1", metadata: editable })
    })

    it("invokes concurrent import queue IPC commands with exact argument payloads", async () => {
      const snap = makeImportSnapshot({
        revision: 2,
        concurrency: 6,
        tasks: [makeImportTask({ id: 9, fileName: "novel.epub" })],
      })
      tauriTestHost.onInvoke("import_get_state", () => snap)
      tauriTestHost.onInvoke("import_pick_and_enqueue", () => snap)
      tauriTestHost.onInvoke("import_enqueue_paths", () => snap)
      tauriTestHost.onInvoke("import_retry_task", () => snap)
      tauriTestHost.onInvoke("import_cancel_task", () => snap)
      tauriTestHost.onInvoke("import_cancel_all", () => snap)
      tauriTestHost.onInvoke("import_dismiss_task", () => snap)
      tauriTestHost.onInvoke("import_dismiss_errors", () => snap)
      tauriTestHost.onInvoke("import_set_concurrency", () => snap)

      expect(await tauriBridge.importGetState()).toEqual(snap)
      expect(await tauriBridge.importPickAndEnqueue()).toEqual(snap)
      expect(await tauriBridge.importEnqueuePaths(["/books/a.epub"])).toEqual(
        snap
      )
      expect(await tauriBridge.importRetryTask(9)).toEqual(snap)
      expect(await tauriBridge.importCancelTask(9)).toEqual(snap)
      expect(await tauriBridge.importCancelAll()).toEqual(snap)
      expect(await tauriBridge.importDismissTask(9)).toEqual(snap)
      expect(await tauriBridge.importDismissErrors()).toEqual(snap)
      expect(await tauriBridge.importSetConcurrency(6)).toEqual(snap)

      expect(tauriTestHost.invokeCalls("import_enqueue_paths")[0]!.args).toEqual(
        { paths: ["/books/a.epub"] }
      )
      expect(tauriTestHost.invokeCalls("import_retry_task")[0]!.args).toEqual({
        taskId: 9,
      })
      expect(
        tauriTestHost.invokeCalls("import_set_concurrency")[0]!.args
      ).toEqual({ concurrency: 6 })
    })

    it("forwards Rust error, runtime state, and import state events and honors unlisten", async () => {
      const receivedErrors: string[] = []
      const receivedPhases: string[] = []
      const receivedRevisions: number[] = []

      const unlistenErrors = await listenRustErrors((event) => {
        receivedErrors.push(event.errorId)
      })
      const unlistenState = await listenRuntimeState((state) => {
        receivedPhases.push(state.phase)
      })
      const unlistenImports = await listenImportState((snapshot) => {
        receivedRevisions.push(snapshot.revision)
      })

      tauriTestHost.emitRustError(makeRustErrorEvent({ errorId: "e-1" }))
      tauriTestHost.emitRuntimeState(readyLocalState({ phase: "ready" }))
      tauriTestHost.emitImportState(makeImportSnapshot({ revision: 5 }))

      unlistenErrors()
      unlistenState()
      unlistenImports()

      tauriTestHost.emitRustError(makeRustErrorEvent({ errorId: "e-2" }))
      tauriTestHost.emitRuntimeState(
        readyLocalState({ phase: "startup_failed" })
      )
      tauriTestHost.emitImportState(makeImportSnapshot({ revision: 6 }))

      expect(receivedErrors).toEqual(["e-1"])
      expect(receivedPhases).toEqual(["ready"])
      expect(receivedRevisions).toEqual([5])
    })
  })
})
