import { StrictMode, useState } from "react"
import { act, render, renderHook, screen, waitFor } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import {
  HIGHLIGHT_ERROR_CODES,
  setReaderBridgeForTest,
} from "@shiro/ui-shared/api/reader-bridge"
import {
  CommandError,
  listenRustErrors,
  tauriBridge,
} from "@shiro/ui-shared/api/tauri-bridge"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import type {
  ArchivedItem,
  Book,
  BookDetail,
  ConflictInboxItem,
  CrossDeviceProgressPrompt,
  GroupTreeNode,
  SyncStatusSnapshot,
} from "@shiro/ui-shared/lib/types"
import {
  REGION_UNSUBSCRIBE_GRACE_MS,
  dismissCrossDeviceProgress,
  getRegionSnapshot,
  getRegionState,
  handleWorkspaceSwitchReset,
  resetClientNotificationStoresForTest,
  resetRegionStore,
  subscribeRegion,
  useCasTransferProgress,
  useConflictInbox,
  useCrossDeviceProgress,
  useLibraryRegion,
  useSyncStatus,
  type LibraryRegion,
  type LibraryRegionFrame,
} from "@shiro/ui-shared/region"
import {
  buildArchivedBook,
  buildBook,
  buildGroupTreeNode,
  buildTagNode,
} from "../../support/builders"
import { FakeLibrary } from "../../support/fake-library"
import { createMockReaderBridge } from "../../support/fake-reader"
import { tauriTestHost } from "../../support/mock-tauri"

