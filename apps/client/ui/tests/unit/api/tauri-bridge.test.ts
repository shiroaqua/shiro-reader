import { Channel } from "@tauri-apps/api/core"
import { describe, expect, it } from "vitest"
import { library } from "@shiro/ui-shared/api/library"
import {
  CommandError,
  getBookCoverProtocolUrl,
  isCommandErrorPayload,
  listenClientNotifications,
  listenImportState,
  listenRuntimeState,
  listenRustErrors,
  listenSyncState,
  setCoverUrlBase,
  tauriBridge,
  type ClientNotificationEvent,
} from "@shiro/ui-shared/api/tauri-bridge"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import type {
  DirtyBookMetadataPatch,
  ServerDiscoveryInfo,
  SyncStatusSnapshot,
} from "@shiro/ui-shared/lib/types"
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

    it("provides DTO builders", () => {
      const localBook = buildBook({ id: "b-local" })
      expect(localBook.file_size).toBe(1_048_576)
      expect(localBook.group_id).toBeNull()

      const archivedBook = buildArchivedBook({
        id: "b-archived",
        group_id: "g-1",
      })
      expect(archivedBook.group_id).toBe("g-1")

      const detail = buildBookDetail({
        book_id: "b-local",
        group_id: "g-1",
      })
      expect(detail.metadata.book_id).toBe("b-local")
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

      await expect(
        tauriBridge.bookRename("b1", "Next", createCommandId())
      ).rejects.toThrow(CommandError)
      await expect(
        tauriBridge.bookRename("b1", "Next", createCommandId())
      ).rejects.toMatchObject({
        payload,
      })
      expect(getErrorNotifications()).toHaveLength(0)
    })

    it("notifies unknown local error when invoke rejects with an unstructured error", async () => {
      tauriTestHost.onInvoke("book_rename", () => {
        throw new Error("IPC pipe closed")
      })

      await expect(
        tauriBridge.bookRename("b1", "Next", createCommandId())
      ).rejects.toThrow("IPC pipe closed")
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
      const patch: DirtyBookMetadataPatch = {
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

      expect(
        await library.bookshelf.book.rename(
          "b1",
          "Dune Messiah",
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.editMetadata("b1", patch, createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.archive("b1", createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.archive.restoreBatch(["b2"], createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.archive.purgeBatch(["b2"], createCommandId())
      ).toBeUndefined()

      expect(tauriTestHost.invokeCalls("book_rename")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "b1",
        title: "Dune Messiah",
      })
      expect(tauriTestHost.invokeCalls("book_metadata_edit")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "b1",
        patch,
      })
      expect(tauriTestHost.invokeCalls("books_archive")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        ids: ["b1"],
      })
      expect(
        tauriTestHost.invokeCalls("archived_books_restore")[0]!.args
      ).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        ids: ["b2"],
      })
      expect(
        tauriTestHost.invokeCalls("archived_books_purge")[0]!.args
      ).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        ids: ["b2"],
      })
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
        await library.tag.define(
          {
            id: generatedTagId,
            name: "Author",
            parent_id: "root",
            color: "#000000",
            value_rule: { kind: "free_text" },
          },
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.tag.define(
          {
            id: "preset-tag-id",
            name: "Genre",
            parent_id: null,
            color: "#112233",
            value_rule: { kind: "flag_only" },
          },
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.tag.rename("t1", "Creator", createCommandId())
      ).toBeUndefined()
      expect(
        await library.tag.recolor("t1", "#75a9cc", createCommandId())
      ).toBeUndefined()
      expect(
        await library.tag.move("t1", null, createCommandId())
      ).toBeUndefined()
      expect(
        await library.tag.undefine("t1", "PROMOTE", createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.bindTag(
          "b1",
          {
            tag_id: "t1",
            value: "Alice",
          },
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.unbindTag("b1", "t1", createCommandId())
      ).toBeUndefined()

      const defineCalls = tauriTestHost.invokeCalls("tag_define")
      expect(defineCalls).toHaveLength(2)
      expect(defineCalls[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: generatedTagId,
        name: "Author",
        parentId: "root",
        color: "#000000",
        valueRule: { kind: "free_text" },
      })
      expect(defineCalls[1]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "preset-tag-id",
        name: "Genre",
        parentId: null,
        color: "#112233",
        valueRule: { kind: "flag_only" },
      })

      expect(tauriTestHost.invokeCalls("tag_rename")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "t1",
        name: "Creator",
      })
      expect(tauriTestHost.invokeCalls("tag_recolor")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "t1",
        color: "#75a9cc",
      })
      expect(tauriTestHost.invokeCalls("tag_move")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "t1",
        parentId: null,
      })
      expect(tauriTestHost.invokeCalls("tag_undefine")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "t1",
        strategy: "PROMOTE",
      })
      expect(tauriTestHost.invokeCalls("book_tag_bind")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        bookId: "b1",
        tagId: "t1",
        value: "Alice",
      })
      expect(tauriTestHost.invokeCalls("book_tag_unbind")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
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
        await library.group.create(
          {
            id: generatedGroupId,
            name: "Fiction",
            parent_id: null,
          },
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.group.create(
          {
            id: "preset-group-id",
            name: "SciFi",
            parent_id: "g-root",
          },
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.group.rename("g1", "Novels", createCommandId())
      ).toBeUndefined()
      expect(
        await library.group.move("g1", "g-parent", createCommandId())
      ).toBeUndefined()
      expect(
        await library.group.move("g1", null, createCommandId())
      ).toBeUndefined()
      expect(
        await library.group.dissolve("g1", createCommandId())
      ).toBeUndefined()
      expect(
        await library.group.archive("g1", createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.archive.restoreGroupsBatch(
          ["g1"],
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.bookshelf.archive.purgeGroupsBatch(
          ["g1"],
          createCommandId()
        )
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.moveToGroup("b1", "g2", createCommandId())
      ).toBeUndefined()
      expect(
        await library.bookshelf.book.moveBatchToGroup(
          ["b1", "b2"],
          null,
          createCommandId()
        )
      ).toBeUndefined()

      const createCalls = tauriTestHost.invokeCalls("group_create")
      expect(createCalls).toHaveLength(2)
      expect(createCalls[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: generatedGroupId,
        name: "Fiction",
        parentId: null,
      })
      expect(createCalls[1]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "preset-group-id",
        name: "SciFi",
        parentId: "g-root",
      })
      expect(tauriTestHost.invokeCalls("group_rename")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "g1",
        name: "Novels",
      })
      expect(
        tauriTestHost.invokeCalls("group_move").map((call) => call.args)
      ).toEqual([
        {
          commandId: expect.stringMatching(UUID_V7_REGEX),
          id: "g1",
          parentId: "g-parent",
        },
        {
          commandId: expect.stringMatching(UUID_V7_REGEX),
          id: "g1",
          parentId: null,
        },
      ])
      expect(tauriTestHost.invokeCalls("group_dissolve")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "g1",
      })
      expect(tauriTestHost.invokeCalls("group_archive")[0]!.args).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        id: "g1",
      })
      expect(
        tauriTestHost.invokeCalls("archived_groups_restore")[0]!.args
      ).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        ids: ["g1"],
      })
      expect(
        tauriTestHost.invokeCalls("archived_groups_purge")[0]!.args
      ).toEqual({
        commandId: expect.stringMatching(UUID_V7_REGEX),
        ids: ["g1"],
      })
      expect(
        tauriTestHost.invokeCalls("books_move_to_group").map((call) => call.args)
      ).toEqual([
        {
          commandId: expect.stringMatching(UUID_V7_REGEX),
          bookIds: ["b1"],
          groupId: "g2",
        },
        {
          commandId: expect.stringMatching(UUID_V7_REGEX),
          bookIds: ["b1", "b2"],
          groupId: null,
        },
      ])
    })

    it("maps manual merge, conflict inbox, and sync/workspace proxy commands", async () => {
      const boot = readyLocalState()
      const discovery: ServerDiscoveryInfo = {
        serverUrl: "https://sync.example.com",
        systemInfo: { server_id: "srv-1", protocol_version: 21 },
      }

      tauriTestHost.onInvoke("merge_books", () => undefined)
      tauriTestHost.onInvoke("merge_groups", () => undefined)
      tauriTestHost.onInvoke("merge_tags", () => undefined)
      tauriTestHost.onInvoke("conflict_inbox_list", () => [
        {
          commandId: "cmd-conflict-1",
          errorKey: "sync.conflict.book_deleted",
          detectedAt: 1710000000,
        },
      ])
      tauriTestHost.onInvoke("conflict_inbox_dismiss", () => undefined)
      tauriTestHost.onInvoke("sync_discover_server", () => discovery)
      tauriTestHost.onInvoke("sync_login", () => boot)
      tauriTestHost.onInvoke("sync_logout", () => boot)
      tauriTestHost.onInvoke("sync_switch_workspace", () => boot)
      tauriTestHost.onInvoke("sync_trigger_now", () => undefined)

      const mergeBooksCmd = createCommandId()
      const mergeGroupsCmd = createCommandId()
      const mergeTagsCmd = createCommandId()
      const dismissCmd = createCommandId()
      const loginCmd = createCommandId()
      const logoutCmd = createCommandId()
      const switchCmd = createCommandId()

      expect(
        await tauriBridge.mergeBooks(
          { keepBookId: "b-keep", mergeBookIds: ["b-src-1", "b-src-2"] },
          mergeBooksCmd
        )
      ).toBeUndefined()
      expect(
        await tauriBridge.mergeGroups(
          { keepGroupId: "g-keep", mergeGroupIds: ["g-src-1"] },
          mergeGroupsCmd
        )
      ).toBeUndefined()
      expect(
        await tauriBridge.mergeTags(
          { keepTagId: "t-keep", mergeTagIds: ["t-src-1"] },
          mergeTagsCmd
        )
      ).toBeUndefined()
      expect(await tauriBridge.conflictInboxList()).toEqual([
        {
          command_id: "cmd-conflict-1",
          error_code: "sync.conflict.book_deleted",
          detected_at: 1710000000,
        },
      ])
      expect(
        await tauriBridge.conflictInboxDismiss("cmd-conflict-1", dismissCmd)
      ).toBeUndefined()
      expect(
        await tauriBridge.syncDiscoverServer("https://sync.example.com")
      ).toEqual(discovery)
      expect(
        await tauriBridge.syncLogin(
          {
            serverUrl: "https://sync.example.com",
            username: "alice",
            password: "secret",
            upgradeLocalWorkspace: true,
            deviceModel: "Desktop",
            deviceAlias: "Office",
          },
          loginCmd
        )
      ).toEqual(boot)
      expect(await tauriBridge.syncLogout(logoutCmd)).toEqual(boot)
      expect(
        await tauriBridge.syncSwitchWorkspace(
          {
            mode: "bound_remote",
            server_id: "srv-1",
            user_id: "usr-1",
            server_url: "https://sync.example.com",
          },
          switchCmd
        )
      ).toEqual(boot)
      expect(await tauriBridge.syncTriggerNow()).toBeUndefined()

      expect(
        tauriTestHost.invokeCalls("merge_books").map((call) => call.args)
      ).toEqual([
        {
          input: {
            commandId: mergeBooksCmd,
            sourceBookId: "b-src-1",
            targetBookId: "b-keep",
          },
        },
        {
          input: {
            commandId: expect.stringMatching(UUID_V7_REGEX),
            sourceBookId: "b-src-2",
            targetBookId: "b-keep",
          },
        },
      ])
      expect(tauriTestHost.invokeCalls("merge_groups")[0]!.args).toEqual({
        input: {
          commandId: mergeGroupsCmd,
          sourceGroupId: "g-src-1",
          targetGroupId: "g-keep",
        },
      })
      expect(tauriTestHost.invokeCalls("merge_tags")[0]!.args).toEqual({
        input: {
          commandId: mergeTagsCmd,
          sourceTagId: "t-src-1",
          targetTagId: "t-keep",
        },
      })
      expect(
        tauriTestHost.invokeCalls("conflict_inbox_dismiss")[0]!.args
      ).toEqual({
        commandId: dismissCmd,
        targetCmdId: "cmd-conflict-1",
      })
      expect(
        tauriTestHost.invokeCalls("sync_discover_server")[0]!.args
      ).toEqual({ serverUrl: "https://sync.example.com" })
      expect(tauriTestHost.invokeCalls("sync_login")[0]!.args).toEqual({
        commandId: loginCmd,
        input: {
          serverUrl: "https://sync.example.com",
          username: "alice",
          password: "secret",
          deviceModel: "Desktop",
          deviceAlias: "Office",
        },
      })
      expect(tauriTestHost.invokeCalls("sync_logout")[0]!.args).toEqual({
        commandId: logoutCmd,
      })
      expect(
        tauriTestHost.invokeCalls("sync_switch_workspace")[0]!.args
      ).toEqual({
        commandId: switchCmd,
        target: {
          mode: "bound_remote",
          server_id: "srv-1",
          user_id: "usr-1",
        },
      })
      expect(tauriTestHost.invokeCalls("sync_trigger_now")).toHaveLength(1)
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

    it("forwards sync state and normalized client notification events and honors unlisten", async () => {
      const receivedSync: SyncStatusSnapshot[] = []
      const receivedNotifications: ClientNotificationEvent[] = []

      const unlistenSync = await listenSyncState((status) => {
        receivedSync.push(status)
      })
      const unlistenNotifications = await listenClientNotifications((event) => {
        receivedNotifications.push(event)
      })

      const onlineStatus: SyncStatusSnapshot = {
        connection: {
          state: "online_full_duplex",
          active_reading: true,
          clock_drift_paused: false,
        },
      }
      tauriTestHost.emitSyncState(onlineStatus)
      tauriTestHost.emitEvent("shiro://client-notification", {
        event: "conflict_inbox_updated",
        payload: [
          {
            commandId: "cmd-9",
            errorKey: "sync.conflict.tag_moved",
            detectedAt: 1710000100,
          },
        ],
      })
      tauriTestHost.emitEvent("shiro://client-notification", {
        event: "cas_transfer_progress",
        payload: { total_pending: 4, completed: 2 },
      })

      unlistenSync()
      unlistenNotifications()

      tauriTestHost.emitSyncState({
        connection: { state: "offline_local_only" },
      })
      tauriTestHost.emitClientNotification({
        event: "cas_transfer_progress",
        payload: { totalPending: 0, completed: 4 },
      })

      expect(receivedSync).toEqual([onlineStatus])
      expect(receivedNotifications).toEqual([
        {
          event: "conflict_inbox_updated",
          payload: [
            {
              command_id: "cmd-9",
              error_code: "sync.conflict.tag_moved",
              detected_at: 1710000100,
            },
          ],
        },
        {
          event: "cas_transfer_progress",
          payload: { totalPending: 4, completed: 2 },
        },
      ])
    })
  })
})
