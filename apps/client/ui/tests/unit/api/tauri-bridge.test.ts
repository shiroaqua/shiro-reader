import { describe, expect, it } from "vitest"
import {
  CommandError,
  getBookCoverProtocolUrl,
  isCommandErrorPayload,
  listenImportOpenUi,
  listenImportState,
  listenRuntimeState,
  listenRustErrors,
  setCoverUrlBase,
  tauriBridge,
} from "@shiro/ui-shared/api/tauri-bridge"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import {
  makeArchivedBook,
  makeBook,
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  makeTagNode,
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
          code: "2006",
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
    it("invokes lifecycle, settings, and platform commands with exact IPC arguments", async () => {
      const boot = readyLocalState()
      tauriTestHost.onInvoke("get_bootstrap_state", () => boot)
      tauriTestHost.onInvoke("update_settings", () => boot)
      tauriTestHost.onInvoke("set_app_locale", () => boot)
      tauriTestHost.onInvoke("set_app_theme", () => boot)
      tauriTestHost.onInvoke("pick_library_dir", () => "/chosen/library")
      tauriTestHost.onInvoke("repair_local_library_root", () => boot)
      tauriTestHost.onInvoke("reset_corrupted_settings", () => boot)
      tauriTestHost.onInvoke("retry_startup", () => boot)
      tauriTestHost.onInvoke("exit_app", () => undefined)
      tauriTestHost.onInvoke("trigger_long_press_haptic", () => undefined)

      expect(await tauriBridge.getBootstrapState()).toEqual(boot)
      expect(
        await tauriBridge.updateSettings({
          locale: "zh",
          localLibraryRoot: "/new/root",
        })
      ).toEqual(boot)
      expect(await tauriBridge.setAppLocale("zh")).toEqual(boot)
      expect(await tauriBridge.setAppTheme("green")).toEqual(boot)
      expect(await tauriBridge.pickLibraryDir()).toBe("/chosen/library")
      expect(await tauriBridge.repairLocalLibraryRoot("/fixed/root")).toEqual(
        boot
      )
      expect(await tauriBridge.resetCorruptedSettings()).toEqual(boot)
      expect(await tauriBridge.retryStartup()).toEqual(boot)
      await tauriBridge.exitApp()
      await tauriBridge.triggerLongPressHaptic()

      expect(tauriTestHost.invokeCalls("update_settings")[0]!.args).toEqual({
        request: { locale: "zh", localLibraryRoot: "/new/root" },
      })
      expect(tauriTestHost.invokeCalls("set_app_locale")[0]!.args).toEqual({
        locale: "zh",
      })
      expect(tauriTestHost.invokeCalls("set_app_theme")[0]!.args).toEqual({
        theme: "green",
      })
      expect(
        tauriTestHost.invokeCalls("repair_local_library_root")[0]!.args
      ).toEqual({ path: "/fixed/root" })
      expect(tauriTestHost.invokeCalls("reset_corrupted_settings")).toHaveLength(
        1
      )
      expect(tauriTestHost.invokeCalls("retry_startup")).toHaveLength(1)
      expect(tauriTestHost.invokeCalls("exit_app")).toHaveLength(1)
      expect(
        tauriTestHost.invokeCalls("trigger_long_press_haptic")
      ).toHaveLength(1)
    })

    it("invokes bookshelf, metadata, and archive commands with exact IPC arguments", async () => {
      const sampleBook = makeBook({ id: "b1", title: "Dune" })
      const sampleArchived = makeArchivedBook({ id: "b2", title: "Old" })
      const restoreResult = {
        operationId: "op-restore",
        restoredIds: ["b2"],
        failed: [],
      }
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

      tauriTestHost.onInvoke("books_list", () => [sampleBook])
      tauriTestHost.onInvoke("book_rename", () => undefined)
      tauriTestHost.onInvoke("book_metadata_get", () => metaPayload)
      tauriTestHost.onInvoke("book_metadata_edit", () => undefined)
      tauriTestHost.onInvoke("books_archive", () => undefined)
      tauriTestHost.onInvoke("archived_books_list", () => [sampleArchived])
      tauriTestHost.onInvoke("archived_books_restore", () => restoreResult)
      tauriTestHost.onInvoke("archived_books_purge", () => undefined)

      expect(await tauriBridge.booksList()).toEqual([sampleBook])
      await tauriBridge.bookRename("b1", "Dune Messiah")
      expect(await tauriBridge.bookMetadataGet("b1")).toEqual(metaPayload)
      await tauriBridge.bookMetadataEdit("b1", editable)
      await tauriBridge.booksArchive(["b1"])
      expect(await tauriBridge.archivedBooksList()).toEqual([sampleArchived])
      expect(await tauriBridge.archivedBooksRestore(["b2"])).toEqual(
        restoreResult
      )
      await tauriBridge.archivedBooksPurge(["b2"])

      expect(tauriTestHost.invokeCalls("book_rename")[0]!.args).toEqual({
        id: "b1",
        title: "Dune Messiah",
      })
      expect(tauriTestHost.invokeCalls("book_metadata_get")[0]!.args).toEqual({
        id: "b1",
      })
      expect(tauriTestHost.invokeCalls("book_metadata_edit")[0]!.args).toEqual({
        id: "b1",
        metadata: editable,
      })
      expect(tauriTestHost.invokeCalls("books_archive")[0]!.args).toEqual({
        ids: ["b1"],
      })
      expect(
        tauriTestHost.invokeCalls("archived_books_restore")[0]!.args
      ).toEqual({ ids: ["b2"] })
      expect(
        tauriTestHost.invokeCalls("archived_books_purge")[0]!.args
      ).toEqual({ ids: ["b2"] })
    })

    it("maps snake_case tag and binding commands to camelCase Tauri arguments", async () => {
      const tree = [makeTagNode({ id: "t1", name: "Author" })]
      tauriTestHost.onInvoke("tags_list", () => tree)
      tauriTestHost.onInvoke("tag_define", () => ({
        id: "t1",
        name: "Author",
        parent_id: "root",
        color: "#000000",
        value_type: "text",
        value_regex: null,
        created_at: "2026-01-15T10:00:00.000Z",
        updated_at: "2026-01-15T10:00:00.000Z",
      }))
      tauriTestHost.onInvoke("tag_rename", () => undefined)
      tauriTestHost.onInvoke("tag_recolor", () => undefined)
      tauriTestHost.onInvoke("tag_move", () => undefined)
      tauriTestHost.onInvoke("tag_undefine", () => undefined)
      tauriTestHost.onInvoke("book_tags_list", () => [
        { tag_id: "t1", value: "Alice" },
      ])
      tauriTestHost.onInvoke("book_tag_bind", () => undefined)
      tauriTestHost.onInvoke("book_tag_unbind", () => undefined)

      expect(await tauriBridge.tagsList()).toEqual(tree)
      await tauriBridge.tagDefine({
        name: "Author",
        parent_id: "root",
        color: "#000000",
        value_type: "text",
      })
      await tauriBridge.tagRename("t1", "Creator")
      await tauriBridge.tagRecolor("t1", "#75a9cc")
      await tauriBridge.tagMove("t1", null)
      await tauriBridge.tagUndefine("t1", "PROMOTE")
      expect(await tauriBridge.bookTagsList("b1")).toEqual([
        { tag_id: "t1", value: "Alice" },
      ])
      await tauriBridge.bookTagBind("b1", { tag_id: "t1", value: "Alice" })
      await tauriBridge.bookTagUnbind("b1", "t1")

      expect(tauriTestHost.invokeCalls("tag_define")[0]!.args).toEqual({
        name: "Author",
        parentId: "root",
        color: "#000000",
        valueType: "text",
      })
      expect(tauriTestHost.invokeCalls("tag_rename")[0]!.args).toEqual({
        id: "t1",
        name: "Creator",
      })
      expect(tauriTestHost.invokeCalls("tag_recolor")[0]!.args).toEqual({
        id: "t1",
        color: "#75a9cc",
      })
      expect(tauriTestHost.invokeCalls("tag_move")[0]!.args).toEqual({
        id: "t1",
        parentId: null,
      })
      expect(tauriTestHost.invokeCalls("tag_undefine")[0]!.args).toEqual({
        id: "t1",
        strategy: "PROMOTE",
      })
      expect(tauriTestHost.invokeCalls("book_tags_list")[0]!.args).toEqual({
        bookId: "b1",
      })
      expect(tauriTestHost.invokeCalls("book_tag_bind")[0]!.args).toEqual({
        bookId: "b1",
        tagId: "t1",
        value: "Alice",
      })
      expect(tauriTestHost.invokeCalls("book_tag_unbind")[0]!.args).toEqual({
        bookId: "b1",
        tagId: "t1",
      })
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
      tauriTestHost.onInvoke("import_consume_pending_open_ui", () => true)
      tauriTestHost.onInvoke("import_set_mobile_ui_open", () => undefined)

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
      expect(await tauriBridge.importConsumePendingOpenUi()).toBe(true)
      await tauriBridge.importSetMobileUiOpen(true)

      expect(
        tauriTestHost.invokeCalls("import_enqueue_paths")[0]!.args
      ).toEqual({ paths: ["/books/a.epub"] })
      expect(tauriTestHost.invokeCalls("import_retry_task")[0]!.args).toEqual({
        taskId: 9,
      })
      expect(tauriTestHost.invokeCalls("import_cancel_task")[0]!.args).toEqual({
        taskId: 9,
      })
      expect(tauriTestHost.invokeCalls("import_dismiss_task")[0]!.args).toEqual(
        { taskId: 9 }
      )
      expect(
        tauriTestHost.invokeCalls("import_set_concurrency")[0]!.args
      ).toEqual({ concurrency: 6 })
      expect(
        tauriTestHost.invokeCalls("import_set_mobile_ui_open")[0]!.args
      ).toEqual({ open: true })
    })

    it("forwards Rust error, runtime state, import state, and import open UI events and honors unlisten", async () => {
      const receivedErrors: string[] = []
      const receivedPhases: string[] = []
      const receivedRevisions: number[] = []
      let openUiCount = 0

      const unlistenErrors = await listenRustErrors((event) => {
        receivedErrors.push(event.errorId)
      })
      const unlistenState = await listenRuntimeState((state) => {
        receivedPhases.push(state.phase)
      })
      const unlistenImports = await listenImportState((snapshot) => {
        receivedRevisions.push(snapshot.revision)
      })
      const unlistenOpenUi = await listenImportOpenUi(() => {
        openUiCount += 1
      })

      tauriTestHost.emitRustError(makeRustErrorEvent({ errorId: "e-1" }))
      tauriTestHost.emitRuntimeState(readyLocalState({ phase: "ready" }))
      tauriTestHost.emitImportState(makeImportSnapshot({ revision: 5 }))
      tauriTestHost.emitImportOpenUi()

      unlistenErrors()
      unlistenState()
      unlistenImports()
      unlistenOpenUi()

      tauriTestHost.emitRustError(makeRustErrorEvent({ errorId: "e-2" }))
      tauriTestHost.emitRuntimeState(
        readyLocalState({ phase: "startup_failed" })
      )
      tauriTestHost.emitImportState(makeImportSnapshot({ revision: 6 }))
      tauriTestHost.emitImportOpenUi()

      expect(receivedErrors).toEqual(["e-1"])
      expect(receivedPhases).toEqual(["ready"])
      expect(receivedRevisions).toEqual([5])
      expect(openUiCount).toBe(1)
    })
  })
})