describe("RegionStore and useLibraryRegion", () => {
  it("lazily connects session on first real subscription, preserves FIFO command order, and retries after connect failure", async () => {
    const order: string[] = []
    let failFirstConnect = true

    tauriTestHost.onInvoke("library_session_connect", async () => {
      order.push("connect")
      if (failFirstConnect) {
        failFirstConnect = false
        throw new Error("transient connect failure")
      }
      await Promise.resolve()
    })
    tauriTestHost.onInvoke("library_subscribe", async (args) => {
      const region = args?.region as LibraryRegion
      order.push(`subscribe:${region.kind}`)
      if (region.kind === "bookshelf") {
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region,
          rev: 1,
          data: [],
        })
      } else if (region.kind === "tag_tree") {
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region,
          rev: 1,
          data: [],
        })
      }
    })
    tauriTestHost.onInvoke("library_unsubscribe", async (args) => {
      const region = args?.region as LibraryRegion
      order.push(`unsubscribe:${region.kind}`)
    })

    // No IPC before first subscription
    expect(tauriTestHost.invokeCalls()).toHaveLength(0)

    // First attempt fails connect -> should not deadlock queue
    const unsubBooks = subscribeRegion({ kind: "bookshelf" }, () => {})
    await waitFor(() => {
      expect(order).toEqual(["connect"])
    })
    expect(getRegionSnapshot({ kind: "bookshelf" })).toBeUndefined()

    // Second subscription retries connect and also recovers the mounted bookshelf slot!
    const unsubTags = subscribeRegion({ kind: "tag_tree" }, () => {})
    await waitFor(() => {
      expect(getRegionSnapshot({ kind: "bookshelf" })).toEqual([])
      expect(getRegionSnapshot({ kind: "tag_tree" })).toEqual([])
    })

    expect(order).toEqual([
      "connect",
      "connect",
      "subscribe:tag_tree",
      "subscribe:bookshelf",
    ])

    vi.useFakeTimers()
    unsubBooks()
    unsubTags()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REGION_UNSUBSCRIBE_GRACE_MS + 5)
    })

    expect(order.slice(4)).toEqual([
      "unsubscribe:bookshelf",
      "unsubscribe:tag_tree",
    ])
  })

  it("merges snapshot and keyed_diff while keeping untouched item references === and heals baseRev gaps automatically", async () => {
    const b1 = buildBook({ id: "b1", title: "Alpha" })
    const b2 = buildBook({ id: "b2", title: "Beta" })
    const b3 = buildBook({ id: "b3", title: "Gamma" })

    let subscribeCalls = 0
    tauriTestHost.onInvoke("library_session_connect", () => undefined)
    tauriTestHost.onInvoke("library_subscribe", () => {
      subscribeCalls += 1
      if (subscribeCalls === 1) {
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region: { kind: "bookshelf" },
          rev: 1,
          data: [b1, b2, b3],
        })
      } else {
        // Resynced snapshot after gap
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region: { kind: "bookshelf" },
          rev: 10,
          data: [b1, b3],
        })
      }
    })
    tauriTestHost.onInvoke("library_unsubscribe", () => undefined)

    const { result } = renderHook(() =>
      useLibraryRegion({ kind: "bookshelf" })
    )

    await waitFor(() => {
      expect(result.current.isReady).toBe(true)
    })
    expect(result.current.rev).toBe(1)
    expect(result.current.data?.[0]).toBe(b1)
    expect(result.current.data?.[1]).toBe(b2)
    expect(result.current.data?.[2]).toBe(b3)

    const b2Updated = buildBook({ id: "b2", title: "Beta Revised" })
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "keyed_diff",
        region: { kind: "bookshelf" },
        baseRev: 1,
        rev: 2,
        upserts: [b2Updated],
        removed: ["b3"],
      })
    })

    expect(result.current.rev).toBe(2)
    expect(result.current.data).toHaveLength(2)
    // Untouched b1 MUST preserve strict === object reference!
    expect(result.current.data?.[0]).toBe(b1)
    expect(result.current.data?.[1]).toBe(b2Updated)

    // Push a broken baseRev gap (baseRev=8 !== slot.rev=2) -> ignored & triggers re-subscribe!
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "keyed_diff",
        region: { kind: "bookshelf" },
        baseRev: 8,
        rev: 9,
        upserts: [],
        removed: ["b1"],
      })
    })

    await waitFor(() => {
      expect(subscribeCalls).toBe(2)
      expect(result.current.rev).toBe(10)
    })
    expect(result.current.data?.map((item) => item.id)).toEqual(["b1", "b3"])
  })

  it("survives React 19 <StrictMode> double mount within 50ms without library_unsubscribe and cleans up after 50ms", async () => {
    vi.useFakeTimers()
    const b1 = buildBook({ id: "strict-1", title: "Strict Book" })

    tauriTestHost.onInvoke("library_session_connect", () => undefined)
    tauriTestHost.onInvoke("library_subscribe", () => {
      tauriTestHost.pushRegionFrame({
        frame: "snapshot",
        region: { kind: "bookshelf" },
        rev: 1,
        data: [b1],
      })
    })
    tauriTestHost.onInvoke("library_unsubscribe", () => undefined)

    function BookshelfConsumer() {
      const { data, isLoading } = useLibraryRegion({ kind: "bookshelf" })
      if (isLoading) return <div>loading</div>
      return <div>{data.map((item) => item.title).join(",")}</div>
    }

    const { unmount } = render(
      <StrictMode>
        <BookshelfConsumer />
      </StrictMode>
    )

    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(screen.getByText("Strict Book")).toBeInTheDocument()
    expect(tauriTestHost.invokeCalls("library_session_connect")).toHaveLength(1)
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(1)
    expect(tauriTestHost.invokeCalls("library_unsubscribe")).toHaveLength(0)

    // Advance past 50ms while still mounted -> still no unsubscribe
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100)
    })
    expect(tauriTestHost.invokeCalls("library_unsubscribe")).toHaveLength(0)

    // Unmount and remount within 30ms (< 50ms grace) -> reuses cached slot, zero IPC!
    unmount()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(30)
    })
    expect(tauriTestHost.invokeCalls("library_unsubscribe")).toHaveLength(0)
    expect(getRegionSnapshot({ kind: "bookshelf" })).toEqual([b1])

    const remounted = render(<BookshelfConsumer />)
    expect(screen.getByText("Strict Book")).toBeInTheDocument()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100)
    })
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(1)
    expect(tauriTestHost.invokeCalls("library_unsubscribe")).toHaveLength(0)

    // Final unmount -> after 50ms sends library_unsubscribe and evicts slot cache
    remounted.unmount()
    await act(async () => {
      await vi.advanceTimersByTimeAsync(REGION_UNSUBSCRIBE_GRACE_MS + 5)
    })
    expect(tauriTestHost.invokeCalls("library_unsubscribe")).toHaveLength(1)
    expect(getRegionSnapshot({ kind: "bookshelf" })).toBeUndefined()

    // Late in-flight frame arriving after eviction is silently discarded
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "snapshot",
        region: { kind: "bookshelf" },
        rev: 99,
        data: [b1],
      })
    })
    expect(getRegionSnapshot({ kind: "bookshelf" })).toBeUndefined()
  })

  it("skips subscription when useLibraryRegion receives null and supports resetRegionStore() + imperative subscribeRegion", async () => {
    const fakeLibrary = new FakeLibrary().seedBooks([
      buildBook({ id: "b-reset", title: "Before Reset" }),
    ])
    tauriTestHost.attachLibrary(fakeLibrary)

    // 1. null region skips connecting or subscribing
    function DynamicDetailConsumer() {
      const [bookId, setBookId] = useState<string | null>(null)
      const state = useLibraryRegion(
        bookId ? { kind: "book_detail", bookId } : null
      )
      return (
        <div>
          <span data-testid="status">{state.status}</span>
          <span data-testid="title">
            {state.status === "ready" ? (state.data?.title ?? "NONE") : ""}
          </span>
          <button type="button" onClick={() => setBookId("b-reset")}>
            open
          </button>
          <button type="button" onClick={() => setBookId(null)}>
            close
          </button>
        </div>
      )
    }

    const { unmount } = render(<DynamicDetailConsumer />)
    expect(screen.getByTestId("status")).toHaveTextContent("idle")
    expect(tauriTestHost.invokeCalls("library_session_connect")).toHaveLength(0)
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(0)

    act(() => {
      screen.getByRole("button", { name: "open" }).click()
    })
    await waitFor(() => {
      expect(screen.getByTestId("status")).toHaveTextContent("ready")
      expect(screen.getByTestId("title")).toHaveTextContent("Before Reset")
    })

    // 2. Imperative subscribeRegion with immediate: true receives current warm state immediately
    const statesSeen: string[] = []
    const unsubImperative = subscribeRegion(
      { kind: "book_detail", bookId: "b-reset" },
      (st) => {
        statesSeen.push(
          st.status === "ready" ? `ready:${st.data?.title ?? "null"}` : st.status
        )
      },
      { immediate: true }
    )
    expect(statesSeen).toEqual(["ready:Before Reset"])
    expect(getRegionState({ kind: "book_detail", bookId: "b-reset" }).isReady).toBe(
      true
    )

    // 3. Switching library / resetRegionStore() clears cache immediately and reconnects active listeners
    const freshLibrary = new FakeLibrary().seedBooks([
      buildBook({ id: "b-reset", title: "After Library Switch" }),
    ])
    tauriTestHost.attachLibrary(freshLibrary)

    act(() => {
      resetRegionStore()
    })
    expect(statesSeen).toContain("loading")

    await waitFor(() => {
      expect(screen.getByTestId("title")).toHaveTextContent(
        "After Library Switch"
      )
    })

    unsubImperative()
    unmount()
  })

  it("drives full FakeLibrary invalidation matrix across all 8 regions", async () => {
    const bLocal = buildBook({
      id: "b-local",
      title: "Local Tea",
      file_hash: "hash-local",
    })
    const bArchived = buildArchivedBook({
      id: "b-arch",
      title: "Old Tea",
    })
    const rootGroup = buildGroupTreeNode({
      id: "g-root",
      name: "Shelf",
    })
    const rootTag = buildTagNode({
      id: "t-root",
      name: "Topic",
      value_rule: { kind: "flag_only" },
    })

    const fakeLibrary = new FakeLibrary()
      .seedBooks([bLocal])
      .seedArchive([bArchived])
      .seedGroups([rootGroup])
      .seedTags([rootTag])
      .seedBindings("b-local", [{ tag_id: "t-root", value: null }])

    tauriTestHost.attachLibrary(fakeLibrary)

    const rustErrors: number[] = []
    const unlistenErr = await listenRustErrors((err) => {
      rustErrors.push(err.code)
    })

    let bookshelfSnap: Book[] | undefined
    let archiveSnap: ArchivedItem[] | undefined = getRegionSnapshot({
      kind: "archived_items",
    })
    let groupTreeSnap: GroupTreeNode[] | undefined = getRegionSnapshot({
      kind: "group_tree",
    })
    let tagTreeSnap = getRegionSnapshot({ kind: "tag_tree" })
    let tagIndexSnap = getRegionSnapshot({ kind: "bookshelf_tag_index" })
    let detailSnap: BookDetail | null | undefined

    const unsubs = [
      subscribeRegion({ kind: "bookshelf" }, (s) => {
        if (s.isReady) bookshelfSnap = s.data
      }),
      subscribeRegion({ kind: "archived_items" }, (s) => {
        if (s.isReady) archiveSnap = s.data
      }),
      subscribeRegion({ kind: "group_tree" }, (s) => {
        if (s.isReady) groupTreeSnap = s.data
      }),
      subscribeRegion({ kind: "tag_tree" }, (s) => {
        if (s.isReady) tagTreeSnap = s.data
      }),
      subscribeRegion({ kind: "bookshelf_tag_index" }, (s) => {
        if (s.isReady) tagIndexSnap = s.data
      }),
      subscribeRegion({ kind: "book_detail", bookId: "b-local" }, (s) => {
        if (s.isReady) detailSnap = s.data
      }),
    ]

    await waitFor(() => {
      expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-local"])
      expect(archiveSnap?.map((b) => b.id)).toEqual(["b-arch"])
      expect(groupTreeSnap?.map((g) => g.id)).toEqual(["g-root"])
      expect(tagTreeSnap?.map((t) => t.id)).toEqual(["t-root"])
      expect(tagIndexSnap).toEqual([
        { book_id: "b-local", tags: [{ tag_id: "t-root", value: null }] },
      ])
      expect(detailSnap?.title).toBe("Local Tea")
    })

    const originalLocalBookRef = bookshelfSnap![0]!

    // Import second book -> bookshelf gets keyed_diff while b-local keeps === reference!
    fakeLibrary.completeLocalImport({
      id: "b-second",
      title: "Second Zen",
      file_hash: "hash-second",
    })
    expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-local", "b-second"])
    expect(bookshelfSnap?.[0]).toBe(originalLocalBookRef)

    // Archiving b-second moves it to archived_items; restoring returns it to bookshelf
    await tauriBridge.booksArchive(["b-second"], createCommandId())
    expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-local"])
    expect(archiveSnap?.find((b) => b.id === "b-second")).toMatchObject({
      kind: "book",
      id: "b-second",
    })
    await tauriBridge.archivedBooksRestore(["b-second"], createCommandId())
    expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-local", "b-second"])
    expect(archiveSnap?.some((b) => b.id === "b-second")).toBe(false)

    // Unbinding last tag on b-local removes b-local from bookshelf_tag_index and refreshes book_detail
    await tauriBridge.bookTagUnbind("b-local", "t-root", createCommandId())
    expect(tagIndexSnap).toEqual([])
    expect(detailSnap?.tags).toEqual([])

    // Archiving b-local pushes null to book_detail("b-local") and moves book to archived_items
    await tauriBridge.booksArchive(["b-local"], createCommandId())
    expect(detailSnap).toBeNull()
    expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-second"])
    expect(archiveSnap?.map((b) => b.id)).toEqual(["b-arch", "b-local"])

    // Restore batch: restores valid item and emits shiro://error for missing item without aborting
    await tauriBridge.archivedBooksRestore(
      ["missing-id", "b-arch"],
      createCommandId()
    )
    expect(bookshelfSnap?.map((b) => b.id)).toEqual(["b-second", "b-arch"])
    expect(rustErrors).toContain(2006)

    // Purging b-local removes its book:<id> entry from archived_items via keyed_diff
    const channel = tauriTestHost.getActiveChannel()!
    const framesSincePurge: LibraryRegionFrame[] = []
    const originalOnMessage = channel.onmessage
    channel.onmessage = (frame) => {
      framesSincePurge.push(frame)
      originalOnMessage(frame)
    }
    await tauriBridge.archivedBooksPurge(["b-local"], createCommandId())
    channel.onmessage = originalOnMessage
    expect(archiveSnap).toEqual([])
    const purgeFrame = framesSincePurge.find(
      (frame) =>
        frame.frame === "keyed_diff" &&
        frame.region.kind === "archived_items"
    )
    expect(purgeFrame).toMatchObject({
      frame: "keyed_diff",
      region: { kind: "archived_items" },
      removed: ["book:b-local"],
    })

    // Define tag with caller-supplied UUID updates tag_tree snapshot
    await tauriBridge.tagDefine(
      {
        id: "t-child",
        name: "Subtopic",
        parent_id: "t-root",
        color: "#123456",
        value_rule: { kind: "flag_only" },
      },
      createCommandId()
    )
    expect(tagTreeSnap?.[0]?.children.map((c) => c.id)).toEqual(["t-child"])

    unlistenErr()
    for (const unsub of unsubs) unsub()
  })

  it("supports standalone FakeReader Channel snapshots/diffs and retains highlightId on duplicate restyle merge", async () => {
    // Note: NO FakeLibrary attached! Standalone reader test setup:
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const epubBmLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "cfi" as const, cfi: "epubcfi(/6/2!/4/2/1:0)" },
    }
    const epubHlLocator = {
      kind: "epub" as const,
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { cfi: "epubcfi(/6/2!/4/2,/1:0,/1:5)" },
    }

    await bridge.bookBookmarkAdd(
      {
        id: "bm-seed",
        bookId: "reader-book-1",
        locator: epubBmLocator,
        progression: 0.1,
        label: "Initial",
      },
      createCommandId()
    )

    const { result: bmRegion } = renderHook(() =>
      useLibraryRegion({ kind: "book_bookmarks", bookId: "reader-book-1" })
    )
    const { result: hlRegion } = renderHook(() =>
      useLibraryRegion({ kind: "book_highlights", bookId: "reader-book-1" })
    )

    await waitFor(() => {
      expect(bmRegion.current.isReady).toBe(true)
      expect(hlRegion.current.isReady).toBe(true)
    })
    expect(bmRegion.current.data?.map((b) => b.id)).toEqual(["bm-seed"])
    expect(hlRegion.current.data).toEqual([])

    // Update bookmark label -> pushes keyed_diff
    await act(async () => {
      await bridge.bookBookmarkLabelChange(
        "reader-book-1",
        "bm-seed",
        "Edited",
        createCommandId()
      )
    })
    expect(bmRegion.current.data?.[0]?.label).toBe("Edited")

    // Add two highlights at same locator with different appearances
    await act(async () => {
      await bridge.bookHighlightAdd(
        {
          id: "hl-yellow",
          bookId: "reader-book-1",
          locator: epubHlLocator,
          progression: 0.2,
          quote: "Tea",
          appearance: { style: "highlight", color: "#F6C445FF" },
        },
        createCommandId()
      )
      await bridge.bookHighlightAdd(
        {
          id: "hl-underline",
          bookId: "reader-book-1",
          locator: epubHlLocator,
          progression: 0.2,
          quote: "Tea",
          appearance: { style: "underline", color: "#E06C75FF" },
        },
        createCommandId()
      )
    })
    expect(hlRegion.current.data?.map((h) => h.id)).toEqual([
      "hl-yellow",
      "hl-underline",
    ])

    // Duplicate add with same locator & appearance rejects with 2409 ALREADY_EXISTS and does not duplicate
    let duplicateErr: unknown
    await act(async () => {
      try {
        await bridge.bookHighlightAdd(
          {
            id: "hl-ignored",
            bookId: "reader-book-1",
            locator: epubHlLocator,
            progression: 0.2,
            quote: "Tea",
            appearance: { style: "highlight", color: "#F6C445FF" },
          },
          createCommandId()
        )
      } catch (err) {
        duplicateErr = err
      }
    })
    expect(duplicateErr).toBeInstanceOf(CommandError)
    expect((duplicateErr as CommandError).payload.code).toBe(
      HIGHLIGHT_ERROR_CODES.ALREADY_EXISTS
    )
    expect(hlRegion.current.data?.map((h) => h.id)).toEqual([
      "hl-yellow",
      "hl-underline",
    ])

    // Restyle hl-underline to match hl-yellow's appearance -> deletes hl-yellow and RETAINS hl-underline!
    await act(async () => {
      await bridge.bookHighlightRestyle(
        "reader-book-1",
        "hl-underline",
        {
          style: "highlight",
          color: "#F6C445FF",
        },
        createCommandId()
      )
    })
    expect(hlRegion.current.data).toHaveLength(1)
    expect(hlRegion.current.data?.[0]?.id).toBe("hl-underline")
    expect(hlRegion.current.data?.[0]?.appearance).toEqual({
      style: "highlight",
      color: "#F6C445FF",
    })
  })

  it("ignores stale finally cleanup from abandoned epochs across repeated resetRegionStore() calls", async () => {
    const connectResolvers: (() => void)[] = []
    const subscribeResolvers: (() => void)[] = []

    tauriTestHost.onInvoke("library_session_connect", (args) => {
      const channel = (args as { channel?: { onmessage: (f: unknown) => void } })
        ?.channel
      if (channel) {
        tauriTestHost.setActiveChannel(channel as never)
      }
      return new Promise<void>((resolve) => {
        connectResolvers.push(resolve)
      })
    })

    tauriTestHost.onInvoke(
      "library_subscribe",
      () =>
        new Promise<void>((resolve) => {
          subscribeResolvers.push(resolve)
        })
    )

    // Epoch 0: connect #1 is in flight
    const unsub1 = subscribeRegion({ kind: "bookshelf" }, () => {})
    await waitFor(() => {
      expect(connectResolvers).toHaveLength(1)
    })

    // First reset -> epoch 1 schedules connect #2 in microtask
    resetRegionStore()
    await act(async () => {
      await Promise.resolve()
    })
    await waitFor(() => {
      expect(connectResolvers).toHaveLength(2)
    })

    // Epoch 0's abandoned connect #1 resolves while epoch 1's connect #2 is still pending
    await act(async () => {
      connectResolvers[0]!()
      await Promise.resolve()
    })

    // Let epoch 1's connect #2 finish so epoch 1's library_subscribe #1 starts and stays in flight
    await act(async () => {
      connectResolvers[1]!()
      await Promise.resolve()
    })
    await waitFor(() => {
      expect(subscribeResolvers).toHaveLength(1)
    })

    // Second reset -> epoch 2 starts connect #3 + subscribe #2 while epoch 1's subscribe #1 is still pending
    resetRegionStore()
    await act(async () => {
      await Promise.resolve()
    })
    await waitFor(() => {
      expect(connectResolvers).toHaveLength(3)
    })
    await act(async () => {
      connectResolvers[2]!()
      await Promise.resolve()
    })
    await waitFor(() => {
      expect(subscribeResolvers).toHaveLength(2)
    })

    // Abandoned epoch 1's subscribe #1 settles while epoch 2's subscribe #2 is still pending;
    // it must NOT clear slot.subscribeInFlight on epoch 2!
    await act(async () => {
      subscribeResolvers[0]!()
      await Promise.resolve()
    })

    // Attaching a second listener on epoch 2 must not enqueue a duplicate library_subscribe
    const unsub2 = subscribeRegion({ kind: "bookshelf" }, () => {})
    await act(async () => {
      await Promise.resolve()
    })
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(2)

    await act(async () => {
      subscribeResolvers[1]!()
      await Promise.resolve()
    })
    act(() => {
      tauriTestHost.pushRegionFrame({
        frame: "snapshot",
        region: { kind: "bookshelf" },
        rev: 1,
        data: [],
      })
    })

    expect(getRegionSnapshot({ kind: "bookshelf" })).toEqual([])
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(2)

    unsub1()
    unsub2()
  })

  it("streams side-channel hooks and resets region and side-channel caches on handleWorkspaceSwitchReset()", async () => {
    resetClientNotificationStoresForTest()

    let syncHydration: SyncStatusSnapshot = {
      connection: { state: "connecting" },
    }
    let conflictHydration: ConflictInboxItem[] = []
    let releaseSecondHydration: (() => void) | null = null
    let hydrateCount = 0

    tauriTestHost.onInvoke("library_session_connect", (args) => {
      const channel = (args as { channel?: { onmessage: (f: unknown) => void } })
        ?.channel
      if (channel) {
        tauriTestHost.setActiveChannel(channel as never)
      }
    })
    tauriTestHost.onInvoke("library_subscribe", () => undefined)
    tauriTestHost.onInvoke("sync_get_status", () => {
      hydrateCount += 1
      if (hydrateCount >= 2) {
        return new Promise<SyncStatusSnapshot>((resolve) => {
          releaseSecondHydration = () => resolve(syncHydration)
        })
      }
      return syncHydration
    })
    tauriTestHost.onInvoke("conflict_inbox_list", () => conflictHydration)

    const { result, unmount } = renderHook(() => ({
      bookshelf: useLibraryRegion({ kind: "bookshelf" }),
      syncStatus: useSyncStatus(),
      conflicts: useConflictInbox(),
      crossDevice: useCrossDeviceProgress("book-1"),
      casProgress: useCasTransferProgress(),
    }))

    try {
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(1)
        expect(result.current.syncStatus).toEqual({
          connection: { state: "connecting" },
        })
      })

      act(() => {
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region: { kind: "bookshelf" },
          rev: 1,
          data: [buildBook({ id: "ws1-book", title: "Workspace 1" })],
        })
      })
      expect(result.current.bookshelf.data?.map((b) => b.id)).toEqual([
        "ws1-book",
      ])

      const prompt: CrossDeviceProgressPrompt = {
        bookId: "book-1",
        newerRemoteDevices: [
          {
            deviceId: "dev-2",
            deviceModel: "Tablet",
            deviceAlias: null,
            platform: "android",
            updatedAt: "2026-04-12T10:00:00Z",
            locator: {
              kind: "epub",
              spine_index: 1,
              href: "OEBPS/ch2.xhtml",
              target: { kind: "start" },
            },
            progression: 0.55,
          },
        ],
      }
      const ws1Conflict: ConflictInboxItem = {
        command_id: "cmd-ws1",
        error_code: "sync.conflict.book_deleted",
        detected_at: 1710000001,
      }

      act(() => {
        tauriTestHost.emitSyncState({
          connection: {
            state: "online_full_duplex",
            active_reading: true,
            clock_drift_paused: false,
          },
        })
        tauriTestHost.emitClientNotification({
          event: "conflict_inbox_updated",
          payload: [ws1Conflict],
        })
        tauriTestHost.emitClientNotification({
          event: "cross_device_progress",
          payload: prompt,
        })
        tauriTestHost.emitClientNotification({
          event: "cas_transfer_progress",
          payload: { totalPending: 5, completed: 2 },
        })
      })

      expect(result.current.syncStatus).toEqual({
        connection: {
          state: "online_full_duplex",
          active_reading: true,
          clock_drift_paused: false,
        },
      })
      expect(result.current.conflicts).toEqual([ws1Conflict])
      expect(result.current.crossDevice).toEqual(prompt)
      expect(result.current.casProgress).toEqual({
        totalPending: 5,
        completed: 2,
      })

      // Switch workspace: immediately clears region cache and side-channel stores, then resubscribes and rehydrates
      syncHydration = {
        connection: { state: "catching_up", target_seq: 12 },
      }
      conflictHydration = [
        {
          command_id: "cmd-ws2",
          error_code: "sync.conflict.group_cycle",
          detected_at: 1710000099,
        },
      ]

      act(() => {
        handleWorkspaceSwitchReset()
      })

      expect(getRegionSnapshot({ kind: "bookshelf" })).toBeUndefined()
      expect(result.current.bookshelf.isReady).toBe(false)
      expect(result.current.syncStatus).toEqual({
        connection: { state: "offline_local_only" },
      })
      expect(result.current.crossDevice).toBeNull()
      expect(result.current.casProgress).toEqual({
        totalPending: 0,
        completed: 0,
      })

      await waitFor(() => {
        expect(
          tauriTestHost.invokeCalls("library_session_connect")
        ).toHaveLength(2)
        expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(2)
        expect(result.current.conflicts).toEqual(conflictHydration)
      })

      act(() => {
        releaseSecondHydration?.()
        tauriTestHost.pushRegionFrame({
          frame: "snapshot",
          region: { kind: "bookshelf" },
          rev: 1,
          data: [buildBook({ id: "ws2-book", title: "Workspace 2" })],
        })
      })

      await waitFor(() => {
        expect(result.current.syncStatus).toEqual(syncHydration)
        expect(result.current.bookshelf.data?.map((b) => b.id)).toEqual([
          "ws2-book",
        ])
      })

      act(() => {
        tauriTestHost.emitClientNotification({
          event: "cross_device_progress",
          payload: prompt,
        })
      })
      expect(result.current.crossDevice).toEqual(prompt)
      act(() => {
        dismissCrossDeviceProgress("book-1")
      })
      expect(result.current.crossDevice).toBeNull()
    } finally {
      unmount()
      resetClientNotificationStoresForTest()
    }
  })
})
