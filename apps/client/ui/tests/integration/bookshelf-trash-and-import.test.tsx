import { StrictMode, useState } from "react"
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { DesktopDropImportOverlay } from "@shiro/desktop-ui/components/desktop-drop-import-overlay"
import { ImportPanel } from "@shiro/desktop-ui/components/import-panel"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { ArchivedBookList } from "@shiro/ui-shared/features/books/archived-book-list"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import {
  makeArchivedBook,
  makeBook,
  makeBookTag,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  makeTagNode,
  readyLocalState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { tauriTestHost } from "../support/mock-tauri"
import {
  renderDesktopApp,
  renderMobileApp,
  renderWithProviders,
} from "../support/render"

function BookshelfHarness({ initialSearch = "" }: { initialSearch?: string }) {
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [search, setSearch] = useState(initialSearch)

  return (
    <div>
      <div ref={setHeaderOverlay} />
      <BookSearch value={search} onChange={setSearch} />
      <BookshelfBooks
        headerOverlay={headerOverlay}
        search={search}
        onSearchChange={setSearch}
      />
    </div>
  )
}

describe("Bookshelf, Trash, and Import integration", () => {
  describe("BookshelfBooks", () => {
    it("shows empty state and recovers from load error on retry", async () => {
      const library = new FakeLibrary()
      tauriTestHost.attachLibrary(library)
      tauriTestHost.onInvoke("books_list", () => {
        tauriTestHost.attachLibrary(library)
        throw new Error("Transient read error")
      })

      const { user } = renderWithProviders(<BookshelfHarness />)

      expect(
        await screen.findByText("Failed to load books.")
      ).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "Retry" }))
      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
    })

    it("filters books by title text and #tag queries", async () => {
      const sciFi = makeTagNode({ id: "t-scifi", name: "SciFi" })
      const dune = makeBook({ id: "b1", title: "Dune" })
      const tea = makeBook({ id: "b2", title: "The Book of Tea" })

      const library = new FakeLibrary()
        .seedBooks([dune, tea])
        .seedTags([sciFi])
        .seedBindings("b1", [makeBookTag("t-scifi")])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)

      expect(await screen.findByText("Dune")).toBeInTheDocument()
      expect(screen.getByText("The Book of Tea")).toBeInTheDocument()

      const bookList = screen.getByRole("list", { name: "Books" })
      expect(bookList.querySelector("time")).toBeNull()
      expect(screen.getByRole("heading", { name: "Dune" })).toHaveClass(
        "line-clamp-3"
      )

      const searchInput = screen.getByRole("combobox", { name: "Search books" })
      await user.type(searchInput, "#SciFi")

      await waitFor(() => {
        expect(screen.getByText("Dune")).toBeInTheDocument()
        expect(screen.queryByText("The Book of Tea")).not.toBeInTheDocument()
      })
    })

    it("supports single delete without confirmation and batch shift-range delete with confirmation", async () => {
      const b1 = makeBook({
        id: "b1",
        title: "Alpha",
        updated_at: "2026-01-03T00:00:00.000Z",
      })
      const b2 = makeBook({
        id: "b2",
        title: "Bravo",
        updated_at: "2026-01-02T00:00:00.000Z",
      })
      const b3 = makeBook({
        id: "b3",
        title: "Charlie",
        updated_at: "2026-01-01T00:00:00.000Z",
      })

      const library = new FakeLibrary().seedBooks([b1, b2, b3])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)
      expect(await screen.findByText("Alpha")).toBeInTheDocument()

      // Single selection -> Delete acts immediately without AlertDialog
      await user.click(screen.getByRole("button", { name: 'Select "Alpha"' }))
      expect(screen.getByText("1 selected")).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "Delete" }))
      await waitFor(() => {
        expect(screen.queryByText("Alpha")).not.toBeInTheDocument()
      })
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
      expect(library.getArchive().map((item) => item.id)).toEqual(["b1"])

      // Ctrl+A selects remaining books, Escape clears, then Shift+Click selects range
      await user.click(screen.getByRole("button", { name: 'Select "Bravo"' }))
      await user.keyboard("{Escape}")
      expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: 'Select "Bravo"' }))
      await user.keyboard("{Shift>}")
      await user.click(screen.getByRole("button", { name: 'Select "Charlie"' }))
      await user.keyboard("{/Shift}")
      expect(screen.getByText("2 selected")).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "Delete" }))
      const confirmDialog = await screen.findByRole("alertdialog")
      expect(
        within(confirmDialog).getByText("Delete selected books?")
      ).toBeInTheDocument()

      await user.click(within(confirmDialog).getByRole("button", { name: "Delete" }))
      await waitFor(() => {
        expect(screen.getByText("Bookshelf has no books yet.")).toBeInTheDocument()
      })
      expect(library.getArchive()).toHaveLength(3)
    })

    it("triggers haptic feedback on mobile long press and suppresses it during selection mode", async () => {
      tauriTestHost.setPlatform("android")
      tauriTestHost.onInvoke("trigger_long_press_haptic", () => undefined)
      const b1 = makeBook({ id: "b1", title: "Mobile Book" })
      const library = new FakeLibrary().seedBooks([b1])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)
      const heading = await screen.findByRole("heading", {
        name: "Mobile Book",
      })
      const card = heading.closest("li")!

      vi.useFakeTimers()
      act(() => {
        fireEvent.pointerDown(card, {
          pointerType: "touch",
          clientX: 50,
          clientY: 50,
        })
        vi.advanceTimersByTime(420)
        fireEvent.pointerUp(card, {
          pointerType: "touch",
          clientX: 50,
          clientY: 50,
        })
        fireEvent.click(card)
      })
      vi.useRealTimers()

      expect(
        tauriTestHost.invokeCalls("trigger_long_press_haptic")
      ).toHaveLength(1)
      expect(
        await screen.findByRole("button", { name: "Rename" })
      ).toBeInTheDocument()

      await user.keyboard("{Escape}")
      await waitFor(() => {
        expect(
          screen.queryByRole("button", { name: "Rename" })
        ).not.toBeInTheDocument()
      })

      await user.click(
        screen.getByRole("button", { name: 'Select "Mobile Book"' })
      )
      expect(screen.getByText("1 selected")).toBeInTheDocument()
      tauriTestHost.clearInvokeCalls()

      vi.useFakeTimers()
      act(() => {
        fireEvent.pointerDown(card, {
          pointerType: "touch",
          clientX: 50,
          clientY: 50,
        })
        vi.advanceTimersByTime(420)
      })
      vi.useRealTimers()

      expect(
        tauriTestHost.invokeCalls("trigger_long_press_haptic")
      ).toHaveLength(0)
      expect(
        screen.queryByRole("button", { name: "Rename" })
      ).not.toBeInTheDocument()
    })

    it("defaults to Date modified descending and switches between created_at and updated_at sorting", async () => {
      const bookA = makeBook({
        id: "b1",
        title: "Book A",
        created_at: "2026-01-01T00:00:00.000Z",
        updated_at: "2026-01-30T00:00:00.000Z",
      })
      const bookB = makeBook({
        id: "b2",
        title: "Book B",
        created_at: "2026-01-02T00:00:00.000Z",
        updated_at: "2026-01-20T00:00:00.000Z",
      })
      const bookC = makeBook({
        id: "b3",
        title: "Book C",
        created_at: "2026-01-03T00:00:00.000Z",
        updated_at: "2026-01-10T00:00:00.000Z",
      })

      const library = new FakeLibrary().seedBooks([bookC, bookA, bookB])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)

      const bookList = await screen.findByRole("list", { name: "Books" })
      const getBookOrder = () =>
        within(bookList)
          .getAllByRole("heading")
          .map((heading) => heading.textContent)

      expect(getBookOrder()).toEqual(["Book A", "Book B", "Book C"])

      const sortTrigger = screen.getByRole("button", { name: "Date modified" })
      await user.click(sortTrigger)

      const menu = await screen.findByRole("menu", { name: "Sort" })
      expect(
        within(menu).getByRole("menuitemradio", { name: "Name" })
      ).toBeInTheDocument()
      expect(
        within(menu).getByRole("menuitemradio", { name: "Date created" })
      ).toBeInTheDocument()
      expect(
        within(menu).getByRole("menuitemradio", { name: "Date modified" })
      ).toBeInTheDocument()
      expect(
        within(menu).queryByRole("menuitemradio", { name: "Date" })
      ).not.toBeInTheDocument()

      await user.click(
        within(menu).getByRole("menuitemradio", { name: "Date created" })
      )

      await waitFor(() => {
        expect(getBookOrder()).toEqual(["Book C", "Book B", "Book A"])
      })
      expect(localStorage.getItem("shiro-reader.book-sort")).toBe(
        "created_at:desc"
      )
      expect(
        screen.getByRole("button", { name: "Date created" })
      ).toBeInTheDocument()

      await user.click(
        within(menu).getByRole("menuitemradio", { name: "Ascending" })
      )

      await waitFor(() => {
        expect(getBookOrder()).toEqual(["Book A", "Book B", "Book C"])
      })
      expect(localStorage.getItem("shiro-reader.book-sort")).toBe(
        "created_at:asc"
      )

      await user.keyboard("{Escape}")
      await waitFor(() => {
        expect(
          screen.queryByRole("menu", { name: "Sort" })
        ).not.toBeInTheDocument()
      })
    })
  })

  describe("ArchivedBookList", () => {
    it("restores archived books back to bookshelf and purges after confirmation", async () => {
      const t1 = makeArchivedBook({ id: "b1", title: "Restorable Book" })
      const t2 = makeArchivedBook({ id: "b2", title: "Doomed Book" })
      const library = new FakeLibrary().seedArchive([t1, t2])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<ArchivedBookList />)

      expect(await screen.findByText("Restorable Book")).toBeInTheDocument()
      expect(screen.getByText("Doomed Book")).toBeInTheDocument()

      const firstItem = screen.getByText("Restorable Book").closest("li")!
      await user.click(
        within(firstItem).getByRole("button", { name: "Restore" })
      )

      await waitFor(() => {
        expect(screen.queryByText("Restorable Book")).not.toBeInTheDocument()
      })
      expect(library.getBooks().map((b) => b.id)).toEqual(["b1"])

      const secondItem = screen.getByText("Doomed Book").closest("li")!
      await user.click(
        within(secondItem).getByRole("button", { name: "Permanently delete" })
      )

      const alertDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(alertDialog).getByRole("button", { name: "Permanently delete" })
      )

      await waitFor(() => {
        expect(screen.getByText("Trash is empty.")).toBeInTheDocument()
      })
      expect(library.getArchive()).toHaveLength(0)
    })
  })

  describe("Concurrent Import UI, Panel, Drag-Drop, Preview & Mobile Pruning", () => {
    it("allows appending imports while active, switches expanded/minimized badges, adjusts concurrency, and handles inline retry/dismiss without global toast spam", async () => {
      let revision = 0
      const library = new FakeLibrary().seedBooks([
        makeBook({ id: "b-init", title: "Initial Book" }),
      ])

      library.setPickHandler(async () => {
        revision += 1
        if (revision === 1) {
          return makeImportSnapshot({
            revision,
            visible: true,
            concurrency: 4,
            completedCounter: 0,
            tasks: [
              makeImportTask({
                id: 1,
                fileName: "tea.epub",
                status: {
                  state: "active",
                  stage: "staging",
                  progressPercent: 45,
                  bytesProcessed: 1024 * 1024,
                  totalBytes: 2 * 1024 * 1024,
                  speedBytesPerSec: 512 * 1024,
                  etaSeconds: 2,
                },
              }),
              makeImportTask({
                id: 2,
                fileName: "corrupt.pdf",
                status: {
                  state: "failed",
                  error: makeRustErrorEvent({
                    code: 2106,
                    key: "library.book.file.unsupported",
                    message: "This book file format is not supported.",
                  }),
                },
              }),
            ],
          })
        }
        return makeImportSnapshot({
          revision,
          visible: true,
          concurrency: 4,
          completedCounter: 0,
          tasks: [
            makeImportTask({
              id: 1,
              fileName: "tea.epub",
              status: {
                state: "active",
                stage: "staging",
                progressPercent: 60,
                bytesProcessed: 1200 * 1024,
                totalBytes: 2 * 1024 * 1024,
                speedBytesPerSec: 512 * 1024,
                etaSeconds: 2,
              },
            }),
            makeImportTask({
              id: 2,
              fileName: "corrupt.pdf",
              status: {
                state: "failed",
                error: makeRustErrorEvent({
                  code: 2106,
                  key: "library.book.file.unsupported",
                  message: "This book file format is not supported.",
                }),
              },
            }),
            makeImportTask({ id: 3, fileName: "appended.epub" }),
          ],
        })
      })

      const retrySpy = vi.spyOn(library, "importRetryTask")
      const dismissSpy = vi.spyOn(library, "importDismissTask")
      const concurrencySpy = vi.spyOn(library, "importSetConcurrency")

      const { user } = renderDesktopApp({
        bootstrap: readyLocalState(),
        library,
      })

      expect(await screen.findByText("Initial Book")).toBeInTheDocument()

      // First click enqueues active + failed tasks; button stays enabled for appending!
      const importBtn = screen.getByRole("button", { name: "Import book" })
      await user.click(importBtn)

      expect(await screen.findByText("tea.epub")).toBeInTheDocument()
      expect(screen.getByText(/Reading 45%/)).toBeInTheDocument()
      expect(
        screen.getByText("This book file format is not supported.")
      ).toBeInTheDocument()
      // Per-task failure must NOT flood global ApiErrorAlerts.
      expect(getErrorNotifications()).toHaveLength(0)

      // Import button is NOT disabled during active import -> clicking immediately appends!
      expect(importBtn).not.toBeDisabled()
      await user.click(importBtn)
      expect(await screen.findByText("appended.epub")).toBeInTheDocument()

      // Minimize to pulsing circular FAB and verify remaining + failed badges.
      await user.click(
        screen.getByRole("button", { name: "Minimize import panel" })
      )
      const expandBtn = screen.getByRole("button", {
        name: "Expand import panel",
      })
      expect(
        expandBtn.querySelector("[data-import-badge-remaining]")
      ).toHaveTextContent("2")
      expect(
        expandBtn.querySelector("[data-import-badge-failed]")
      ).toHaveTextContent("1")

      // Expand back and adjust concurrency via gear settings.
      await user.click(expandBtn)
      await user.click(
        screen.getByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = screen.getByLabelText(/Concurrent imports/i)
      fireEvent.change(concurrencyInput, { target: { value: "8" } })
      expect(concurrencySpy).toHaveBeenCalledWith(8)

      // Retry and dismiss failed task inline.
      await user.click(screen.getByRole("button", { name: "Retry" }))
      expect(retrySpy).toHaveBeenCalledWith(2)

      // Re-emit a failed task and dismiss it.
      act(() => {
        tauriTestHost.emitImportState(
          makeImportSnapshot({
            revision: 99,
            visible: true,
            tasks: [
              makeImportTask({
                id: 9,
                fileName: "bad2.pdf",
                status: {
                  state: "failed",
                  error: makeRustErrorEvent({ message: "Corrupt PDF" }),
                },
              }),
            ],
          })
        )
      })
      expect(await screen.findByText("Corrupt PDF")).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: "Dismiss" }))
      expect(dismissSpy).toHaveBeenCalledWith(9)

      // Bookshelf refreshes across batches when completedCounter advances.
      library.seedBooks([makeBook({ id: "b-new", title: "Fresh Import" })])
      act(() => {
        tauriTestHost.emitImportState(
          makeImportSnapshot({
            revision: 100,
            visible: false,
            completedCounter: 1,
            stats: { total: 0, remaining: 0, active: 0, succeeded: 0, failed: 0 },
            tasks: [],
          })
        )
      })
      expect(await screen.findByText("Fresh Import")).toBeInTheDocument()
    })

    it("caps rendered task items at 100 and shows overflow summary for massive queues", async () => {
      const tasks = Array.from({ length: 125 }, (_, i) =>
        makeImportTask({ id: i + 1, fileName: `book-${i + 1}.epub` })
      )
      const fake = new FakeLibrary().setImportSnapshot(
        makeImportSnapshot({ revision: 1, visible: true, tasks })
      )
      tauriTestHost.attachLibrary(fake)

      renderWithProviders(<ImportPanel />, { withRuntime: true })
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("get_bootstrap_state")).toHaveLength(1)
      })
      act(() => {
        fake.emitImportSnapshot(
          makeImportSnapshot({ revision: 2, visible: true, tasks })
        )
      })

      // Also apply directly via store since ImportPanel doesn't mount sync on its own.
      const { applyImportSnapshot } = await import(
        "@shiro/ui-shared/features/books/book-import-store"
      )
      act(() => {
        applyImportSnapshot(
          makeImportSnapshot({ revision: 3, visible: true, tasks })
        )
      })

      await waitFor(() => {
        expect(document.querySelectorAll("[data-import-task]")).toHaveLength(100)
      })
      expect(
        screen.getByText("25 more queued for import…")
      ).toBeInTheDocument()
    })

    it("prevents concurrency input async snap-back and rejects malformed integer suffixes", async () => {
      let resolveFirst!: (snap: ReturnType<typeof makeImportSnapshot>) => void
      let resolveSecond!: (snap: ReturnType<typeof makeImportSnapshot>) => void
      const fake = new FakeLibrary()
      let callIndex = 0
      const setConcurrencySpy = vi
        .spyOn(fake, "importSetConcurrency")
        .mockImplementation(() => {
          callIndex += 1
          if (callIndex === 1) {
            return new Promise((resolve) => {
              resolveFirst = resolve
            })
          }
          return new Promise((resolve) => {
            resolveSecond = resolve
          })
        })
      tauriTestHost.attachLibrary(fake)

      const { user } = renderWithProviders(<ImportPanel />, {
        withRuntime: true,
      })
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("get_bootstrap_state")).toHaveLength(1)
      })
      const { applyImportSnapshot } = await import(
        "@shiro/ui-shared/features/books/book-import-store"
      )
      act(() => {
        applyImportSnapshot(
          makeImportSnapshot({
            revision: 1,
            visible: true,
            concurrency: 4,
            tasks: [makeImportTask({ id: 1, fileName: "queued.epub" })],
          })
        )
      })

      await user.click(
        await screen.findByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = screen.getByLabelText(
        /Concurrent imports/i
      ) as HTMLInputElement
      expect(concurrencyInput.value).toBe("4")

      // Typing "1" dispatches async IPC; input stays "1" instead of snapping back to "4".
      fireEvent.change(concurrencyInput, { target: { value: "1" } })
      expect(concurrencyInput.value).toBe("1")
      expect(setConcurrencySpy).toHaveBeenNthCalledWith(1, 1)

      // Typing "12" while the first IPC is unresolved yields "12", never "42".
      fireEvent.change(concurrencyInput, { target: { value: "12" } })
      expect(concurrencyInput.value).toBe("12")
      expect(setConcurrencySpy).toHaveBeenNthCalledWith(2, 12)

      // Stale first response must not overwrite active draft "12".
      await act(async () => {
        resolveFirst(
          makeImportSnapshot({
            revision: 2,
            visible: true,
            concurrency: 1,
            tasks: [makeImportTask({ id: 1, fileName: "queued.epub" })],
          })
        )
        await Promise.resolve()
      })
      expect(concurrencyInput.value).toBe("12")

      await act(async () => {
        resolveSecond(
          makeImportSnapshot({
            revision: 3,
            visible: true,
            concurrency: 12,
            tasks: [makeImportTask({ id: 1, fileName: "queued.epub" })],
          })
        )
        await Promise.resolve()
      })

      // Malformed string "2abc" is rejected (never parsed as 2) and blur reverts to 12.
      fireEvent.change(concurrencyInput, { target: { value: "2abc" } })
      expect(concurrencyInput.value).toBe("2abc")
      expect(setConcurrencySpy).toHaveBeenCalledTimes(2)

      fireEvent.blur(concurrencyInput)
      expect(concurrencyInput.value).toBe("12")
      expect(setConcurrencySpy).toHaveBeenCalledTimes(2)
    })

    it("enqueues dropped paths only once under React StrictMode and clears overlay on Escape/blur", async () => {
      tauriTestHost.setDeferDragDropRegistration(true)
      const enqueuePaths = vi.fn(async () =>
        makeImportSnapshot({ revision: 1, visible: true, tasks: [] })
      )
      const library = new FakeLibrary().setEnqueuePathsHandler(enqueuePaths)
      tauriTestHost.attachLibrary(library)

      renderWithProviders(
        <StrictMode>
          <DesktopDropImportOverlay enabled />
        </StrictMode>
      )

      // Flush deferred async listener registrations after StrictMode double-mount!
      await act(async () => {
        tauriTestHost.flushDragDropRegistrations()
        await Promise.resolve()
      })
      expect(tauriTestHost.dragDropListenerCount()).toBe(1)

      act(() => {
        tauriTestHost.emitDragDrop({
          type: "enter",
          paths: ["/books/a.epub"],
          position: { x: 10, y: 10 },
        })
      })
      expect(screen.getByText("Drop e-books to import")).toBeInTheDocument()

      // Escape dismisses stuck overlay cleanly.
      fireEvent.keyDown(window, { key: "Escape" })
      expect(
        screen.queryByText("Drop e-books to import")
      ).not.toBeInTheDocument()

      // Blur also clears overlay cleanly.
      act(() => {
        tauriTestHost.emitDragDrop({
          type: "over",
          position: { x: 20, y: 20 },
        })
      })
      expect(screen.getByText("Drop e-books to import")).toBeInTheDocument()
      fireEvent(window, new Event("blur"))
      expect(
        screen.queryByText("Drop e-books to import")
      ).not.toBeInTheDocument()

      // Drop invokes import_enqueue_paths EXACTLY once.
      await act(async () => {
        tauriTestHost.emitDragDrop({
          type: "drop",
          paths: ["/books/a.epub", "/books/folder"],
          position: { x: 20, y: 20 },
        })
        await Promise.resolve()
      })
      expect(enqueuePaths).toHaveBeenCalledTimes(1)
      expect(enqueuePaths).toHaveBeenCalledWith([
        "/books/a.epub",
        "/books/folder",
      ])
    })

    it("shows desktop empty-bookshelf quick import button and enqueues picked books", async () => {
      const library = new FakeLibrary()
      let rev = 0
      library.setPickHandler(async () => {
        rev += 1
        return makeImportSnapshot({
          revision: rev,
          visible: true,
          tasks: [makeImportTask({ id: 1, fileName: "Picked book 1.epub" })],
        })
      })

      const { user } = renderDesktopApp({ library })

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
      // Both toolbar and EmptyState show import button on desktop.
      const importButtons = screen.getAllByRole("button", {
        name: "Import book",
      })
      expect(importButtons.length).toBeGreaterThanOrEqual(2)

      await user.click(importButtons[0]!)
      expect(
        await screen.findByText("Picked book 1.epub")
      ).toBeInTheDocument()
    })

    it("hides ALL import buttons, panel, and drop overlay on mobile when canImportBooks is false", async () => {
      tauriTestHost.reset()
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary()

      renderMobileApp({
        bootstrap: readyLocalState({
          canPickLibraryDir: false,
          canImportBooks: false,
        }),
        library,
      })

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
      expect(
        screen.getByRole("navigation", { name: "Main navigation" })
      ).toBeInTheDocument()
      expect(document.querySelector('[data-sidebar="sidebar"]')).toBeNull()
      expect(
        screen.queryByRole("button", { name: "Import book" })
      ).not.toBeInTheDocument()
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(tauriTestHost.dragDropListenerCount()).toBe(0)

      // Even if a snapshot were somehow present, MobileImportScreen stays hidden when canImportBooks is false.
      const { applyImportSnapshot, openMobileImportPanel } = await import(
        "@shiro/ui-shared/features/books/book-import-store"
      )
      act(() => {
        applyImportSnapshot(
          makeImportSnapshot({
            revision: 1,
            visible: true,
            tasks: [makeImportTask({ id: 1, fileName: "hidden.epub" })],
          })
        )
        openMobileImportPanel()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
    })

    it("on Android opens full-screen import UI ONLY via notification tap and closes via button or Back gesture", async () => {
      tauriTestHost.reset()
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary()
      let rev = 0
      library.setPickHandler(async () => {
        rev += 1
        return makeImportSnapshot({
          revision: rev,
          visible: true,
          stats: {
            total: 2,
            remaining: 1,
            active: 1,
            succeeded: 1,
            failed: 0,
          },
          tasks: [
            makeImportTask({
              id: 1,
              fileName: "Done Android.epub",
              status: {
                state: "succeeded",
                bookId: "b-1",
                title: "Done Android",
              },
            }),
            makeImportTask({
              id: 2,
              fileName: "Active Android.epub",
              status: {
                state: "active",
                stage: "staging",
                progressPercent: 60,
                bytesProcessed: 600,
                totalBytes: 1000,
                speedBytesPerSec: 1024,
                etaSeconds: 1,
              },
            }),
          ],
        })
      })

      const { user } = renderMobileApp({
        bootstrap: readyLocalState({
          canPickLibraryDir: false,
          canImportBooks: true,
        }),
        library,
      })

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
      expect(
        screen.getByRole("navigation", { name: "Main navigation" })
      ).toBeInTheDocument()
      expect(document.querySelector('[data-sidebar="sidebar"]')).toBeNull()
      // Import button is available on Android (both toolbar and empty state), drag-drop stays disabled.
      const importButtons = screen.getAllByRole("button", {
        name: "Import book",
      })
      expect(importButtons.length).toBeGreaterThanOrEqual(2)
      expect(tauriTestHost.dragDropListenerCount()).toBe(0)

      // Starting an import must keep user on bookshelf and NOT render ImportPanel / FAB automatically.
      await user.click(importButtons[0]!)
      await act(async () => {
        await Promise.resolve()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(
        screen.queryByRole("button", { name: "Expand import panel" })
      ).not.toBeInTheDocument()

      // Tapping the Android notification emits shiro://import-open-ui -> opens full-screen import UI.
      act(() => {
        tauriTestHost.emitImportOpenUi()
      })
      const panel = document.querySelector("[data-import-panel]")
      expect(panel).not.toBeNull()
      expect(panel).toHaveClass("fixed", "inset-0")
      expect(screen.getByText("Done Android.epub")).toBeInTheDocument()
      expect(screen.getByText("Active Android.epub")).toBeInTheDocument()
      expect(library.mobileUiOpenHistory).toEqual([true])

      // Close button closes the full-screen UI and notifies backend.
      await user.click(
        screen.getByRole("button", { name: "Close import screen" })
      )
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(library.mobileUiOpenHistory).toEqual([true, false])

      // Re-open after completion (tap completed notification) and close via Android hardware Back gesture.
      rev += 1
      act(() => {
        tauriTestHost.emitImportState(
          makeImportSnapshot({
            revision: rev,
            visible: true,
            completedCounter: 2,
            stats: {
              total: 2,
              remaining: 0,
              active: 0,
              succeeded: 2,
              failed: 0,
            },
            tasks: [
              makeImportTask({
                id: 1,
                fileName: "Done Android.epub",
                status: {
                  state: "succeeded",
                  bookId: "b-1",
                  title: "Done Android",
                },
              }),
              makeImportTask({
                id: 2,
                fileName: "Active Android.epub",
                status: {
                  state: "succeeded",
                  bookId: "b-2",
                  title: "Active Android",
                },
              }),
            ],
          })
        )
        tauriTestHost.emitImportOpenUi()
      })
      expect(document.querySelector("[data-import-panel]")).not.toBeNull()
      expect(screen.getByText("2/2 processed")).toBeInTheDocument()

      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
      expect(library.mobileUiOpenHistory).toEqual([true, false, true, false])
    })

    it("keeps underlying Settings dialog open and lets mobile import inputs focus & close independently via Back", async () => {
      tauriTestHost.reset()
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary()

      const { user } = renderMobileApp({
        bootstrap: readyLocalState({
          canPickLibraryDir: false,
          canImportBooks: true,
        }),
        library,
      })

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()

      // Open Settings dialog from mobile header menu.
      await user.click(screen.getByRole("button", { name: "More" }))
      await user.click(await screen.findByText("Settings"))
      expect(await screen.findByText("Color Theme")).toBeInTheDocument()

      // Open full-screen import screen via notification tap over the open Settings dialog.
      const overDialogSnap = makeImportSnapshot({
        revision: 1,
        visible: true,
        concurrency: 4,
        stats: {
          total: 1,
          remaining: 1,
          active: 1,
          succeeded: 0,
          failed: 0,
        },
        tasks: [
          makeImportTask({
            id: 1,
            fileName: "OverDialog.epub",
            status: {
              state: "active",
              stage: "staging",
              progressPercent: 50,
              bytesProcessed: 500,
              totalBytes: 1000,
              speedBytesPerSec: 1024,
              etaSeconds: 1,
            },
          }),
        ],
      })
      act(() => {
        library.setImportSnapshot(overDialogSnap)
        tauriTestHost.emitImportState(overDialogSnap)
        tauriTestHost.emitImportOpenUi()
      })

      expect(document.querySelector("[data-import-panel]")).not.toBeNull()
      // Settings dialog stays mounted underneath.
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // Focus concurrency settings & update concurrency without closing Settings dialog.
      await user.click(
        screen.getByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = (await screen.findByLabelText(
        /Concurrent imports/i
      )) as HTMLInputElement
      await user.clear(concurrencyInput)
      await user.type(concurrencyInput, "8{Enter}")
      expect(concurrencyInput.value).toBe("8")
      expect(
        screen.getByRole("dialog", { name: "Import Queue" })
      ).toBeInTheDocument()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // First Android Back closes ONLY MobileImportScreen; Settings stays open.
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()
      expect(library.mobileUiOpenHistory).toEqual([true, false])

      // Re-open via notification tap and verify Escape closes ONLY MobileImportScreen too.
      act(() => {
        tauriTestHost.emitImportOpenUi()
      })
      expect(
        screen.getByRole("dialog", { name: "Import Queue" })
      ).toBeInTheDocument()
      await user.keyboard("{Escape}")
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // Next Android Back closes Settings dialog.
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(screen.queryByText("Color Theme")).not.toBeInTheDocument()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
    })

    it("closes MobileImportScreen on Escape even when focus remains inside an underlying dialog", async () => {
      tauriTestHost.reset()
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary()

      const { user } = renderMobileApp({
        bootstrap: readyLocalState({
          canPickLibraryDir: false,
          canImportBooks: true,
        }),
        library,
      })

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "More" }))
      await user.click(await screen.findByText("Settings"))
      expect(await screen.findByText("Color Theme")).toBeInTheDocument()

      const langButton = screen.getByRole("button", { name: "English" })
      act(() => {
        langButton.focus()
      })
      expect(langButton).toHaveFocus()

      const snap = makeImportSnapshot({
        revision: 1,
        visible: true,
        concurrency: 4,
        stats: {
          total: 1,
          remaining: 1,
          active: 1,
          succeeded: 0,
          failed: 0,
        },
        tasks: [makeImportTask({ id: 1, fileName: "FocusRace.epub" })],
      })
      act(() => {
        library.setImportSnapshot(snap)
        tauriTestHost.emitImportState(snap)
        tauriTestHost.emitImportOpenUi()
      })
      expect(document.querySelector("[data-import-panel]")).not.toBeNull()

      await user.click(
        screen.getByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = await screen.findByLabelText(/Concurrent imports/i)
      await user.click(concurrencyInput)

      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()

      act(() => {
        langButton.focus()
        tauriTestHost.emitImportOpenUi()
      })
      expect(document.querySelector("[data-import-panel]")).not.toBeNull()

      await user.keyboard("{Escape}")
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      await user.keyboard("{Escape}")
      expect(screen.queryByText("Color Theme")).not.toBeInTheDocument()
    })
  })
})
