import { act, renderHook } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import {
  applyImportSnapshot,
  cancelAllImports,
  cancelImportTask,
  closeMobileImportPanel,
  dismissImportErrors,
  dismissImportTask,
  openMobileImportPanel,
  pickAndEnqueueBooks,
  resetBookImportState,
  retryImportTask,
  setImportConcurrency,
  setImportPanelExpanded,
  toggleImportOptions,
  useBookImportState,
  useImportQueueSync,
} from "@shiro/ui-shared/features/books/book-import-store"
import { booksQueryKey } from "@shiro/ui-shared/lib/query-keys"
import {
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
} from "../../support/builders"
import { FakeLibrary } from "../../support/fake-library"
import { tauriTestHost } from "../../support/mock-tauri"
import { createTestQueryClient } from "../../support/render"

describe("book-import-store", () => {
  it("filters out stale revisions and preserves monotonic snapshots", () => {
    const { result } = renderHook(() => useBookImportState())
    expect(result.current.importQueue.revision).toBe(0)

    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 5,
          concurrency: 6,
          tasks: [makeImportTask({ id: 1, fileName: "a.epub" })],
        })
      )
    })
    expect(result.current.importQueue.revision).toBe(5)
    expect(result.current.importQueue.concurrency).toBe(6)

    // Out-of-order older revision must be ignored.
    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 3,
          concurrency: 2,
          tasks: [],
        })
      )
    })
    expect(result.current.importQueue.revision).toBe(5)
    expect(result.current.importQueue.concurrency).toBe(6)

    // Newer revision applies cleanly.
    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 6,
          concurrency: 8,
          tasks: [],
          visible: false,
        })
      )
    })
    expect(result.current.importQueue.revision).toBe(6)
    expect(result.current.importQueue.concurrency).toBe(8)
    expect(result.current.importQueue.visible).toBe(false)
  })

  it("throttles bookshelf invalidation across bursts and refreshes reliably across batches via completedCounter", async () => {
    vi.useFakeTimers()
    const queryClient = createTestQueryClient()
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries")
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    renderHook(() => useImportQueueSync(queryClient, true))
    await act(async () => {
      await Promise.resolve()
    })

    // Batch 1: 2 books finish while 1 remains -> throttled to 1 invalidation after 150ms.
    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 1,
          visible: true,
          completedCounter: 1,
          stats: { total: 3, remaining: 2, active: 1, succeeded: 1, failed: 0 },
          tasks: [makeImportTask({ id: 1 })],
        })
      )
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 2,
          visible: true,
          completedCounter: 2,
          stats: { total: 3, remaining: 1, active: 1, succeeded: 2, failed: 0 },
          tasks: [makeImportTask({ id: 2 })],
        })
      )
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(0)

    act(() => {
      vi.advanceTimersByTime(150)
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(1)
    expect(invalidateSpy).toHaveBeenLastCalledWith({ queryKey: booksQueryKey })

    // Last item of Batch 1 completes (remaining === 0) -> flushes IMMEDIATELY without waiting 150ms.
    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 3,
          visible: true,
          completedCounter: 3,
          stats: { total: 3, remaining: 0, active: 0, succeeded: 3, failed: 0 },
          tasks: [],
        })
      )
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(2)

    // Panel hides & resets batch stats (succeeded returns to 0), keeping completedCounter = 3.
    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 4,
          visible: false,
          completedCounter: 3,
          stats: { total: 0, remaining: 0, active: 0, succeeded: 0, failed: 0 },
          tasks: [],
        })
      )
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(2)

    // Batch 2: single book completes -> completedCounter advances 3 -> 4 and immediately refreshes!
    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 5,
          visible: true,
          completedCounter: 4,
          stats: { total: 1, remaining: 0, active: 0, succeeded: 1, failed: 0 },
          tasks: [],
        })
      )
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(3)
  })

  it("guards picker re-entrancy only while dialog is open and forwards task/queue actions", async () => {
    let resolvePick!: (snap: ReturnType<typeof makeImportSnapshot>) => void
    const fakeLibrary = new FakeLibrary().setPickHandler(
      () =>
        new Promise((resolve) => {
          resolvePick = resolve
        })
    )
    const pickSpy = vi.spyOn(fakeLibrary, "importPickAndEnqueue")
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => useBookImportState())

    let p1!: Promise<void>
    act(() => {
      p1 = pickAndEnqueueBooks()
    })
    expect(result.current.pickerOpening).toBe(true)

    // Second click while native picker is still open is ignored.
    await act(async () => {
      await pickAndEnqueueBooks()
    })
    expect(pickSpy).toHaveBeenCalledTimes(1)

    await act(async () => {
      resolvePick(
        makeImportSnapshot({
          revision: 1,
          tasks: [
            makeImportTask({
              id: 1,
              fileName: "a.epub",
              status: {
                state: "failed",
                error: makeRustErrorEvent({ message: "Bad file" }),
              },
            }),
            makeImportTask({ id: 2, fileName: "b.epub" }),
          ],
        })
      )
      await p1
    })
    expect(result.current.pickerOpening).toBe(false)
    expect(result.current.importQueue.tasks).toHaveLength(2)

    // View toggles and queue commands work cleanly.
    act(() => {
      toggleImportOptions()
    })
    expect(result.current.optionsOpen).toBe(true)

    act(() => {
      setImportPanelExpanded(false)
    })
    expect(result.current.expanded).toBe(false)
    expect(result.current.optionsOpen).toBe(false)

    await act(async () => {
      await setImportConcurrency(12)
      await retryImportTask(1)
      await cancelImportTask(2)
      await cancelAllImports()
      await dismissImportTask(1)
      await dismissImportErrors()
    })
    expect(result.current.importQueue.concurrency).toBe(12)

    act(() => {
      resetBookImportState()
    })
    expect(result.current.importQueue.revision).toBe(0)
    expect(result.current.importQueue.visible).toBe(false)
  })

  it("resets import state when useImportQueueSync transitions from enabled to disabled", async () => {
    const queryClient = createTestQueryClient()
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => {
        useImportQueueSync(queryClient, enabled)
        return useBookImportState()
      },
      { initialProps: { enabled: true } }
    )
    await act(async () => {
      await Promise.resolve()
    })

    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 3,
          visible: true,
          tasks: [makeImportTask({ id: 7, fileName: "stale.epub" })],
        })
      )
    })
    expect(result.current.importQueue.visible).toBe(true)
    expect(result.current.importQueue.tasks).toHaveLength(1)

    rerender({ enabled: false })
    expect(result.current.importQueue.visible).toBe(false)
    expect(result.current.importQueue.tasks).toHaveLength(0)
    expect(result.current.importQueue.revision).toBe(0)
  })

  it("invalidates bookshelf when initial hydration already reflects a newly completed import", async () => {
    const queryClient = createTestQueryClient()
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries")
    const fakeLibrary = new FakeLibrary().setImportSnapshot(
      makeImportSnapshot({
        revision: 1,
        visible: false,
        completedCounter: 1,
        stats: { total: 0, remaining: 0, active: 0, succeeded: 0, failed: 0 },
        tasks: [],
      })
    )
    tauriTestHost.attachLibrary(fakeLibrary)

    renderHook(() => useImportQueueSync(queryClient, true))
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(invalidateSpy).toHaveBeenCalledTimes(1)
    expect(invalidateSpy).toHaveBeenLastCalledWith({ queryKey: booksQueryKey })
  })

  it("flushes pending throttled bookshelf invalidation on unmount", async () => {
    vi.useFakeTimers()
    const queryClient = createTestQueryClient()
    const invalidateSpy = vi.spyOn(queryClient, "invalidateQueries")
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { unmount } = renderHook(() => useImportQueueSync(queryClient, true))
    await act(async () => {
      await Promise.resolve()
    })

    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 1,
          visible: true,
          completedCounter: 1,
          stats: { total: 2, remaining: 1, active: 1, succeeded: 1, failed: 0 },
          tasks: [makeImportTask({ id: 2 })],
        })
      )
    })
    expect(invalidateSpy).toHaveBeenCalledTimes(0)

    unmount()
    expect(invalidateSpy).toHaveBeenCalledTimes(1)
    expect(invalidateSpy).toHaveBeenLastCalledWith({ queryKey: booksQueryKey })
  })

  it("keeps mobileOpen closed on snapshot updates and auto-closes when snapshot hides", async () => {
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => useBookImportState())
    expect(result.current.mobileOpen).toBe(false)

    // Receiving visible import snapshots never opens the mobile full-screen UI automatically.
    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 1,
          visible: true,
          tasks: [makeImportTask({ id: 1, fileName: "mobile.epub" })],
        })
      )
    })
    expect(result.current.mobileOpen).toBe(false)

    // Opening via notification tap sets mobileOpen and notifies backend.
    act(() => {
      openMobileImportPanel()
    })
    expect(result.current.mobileOpen).toBe(true)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true])

    // Explicit close resets mobileOpen + optionsOpen and notifies backend.
    act(() => {
      toggleImportOptions()
      closeMobileImportPanel()
    })
    expect(result.current.mobileOpen).toBe(false)
    expect(result.current.optionsOpen).toBe(false)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true, false])

    // If opened again and backend clears/hides the queue, mobileOpen closes automatically.
    act(() => {
      openMobileImportPanel()
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 2,
          visible: false,
          tasks: [],
        })
      )
    })
    expect(result.current.mobileOpen).toBe(false)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true, false, true, false])
  })

  it("notifies backend mobile UI closed when useImportQueueSync disables while mobileOpen is true", async () => {
    const queryClient = createTestQueryClient()
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => {
        useImportQueueSync(queryClient, enabled)
        return useBookImportState()
      },
      { initialProps: { enabled: true } }
    )
    await act(async () => {
      await Promise.resolve()
    })

    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 1,
          visible: true,
          tasks: [makeImportTask({ id: 1, fileName: "active.epub" })],
        })
      )
      openMobileImportPanel()
    })
    expect(result.current.mobileOpen).toBe(true)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true])

    rerender({ enabled: false })
    expect(result.current.mobileOpen).toBe(false)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true, false])
  })

  it("subscribes to import-open-ui and consumes pending open-ui ONLY when enableMobileOpenUi is true", async () => {
    const queryClient = createTestQueryClient()
    const fakeLibrary = new FakeLibrary().setPendingOpenUi(true)
    const consumeSpy = vi.spyOn(fakeLibrary, "importConsumePendingOpenUi")
    const listenSpy = vi.spyOn(tauriTestHost, "listen")
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, unmount } = renderHook(() => {
      useImportQueueSync(queryClient, true)
      return useBookImportState()
    })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(
      listenSpy.mock.calls.filter(([event]) => event === "shiro://import-open-ui")
    ).toHaveLength(0)
    expect(consumeSpy).not.toHaveBeenCalled()
    expect(result.current.mobileOpen).toBe(false)

    act(() => {
      fakeLibrary.emitImportOpenUi()
    })
    expect(result.current.mobileOpen).toBe(false)
    unmount()

    const { result: mobileResult } = renderHook(() => {
      useImportQueueSync(queryClient, true, { enableMobileOpenUi: true })
      return useBookImportState()
    })
    await act(async () => {
      await Promise.resolve()
      await Promise.resolve()
    })

    expect(
      listenSpy.mock.calls.filter(([event]) => event === "shiro://import-open-ui")
    ).toHaveLength(1)
    expect(consumeSpy).toHaveBeenCalledTimes(1)
    expect(mobileResult.current.mobileOpen).toBe(true)
    expect(fakeLibrary.mobileUiOpenHistory).toEqual([true])
  })
})
