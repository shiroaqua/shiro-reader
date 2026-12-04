import { act, renderHook, waitFor } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import {
  applyImportSnapshot,
  cancelAllImports,
  cancelImportTask,
  clearCompletedImports,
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
  useImportPanelState,
} from "@shiro/ui-shared/features/books/book-import-store"
import {
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
} from "../../support/builders"
import { FakeLibrary } from "../../support/fake-library"
import { tauriTestHost } from "../../support/mock-tauri"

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

  it("hydrates initial import snapshot and receives live shiro://import-state events without bookshelf polling", async () => {
    const fakeLibrary = new FakeLibrary().setImportSnapshot(
      makeImportSnapshot({
        revision: 1,
        visible: true,
        tasks: [makeImportTask({ id: 1, fileName: "initial.epub" })],
      })
    )
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => {
      useImportPanelState(true)
      return useBookImportState()
    })

    await waitFor(() => {
      expect(result.current.importQueue.revision).toBe(1)
    })
    expect(result.current.importQueue.tasks[0]?.fileName).toBe("initial.epub")
    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(0)

    act(() => {
      fakeLibrary.emitImportSnapshot(
        makeImportSnapshot({
          revision: 2,
          visible: true,
          completedCounter: 1,
          stats: { total: 1, remaining: 0, active: 0, succeeded: 1, failed: 0 },
          tasks: [],
        })
      )
    })
    expect(result.current.importQueue.revision).toBe(2)
    expect(result.current.importQueue.completedCounter).toBe(1)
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

    const clearCompletedSpy = vi.spyOn(fakeLibrary, "importClearCompleted")
    await act(async () => {
      await setImportConcurrency(12)
      await retryImportTask(1)
      await cancelImportTask(2)
      await cancelAllImports()
      await dismissImportTask(1)
      await dismissImportErrors()
      await clearCompletedImports()
    })
    expect(clearCompletedSpy).toHaveBeenCalledTimes(1)
    expect(result.current.importQueue.concurrency).toBe(12)

    act(() => {
      resetBookImportState()
    })
    expect(result.current.importQueue.revision).toBe(0)
    expect(result.current.importQueue.visible).toBe(false)
  })

  it("resets import state when useImportPanelState transitions from enabled to disabled", async () => {
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => {
        useImportPanelState(enabled)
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
          revision: 7,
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

  it("keeps mobileOpen closed on snapshot updates and keeps it open when queue becomes empty", async () => {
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

    // Opening via Tasks menu sets mobileOpen.
    act(() => {
      openMobileImportPanel()
    })
    expect(result.current.mobileOpen).toBe(true)

    // Explicit close resets mobileOpen + optionsOpen.
    act(() => {
      toggleImportOptions()
      closeMobileImportPanel()
    })
    expect(result.current.mobileOpen).toBe(false)
    expect(result.current.optionsOpen).toBe(false)

    // Opening while queue is hidden/empty stays open even across empty snapshots.
    act(() => {
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 2,
          visible: false,
          tasks: [],
        })
      )
      openMobileImportPanel()
      toggleImportOptions()
      applyImportSnapshot(
        makeImportSnapshot({
          revision: 3,
          visible: false,
          tasks: [],
        })
      )
    })
    expect(result.current.mobileOpen).toBe(true)
    expect(result.current.optionsOpen).toBe(true)
  })

  it("resets mobileOpen when useImportPanelState disables while mobileOpen is true", async () => {
    const fakeLibrary = new FakeLibrary()
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => {
        useImportPanelState(enabled)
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

    rerender({ enabled: false })
    expect(result.current.mobileOpen).toBe(false)
  })
})
