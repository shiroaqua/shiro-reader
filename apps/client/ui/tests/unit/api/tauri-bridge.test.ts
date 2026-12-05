import { Channel } from "@tauri-apps/api/core"
import { describe, expect, it } from "vitest"
import { library } from "@shiro/ui-shared/api/library"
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
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { enLocal } from "@shiro/ui-shared/lib/locales/en/local"
import { zhLocal } from "@shiro/ui-shared/lib/locales/zh/local"
import type {
  LibraryRegion,
  LibraryRegionFrame,
} from "@shiro/ui-shared/region/types"
import {
  buildArchivedBook,
  buildBook,
  buildBookDetail,
  buildBookTagIndexEntry,
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  readyLocalState,
} from "../../support/builders"
import { tauriTestHost } from "../../support/mock-tauri"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/

describe("tauri-bridge", () => {
  describe("cover URL helpers and builders/locales", () => {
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

    it("provides symmetric not-downloaded locales and upgraded DTO builders", () => {
      expect(zhLocal["local.book.not_downloaded"]).toBe("未下载")
      expect(enLocal["local.book.not_downloaded"]).toBe("Not downloaded")
      expect(zhLocal["local.reader.error.book_file_not_downloaded"]).toBe(
        "书籍文件尚未下载到本地。"
      )
      expect(enLocal["local.reader.error.book_file_not_downloaded"]).toBe(
        "The book file has not been downloaded to this device."
      )

      const localBook = buildBook({ id: "b-local" })
      expect(localBook.file_size).toBe(1_048_576)
      expect(localBook.sync_state).toBe("local_only")
      expect(localBook.has_local_file).toBe(true)
      expect(localBook.group_id).toBeNull()

      const cloudArchived = buildArchivedBook({
        id: "b-cloud",
        sync_state: "cloud_synced",
        has_local_file: false,
        group_id: "g-1",
      })
      expect(cloudArchived.sync_state).toBe("cloud_synced")
      expect(cloudArchived.has_local_file).toBe(false)
      expect(cloudArchived.group_id).toBe("g-1")

      const detail = buildBookDetail({
        book_id: "b-local",
        sync_state: "cloud_synced",
        has_local_file: false,
        group_id: "g-1",
      })
      expect(detail.metadata.book_id).toBe("b-local")
      expect(detail.sync_state).toBe("cloud_synced")
      expect(detail.has_local_file).toBe(false)
      expect(detail.group_id).toBe("g-1")

      const tagIndex = buildBookTagIndexEntry({
        book_id: "b-local",
        tags: [{ tag_id: "t-1", value: null }],
      })
      expect(tagIndex).toEqual({
        book_id: "b-local",
        tags: [{ tag_id: "t-1", value: null }],
      })
    })
  })

  describe("removed pull methods", () => {
    it("removes all 5 library pull commands from tauriBridge and library facade", () => {
      expect("booksList" in tauriBridge).toBe(false)
      expect("archivedBooksList" in tauriBridge).toBe(false)
      expect("bookMetadataGet" in tauriBridge).toBe(false)
      expect("tagsList" in tauriBridge).toBe(false)
      expect("bookTagsList" in tauriBridge).toBe(false)

      expect("list" in library.bookshelf.book).toBe(false)
      expect("getMetadata" in library.bookshelf.book).toBe(false)
      expect("getTags" in library.bookshelf.book).toBe(false)
      expect("list" in library.bookshelf.archive).toBe(false)
      expect("list" in library.tag).toBe(false)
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
      tauriTestHost.onInvoke("book_rename", () => {
        throw payload
      })

      await expect(tauriBridge.bookRename("b1", "Next")).rejects.toThrow(
        CommandError
      )
      await expect(tauriBridge.bookRename("b1", "Next")).rejects.toMatchObject({
        payload,
      })
      expect(getErrorNotifications()).toHaveLength(0)
    })

    it("notifies unknown local error when invoke rejects with an unstructured error", async () => {
      tauriTestHost.onInvoke("book_rename", () => {
        throw new Error("IPC pipe closed")
      })

      await expect(tauriBridge.bookRename("b1", "Next")).rejects.toThrow(
        "IPC pipe closed"
      )
      expect(getErrorNotifications()).toHaveLength(1)
      expect(getErrorNotifications()[0]!.translation).toEqual({
        source: "local",
        key: "local.common.error.unknown",
      })
    })
  })

  describe("command argument mapping and event listeners", () => {
    it("invokes library region session commands with exact wire payloads", async () => {
      tauriTestHost.onInvoke("library_session_connect", () => undefined)
      tauriTestHost.onInvoke("library_subscribe", () => undefined)
      tauriTestHost.onInvoke("library_unsubscribe", () => undefined)

      const receivedFrames: LibraryRegionFrame[] = []
      const channel = new Channel<LibraryRegionFrame>((frame) => {
        receivedFrames.push(frame)
      })

      await tauriBridge.librarySessionConnect(channel)
      expect(
        tauriTestHost.invokeCalls("library_session_connect")[0]!.args
      ).toEqual({ channel })

      const allRegions: readonly LibraryRegion[] = [
        { kind: "bookshelf" },
        { kind: "archived_items" },
        { kind: "group_tree" },
        { kind: "tag_tree" },
        { kind: "bookshelf_tag_index" },
        { kind: "book_detail", bookId: "book-42" },
        { kind: "book_bookmarks", bookId: "book-42" },
        { kind: "book_highlights", bookId: "book-42" },
      ]

      for (const region of allRegions) {
        await tauriBridge.librarySubscribe(region)
        await tauriBridge.libraryUnsubscribe(region)
      }

      expect(
        tauriTestHost.invokeCalls("library_subscribe").map((c) => c.args)
      ).toEqual(allRegions.map((region) => ({ region })))
      expect(
        tauriTestHost.invokeCalls("library_unsubscribe").map((c) => c.args)
      ).toEqual(allRegions.map((region) => ({ region })))

      tauriTestHost.pushRegionFrame({
        frame: "snapshot",
        region: { kind: "bookshelf" },
        rev: 1,
        data: [],
      })
      expect(receivedFrames).toHaveLength(1)
    })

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

    it("invokes bookshelf, metadata, and archive write commands returning Promise<void>", async () => {
      const editable = {
        subtitle: "Annotated Edition",
        authors: ["Alice", "Bob"],
        publisher: "Shiro Press",
        published_date: "2025-08",
        language: "zh-TW",
        description: "Summary",
        identifier: "9780306406157",
      }

      tauriTestHost.onInvoke("book_rename", () => undefined)
      tauriTestHost.onInvoke("book_metadata_edit", () => undefined)
      tauriTestHost.onInvoke("books_archive", () => undefined)
      tauriTestHost.onInvoke("archived_books_restore", () => undefined)
      tauriTestHost.onInvoke("archived_books_purge", () => undefined)

      expect(await library.bookshelf.book.rename("b1", "Dune Messiah")).toBeUndefined()
      expect(
        await library.bookshelf.book.editMetadata("b1", editable)
      ).toBeUndefined()
      expect(await library.bookshelf.book.archive("b1")).toBeUndefined()
      expect(
        await library.bookshelf.archive.restoreBatch(["b2"])
      ).toBeUndefined()
      expect(await library.bookshelf.archive.purgeBatch(["b2"])).toBeUndefined()

      expect(tauriTestHost.invokeCalls("book_rename")[0]!.args).toEqual({
        id: "b1",
        title: "Dune Messiah",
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

    it("maps tag and binding write commands with caller-generated UUIDs and camelCase Tauri arguments", async () => {
      tauriTestHost.onInvoke("tag_define", () => undefined)
      tauriTestHost.onInvoke("tag_rename", () => undefined)
      tauriTestHost.onInvoke("tag_recolor", () => undefined)
      tauriTestHost.onInvoke("tag_move", () => undefined)
      tauriTestHost.onInvoke("tag_undefine", () => undefined)
      tauriTestHost.onInvoke("book_tag_bind", () => undefined)
      tauriTestHost.onInvoke("book_tag_unbind", () => undefined)

      const generatedTagId = createCommandId()
      expect(generatedTagId).toMatch(UUID_V7_REGEX)
      expect(createCommandId()).not.toBe(generatedTagId)

      expect(
        await library.tag.define({
          id: generatedTagId,
          name: "Author",
          parent_id: "root",
          color: "#000000",
          value_type: "text",
        })
      ).toBeUndefined()
      expect(
        await library.tag.define({
          id: "preset-tag-id",
          name: "Genre",
          parent_id: null,
          color: "#112233",
          value_type: "none",
        })
      ).toBeUndefined()
      await library.tag.rename("t1", "Creator")
      await library.tag.recolor("t1", "#75a9cc")
      await library.tag.move("t1", null)
      await library.tag.undefine("t1", "PROMOTE")
      await library.bookshelf.book.bindTag("b1", {
        tag_id: "t1",
        value: "Alice",
      })
      await library.bookshelf.book.unbindTag("b1", "t1")

      const defineCalls = tauriTestHost.invokeCalls("tag_define")
      expect(defineCalls).toHaveLength(2)
      expect(defineCalls[0]!.args).toEqual({
        id: generatedTagId,
        name: "Author",
        parentId: "root",
        color: "#000000",
        valueType: "text",
      })
      expect(defineCalls[1]!.args).toEqual({
        id: "preset-tag-id",
        name: "Genre",
        parentId: null,
        color: "#112233",
        valueType: "none",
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

    it("maps group, archived-group, and book-move commands with caller-generated UUIDs and camelCase args", async () => {
      tauriTestHost.onInvoke("group_create", () => undefined)
      tauriTestHost.onInvoke("group_rename", () => undefined)
      tauriTestHost.onInvoke("group_move", () => undefined)
      tauriTestHost.onInvoke("group_dissolve", () => undefined)
      tauriTestHost.onInvoke("group_archive", () => undefined)
      tauriTestHost.onInvoke("archived_groups_restore", () => undefined)
      tauriTestHost.onInvoke("archived_groups_purge", () => undefined)
      tauriTestHost.onInvoke("books_move_to_group", () => undefined)

      const generatedGroupId = createCommandId()
      expect(generatedGroupId).toMatch(UUID_V7_REGEX)

      expect(
        await library.group.create({
          id: generatedGroupId,
          name: "Fiction",
          parent_id: null,
        })
      ).toBeUndefined()
      expect(
        await library.group.create({
          id: "preset-group-id",
          name: "SciFi",
          parent_id: "g-root",
        })
      ).toBeUndefined()
      await library.group.rename("g1", "Novels")
      await library.group.move("g1", "g-parent")
      await library.group.move("g1", null)
      await library.group.dissolve("g1")
      await library.group.archive("g1")
      await library.bookshelf.archive.restoreGroupsBatch(["g1"])
      await library.bookshelf.archive.purgeGroupsBatch(["g1"])
      await library.bookshelf.book.moveToGroup("b1", "g2")
      await library.bookshelf.book.moveBatchToGroup(["b1", "b2"], null)

      const createCalls = tauriTestHost.invokeCalls("group_create")
      expect(createCalls).toHaveLength(2)
      expect(createCalls[0]!.args).toEqual({
        id: generatedGroupId,
        name: "Fiction",
        parentId: null,
      })
      expect(createCalls[1]!.args).toEqual({
        id: "preset-group-id",
        name: "SciFi",
        parentId: "g-root",
      })
      expect(tauriTestHost.invokeCalls("group_rename")[0]!.args).toEqual({
        id: "g1",
        name: "Novels",
      })
      expect(
        tauriTestHost.invokeCalls("group_move").map((call) => call.args)
      ).toEqual([
        { id: "g1", parentId: "g-parent" },
        { id: "g1", parentId: null },
      ])
      expect(tauriTestHost.invokeCalls("group_dissolve")[0]!.args).toEqual({
        id: "g1",
      })
      expect(tauriTestHost.invokeCalls("group_archive")[0]!.args).toEqual({
        id: "g1",
      })
      expect(
        tauriTestHost.invokeCalls("archived_groups_restore")[0]!.args
      ).toEqual({ ids: ["g1"] })
      expect(
        tauriTestHost.invokeCalls("archived_groups_purge")[0]!.args
      ).toEqual({ ids: ["g1"] })
      expect(
        tauriTestHost.invokeCalls("books_move_to_group").map((call) => call.args)
      ).toEqual([
        { bookIds: ["b1"], groupId: "g2" },
        { bookIds: ["b1", "b2"], groupId: null },
      ])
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
      tauriTestHost.onInvoke("import_clear_completed", () => snap)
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
      expect(await tauriBridge.importClearCompleted()).toEqual(snap)
      expect(await tauriBridge.importSetConcurrency(6)).toEqual(snap)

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
