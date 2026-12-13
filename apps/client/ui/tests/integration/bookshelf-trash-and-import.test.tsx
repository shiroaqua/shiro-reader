import { StrictMode, useState } from "react"
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { DesktopDropImportOverlay } from "@shiro/desktop-ui/components/desktop-drop-import-overlay"
import { ImportPanel } from "@shiro/desktop-ui/components/import-panel"
import { ArchivedBookList } from "@shiro/ui-shared/features/books/archived-book-list"
import {
  applyImportSnapshot,
  openMobileImportPanel,
} from "@shiro/ui-shared/features/books/book-import-store"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import {
  makeArchivedBook,
  makeArchivedGroupItem,
  makeBook,
  makeBookTag,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  makeTagNode,
  readyLocalState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { triggerTouchLongPress } from "../support/media"
import { extractInvokeCommandId, tauriTestHost } from "../support/mock-tauri"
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
  describe("BookSearch shortcuts and keyboard interactions", () => {
    it("focuses on Ctrl/⌘+K and /, navigates suggestions with arrows, deletes chips on Backspace, and runs 3-stage Escape", async () => {
      const sciFi = makeTagNode({ id: "t-scifi", name: "SciFi" })
      const history = makeTagNode({ id: "t-history", name: "History" })
      const dune = makeBook({ id: "b1", title: "Dune" })
      const tea = makeBook({ id: "b2", title: "The Book of Tea" })

      const library = new FakeLibrary()
        .seedBooks([dune, tea])
        .seedTags([sciFi, history])
        .seedBindings("b1", [makeBookTag("t-scifi")])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(
        <div>
          <input aria-label="External input" />
          <BookshelfHarness />
        </div>
      )

      expect(await screen.findByText("Dune")).toBeInTheDocument()
      const searchInput = screen.getByRole("combobox", {
        name: "Search books",
      }) as HTMLInputElement
      Object.defineProperty(searchInput, "offsetParent", {
        value: document.body,
        configurable: true,
      })

      // "/" inside an editable input must NOT hijack focus
      const externalInput = screen.getByLabelText("External input")
      externalInput.focus()
      fireEvent.keyDown(externalInput, { key: "/", bubbles: true })
      expect(externalInput).toHaveFocus()

      // "/" from non-editable context focuses search
      externalInput.blur()
      fireEvent.keyDown(window, { key: "/" })
      expect(searchInput).toHaveFocus()

      // Ctrl+K and ⌘+K focus search even from another input
      externalInput.focus()
      fireEvent.keyDown(externalInput, {
        key: "k",
        ctrlKey: true,
        bubbles: true,
      })
      expect(searchInput).toHaveFocus()

      externalInput.focus()
      fireEvent.keyDown(externalInput, {
        key: "k",
        metaKey: true,
        bubbles: true,
      })
      expect(searchInput).toHaveFocus()

      // Type "#" -> navigate tag candidates with ArrowDown / ArrowUp -> Enter commits chip!
      await user.type(searchInput, "#")
      const listbox = await screen.findByRole("listbox")
      expect(within(listbox).getByText("SciFi")).toBeInTheDocument()
      expect(within(listbox).getByText("History")).toBeInTheDocument()

      // First item (SciFi) is active initially; ArrowDown moves to History, ArrowUp moves back to SciFi
      await user.keyboard("{ArrowDown}")
      expect(
        within(listbox).getByRole("option", { name: /History/ })
      ).toHaveAttribute("aria-selected", "true")
      await user.keyboard("{ArrowUp}")
      expect(
        within(listbox).getByRole("option", { name: /SciFi/ })
      ).toHaveAttribute("aria-selected", "true")
      await user.keyboard("{Enter}")
      await waitFor(() => {
        expect(
          screen.getAllByRole("button", { name: "Remove filter SciFi" }).length
        ).toBeGreaterThanOrEqual(1)
      })
      expect(searchInput.value).toBe("")

      // Backspace at caret 0 deletes the trailing chip
      searchInput.setSelectionRange(0, 0)
      await user.keyboard("{Backspace}")
      await waitFor(() => {
        expect(
          screen.queryByRole("button", { name: "Remove filter SciFi" })
        ).not.toBeInTheDocument()
      })

      // 3-stage Escape: 1) dismiss open dropdown, 2) clear query, 3) blur empty input
      await user.type(searchInput, "Dune")
      expect(await screen.findByRole("listbox")).toBeInTheDocument()

      await user.keyboard("{Escape}")
      expect(screen.queryByRole("listbox")).not.toBeInTheDocument()
      expect(searchInput.value).toBe("Dune")
      expect(searchInput).toHaveFocus()

      await user.keyboard("{Escape}")
      expect(searchInput.value).toBe("")
      expect(searchInput).toHaveFocus()

      await user.keyboard("{Escape}")
      expect(searchInput).not.toHaveFocus()
    })
  })

  describe("BookshelfBooks and BookCard", () => {
    it("shows empty state initially and reactively renders newly imported or cloud-registered books", async () => {
      const library = new FakeLibrary()
      tauriTestHost.attachLibrary(library)

      renderWithProviders(<BookshelfHarness />)

      expect(
        await screen.findByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()

      act(() => {
        library.completeLocalImport({ id: "b-reactive", title: "Live Imported Book" })
      })

      expect(
        await screen.findByText("Live Imported Book")
      ).toBeInTheDocument()
    })

    it("keeps both batch Delete and batch Tags enabled across multi-book selection and supports batch archiving", async () => {
      const tag = makeTagNode({ id: "t-batch-bind", name: "ReadingList" })
      const firstBook = makeBook({ id: "b-first", title: "First Book" })
      const secondBook = makeBook({ id: "b-second", title: "Second Book" })
      const library = new FakeLibrary()
        .seedBooks([firstBook, secondBook])
        .seedTags([tag])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)

      await screen.findByRole("heading", { name: "First Book" })
      expect(
        screen.getByRole("heading", { name: "Second Book" })
      ).toBeInTheDocument()

      // Select both books
      await user.click(
        screen.getByRole("button", { name: 'Select "First Book"' })
      )
      await user.click(
        screen.getByRole("heading", { name: "Second Book" }).closest("li")!
      )

      const selectionToolbar = screen.getByRole("toolbar", {
        name: "Selection actions",
      })
      expect(within(selectionToolbar).getByText("2 selected")).toBeInTheDocument()
      expect(
        within(selectionToolbar).getByRole("button", { name: "Delete" })
      ).toBeEnabled()
      const batchTagBtn = within(selectionToolbar).getByRole("button", {
        name: "Tags",
      })
      expect(batchTagBtn).toBeEnabled()

      await user.click(batchTagBtn)
      const tagDialog = await screen.findByRole("dialog", { name: "Tags" })
      await user.click(
        await within(tagDialog).findByRole("checkbox", {
          name: "Select tag ReadingList",
        })
      )
      await user.click(within(tagDialog).getByRole("button", { name: "Done" }))

      await waitFor(() => {
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      })
      expect(library.getBookTags(firstBook.id)).toEqual([
        { tag_id: "t-batch-bind", value: null },
      ])
      expect(library.getBookTags(secondBook.id)).toEqual([
        { tag_id: "t-batch-bind", value: null },
      ])

      // Re-select both and confirm batch Delete archives both books
      await user.click(
        screen.getByRole("button", { name: 'Select "First Book"' })
      )
      await user.click(
        screen.getByRole("heading", { name: "Second Book" }).closest("li")!
      )
      await user.click(
        within(screen.getByRole("toolbar", { name: "Selection actions" })).getByRole(
          "button",
          { name: "Delete" }
        )
      )
      const confirmDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(confirmDialog).getByRole("button", { name: "Delete" })
      )
      await waitFor(() => {
        expect(
          screen.getByText("Bookshelf has no books yet.")
        ).toBeInTheDocument()
      })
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

      const searchInput = screen.getByRole("combobox", { name: "Search books" })
      await user.type(searchInput, "#SciFi")

      await waitFor(() => {
        expect(screen.getByText("Dune")).toBeInTheDocument()
        expect(screen.queryByText("The Book of Tea")).not.toBeInTheDocument()
      })
    })

    it("supports BookCard inline rename and single-card context-menu delete", async () => {
      const dune = makeBook({ id: "b-card", title: "Dune" })
      const library = new FakeLibrary().seedBooks([dune])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)
      const card = (await screen.findByRole("heading", { name: "Dune" })).closest(
        "li"
      )!

      // Inline rename: Escape cancels without calling book_rename
      fireEvent.contextMenu(card)
      await user.click(await screen.findByRole("menuitem", { name: "Rename" }))
      const titleInput = screen.getByRole("textbox", { name: "Book title" })
      await user.clear(titleInput)
      await user.type(titleInput, "Aborted Rename{Escape}")
      expect(tauriTestHost.invokeCalls("book_rename")).toHaveLength(0)
      expect(screen.getByRole("heading", { name: "Dune" })).toBeInTheDocument()

      // Inline rename: Enter submits trimmed title via book_rename
      fireEvent.contextMenu(card)
      await user.click(await screen.findByRole("menuitem", { name: "Rename" }))
      const titleInput2 = screen.getByRole("textbox", { name: "Book title" })
      await user.clear(titleInput2)
      await user.type(titleInput2, "  Dune Messiah  {Enter}")

      await waitFor(() => {
        expect(
          screen.getByRole("heading", { name: "Dune Messiah" })
        ).toBeInTheDocument()
      })
      expect(
        tauriTestHost.invokeCalls("book_rename").map((c) => c.args)
      ).toEqual([
        { id: "b-card", title: "Dune Messiah", commandId: expect.any(String) },
      ])
      expect(
        extractInvokeCommandId(tauriTestHost.invokeCalls("book_rename")[0]?.args)
      ).toBeTruthy()

      // Single-card context-menu Delete archives immediately without AlertDialog
      const updatedCard = screen
        .getByRole("heading", { name: "Dune Messiah" })
        .closest("li")!
      fireEvent.contextMenu(updatedCard)
      await user.click(await screen.findByRole("menuitem", { name: "Delete" }))

      await waitFor(() => {
        expect(
          screen.getByText("Bookshelf has no books yet.")
        ).toBeInTheDocument()
      })
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
      expect(
        extractInvokeCommandId(tauriTestHost.invokeCalls("books_archive")[0]?.args)
      ).toBeTruthy()
      expect(library.getArchive().map((b) => b.id)).toEqual(["b-card"])
    })

    it("supports multi-select manual book merge via bookshelf.book.merge with commandId propagation", async () => {
      const sciFi = makeTagNode({ id: "t-merge-scifi", name: "SciFi" })
      const keepBook = makeBook({ id: "b-keep", title: "Dune", updated_at: "2026-01-03T00:00:00.000Z" })
      const splitBook = makeBook({ id: "b-split", title: "Dune (1)", updated_at: "2026-01-02T00:00:00.000Z" })
      const library = new FakeLibrary()
        .seedBooks([keepBook, splitBook])
        .seedTags([sciFi])
        .seedBindings(splitBook.id, [makeBookTag(sciFi.id)])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<BookshelfHarness />)
      await screen.findByRole("heading", { name: "Dune" })
      await user.click(screen.getByRole("button", { name: 'Select "Dune"' }))
      await user.click(screen.getByRole("heading", { name: "Dune (1)" }).closest("li")!)

      const toolbar = screen.getByRole("toolbar", { name: "Selection actions" })
      await user.click(within(toolbar).getByRole("button", { name: "Merge books…" }))

      const mergeDialog = await screen.findByRole("alertdialog")
      expect(within(mergeDialog).getByText("Merge duplicate books")).toBeInTheDocument()
      const targetGroup = within(mergeDialog).getByRole("radiogroup", { name: "Select target book to keep" })
      await user.click(within(targetGroup).getByRole("radio", { name: "Dune" }))

      tauriTestHost.clearInvokeCalls()
      await user.click(within(mergeDialog).getByRole("button", { name: "Merge into “Dune”" }))

      await waitFor(() => {
        expect(screen.queryByRole("heading", { name: "Dune (1)" })).not.toBeInTheDocument()
      })
      expect(screen.getByRole("heading", { name: "Dune" })).toBeInTheDocument()
      const mergeCalls = tauriTestHost.invokeCalls("merge_books")
      expect(mergeCalls.map((c) => c.args)).toEqual([
        { input: { commandId: expect.any(String), sourceBookId: "b-split", targetBookId: "b-keep" } },
      ])
      const mergeCmdId = extractInvokeCommandId(mergeCalls[0]?.args)
      expect(mergeCmdId).toBeTruthy()
      expect(library.hasAppliedCommandId(mergeCmdId!)).toBe(true)
      expect(library.getBookTags("b-keep")).toEqual([{ tag_id: "t-merge-scifi", value: null }])
    })

    it("supports Ctrl+A, Select all / Deselect all buttons, single delete, and batch shift-range delete", async () => {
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

      // Enter selection mode -> real Ctrl+A selects all 3 books -> Deselect all clears selection
      await user.click(screen.getByRole("button", { name: 'Select "Alpha"' }))
      expect(screen.getByText("1 selected")).toBeInTheDocument()

      await user.keyboard("{Control>}a{/Control}")
      expect(screen.getByText("3 selected")).toBeInTheDocument()
      await user.click(screen.getByRole("button", { name: "Deselect all" }))
      expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

      // Select 1 book -> click Select all button -> selects all 3 -> Escape clears
      await user.click(screen.getByRole("button", { name: 'Select "Alpha"' }))
      await user.click(screen.getByRole("button", { name: "Select all" }))
      expect(screen.getByText("3 selected")).toBeInTheDocument()
      await user.keyboard("{Escape}")
      expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

      // Single selection -> Delete acts immediately without AlertDialog
      await user.click(screen.getByRole("button", { name: 'Select "Alpha"' }))
      await user.click(screen.getByRole("button", { name: "Delete" }))
      await waitFor(() => {
        expect(screen.queryByText("Alpha")).not.toBeInTheDocument()
      })
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument()
      expect(library.getArchive().map((item) => item.id)).toEqual(["b1"])

      // Shift+Click selects range -> batch Delete confirms in AlertDialog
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

      await user.click(
        within(confirmDialog).getByRole("button", { name: "Delete" })
      )
      await waitFor(() => {
        expect(
          screen.getByText("Bookshelf has no books yet.")
        ).toBeInTheDocument()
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

      triggerTouchLongPress(card)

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

      triggerTouchLongPress(card, { release: false })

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

      await user.click(
        within(menu).getByRole("menuitemradio", { name: "Date created" })
      )

      await waitFor(() => {
        expect(getBookOrder()).toEqual(["Book C", "Book B", "Book A"])
      })
      expect(localStorage.getItem("shiro-reader.book-sort")).toBe(
        "created_at:desc"
      )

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
    it("restores single items and purges single items after confirmation", async () => {
      const t1 = makeArchivedBook({ id: "b1", title: "Restorable Book" })
      const t2 = makeArchivedBook({ id: "b2", title: "Doomed Book" })
      const archivedGroup = makeArchivedGroupItem({
        id: "g1",
        name: "Archived Group",
        book_count: 3,
      })
      const library = new FakeLibrary()
        .seedArchive([t1, t2])
        .seedArchivedGroups([archivedGroup])
      tauriTestHost.attachLibrary(library)

      const { user } = renderWithProviders(<ArchivedBookList />)

      expect(await screen.findByText("Restorable Book")).toBeInTheDocument()
      // local.archive.visibility_only_hint explains archiving only hides items from the main shelf
      expect(
        within(screen.getByRole("note")).getByText(
          "Archiving only hides books from the main shelf without moving groups or deleting reading data."
        )
      ).toBeInTheDocument()
      expect(screen.getByText("Doomed Book")).toBeInTheDocument()
      expect(screen.getByText("Archived Group")).toBeInTheDocument()
      expect(screen.getByText(/Contains 3 books/)).toBeInTheDocument()
      expect(screen.getByText("3 items")).toBeInTheDocument()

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
        expect(screen.queryByText("Doomed Book")).not.toBeInTheDocument()
      })
      expect(library.getArchive()).toHaveLength(0)
      expect(screen.getByText("1 item")).toBeInTheDocument()

      const groupItem = screen.getByText("Archived Group").closest("li")!
      await user.click(
        within(groupItem).getByRole("button", { name: "Permanently delete" })
      )

      const groupAlertDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(groupAlertDialog).getByRole("button", {
          name: "Permanently delete",
        })
      )

      await waitFor(() => {
        expect(screen.getByText("Trash is empty.")).toBeInTheDocument()
      })
      expect(library.getArchivedGroups()).toHaveLength(0)
    })

    it("switches Trash sorting, handles batch restore with Title (1) duplicate suffix & partial failure, and purges batch selections", async () => {
      const activeDune = makeBook({ id: "active-dune", title: "Dune" })
      const archivedDune = makeArchivedBook({
        id: "arch-dune",
        title: "Dune",
        archived_at: "2026-01-22T00:00:00.000Z",
      })
      const archivedAlpha = makeArchivedBook({
        id: "arch-alpha",
        title: "Alpha",
        archived_at: "2026-01-20T00:00:00.000Z",
      })
      const archivedGhost = makeArchivedBook({
        id: "arch-ghost",
        title: "Zephyr",
        archived_at: "2026-01-21T00:00:00.000Z",
      })

      const library = new FakeLibrary()
        .seedBooks([activeDune])
        .seedArchive([archivedDune, archivedAlpha, archivedGhost])
      tauriTestHost.attachLibrary(library)

      const onBooksPurged = vi.fn()
      const { user } = renderWithProviders(
        <ArchivedBookList onBooksPurged={onBooksPurged} />,
        { withRuntime: true, withErrorAlerts: true }
      )

      const list = await screen.findByRole("list", { name: "Trash" })
      const getOrder = () =>
        within(list)
          .getAllByRole("listitem")
          .map((li) => li.querySelector("h3")?.textContent)

      // Default sort: Delete date descending -> Dune (Jan 22), Zephyr (Jan 21), Alpha (Jan 20)
      expect(getOrder()).toEqual(["Dune", "Zephyr", "Alpha"])

      // Switch sort to Name ascending -> Alpha, Dune, Zephyr
      await user.click(screen.getByRole("button", { name: "Delete date" }))
      const sortMenu = await screen.findByRole("menu", { name: "Sort" })
      await user.click(within(sortMenu).getByRole("menuitemradio", { name: "Name" }))
      await user.click(
        within(sortMenu).getByRole("menuitemradio", { name: "Ascending" })
      )
      await user.keyboard("{Escape}")
      expect(getOrder()).toEqual(["Alpha", "Dune", "Zephyr"])

      // Select all 3 items, then make restoring Zephyr fail inside archived_books_restore -> partial failure!
      await user.click(screen.getByRole("checkbox", { name: "Select all" }))
      expect(screen.getByText("3 selected")).toBeInTheDocument()

      // Seed two extra unselected archived books so Trash stays non-empty for batch permanent delete test
      const leftover1 = makeArchivedBook({
        id: "left-1",
        title: "Leftover One",
        archived_at: "2026-01-19T00:00:00.000Z",
      })
      const leftover2 = makeArchivedBook({
        id: "left-2",
        title: "Leftover Two",
        archived_at: "2026-01-18T00:00:00.000Z",
      })
      library.seedArchive([leftover1, leftover2])

      const originalRestore = library.archivedBooksRestore
      library.archivedBooksRestore = async (ids, commandId) => {
        const restorable = ids.filter((id) => id !== "arch-ghost")
        await originalRestore(restorable, commandId)
        if (ids.includes("arch-ghost")) {
          library.dispatchCommandError({
            code: 2007,
            key: "library.book.title_conflict",
            itemId: "arch-ghost",
          })
        }
      }

      await user.click(screen.getByRole("button", { name: "Restore selected" }))
      expect(
        extractInvokeCommandId(
          tauriTestHost.invokeCalls("archived_books_restore")[0]?.args
        )
      ).toBeTruthy()

      // Paired shiro://error alert surfaces for the failed item while succeeded items are removed and unchecked
      expect(
        await screen.findByText("A book with this title already exists.")
      ).toBeInTheDocument()
      await waitFor(() => {
        expect(screen.queryByText("Alpha")).not.toBeInTheDocument()
        expect(screen.queryByText("Dune")).not.toBeInTheDocument()
      })
      // Failed item ("Zephyr") stays in Trash AND retains its checked state ("1 selected")!
      expect(screen.getByText("Zephyr")).toBeInTheDocument()
      expect(screen.getByText("1 selected")).toBeInTheDocument()
      expect(
        screen.getByRole("checkbox", { name: 'Select "Zephyr"' })
      ).toHaveAttribute("aria-checked", "true")
      library.archivedBooksRestore = originalRestore

      // Active bookshelf now contains original "Dune" AND restored "Dune (1)" + "Alpha"!
      const activeTitles = library.getBooks().map((b) => b.title).sort()
      expect(activeTitles).toEqual(["Alpha", "Dune", "Dune (1)"])

      // Batch permanent delete on all remaining Trash items (Zephyr + Leftover One + Leftover Two)
      await user.click(screen.getByRole("checkbox", { name: "Select all" }))
      expect(screen.getByText("3 selected")).toBeInTheDocument()

      await user.click(
        screen.getByRole("button", { name: "Delete selected permanently" })
      )
      const confirmDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(confirmDialog).getByRole("button", {
          name: "Permanently delete",
        })
      )

      await waitFor(() => {
        expect(screen.getByText("Trash is empty.")).toBeInTheDocument()
      })
      expect(onBooksPurged).toHaveBeenCalledWith(
        expect.arrayContaining(["arch-ghost", "left-1", "left-2"])
      )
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

      const importBtn = screen.getByRole("button", { name: "Import book" })
      await user.click(importBtn)

      expect(await screen.findByText("tea.epub")).toBeInTheDocument()
      expect(screen.getByText(/Reading 45%/)).toBeInTheDocument()
      expect(
        screen.getByText("This book file format is not supported.")
      ).toBeInTheDocument()
      expect(getErrorNotifications()).toHaveLength(0)

      expect(importBtn).not.toBeDisabled()
      await user.click(importBtn)
      expect(await screen.findByText("appended.epub")).toBeInTheDocument()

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

      await user.click(expandBtn)
      await user.click(
        screen.getByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = screen.getByLabelText(/Concurrent imports/i)
      fireEvent.change(concurrencyInput, { target: { value: "8" } })
      expect(concurrencySpy).toHaveBeenCalledWith(8)

      await user.click(screen.getByRole("button", { name: "Retry" }))
      expect(retrySpy).toHaveBeenCalledWith(2)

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

      act(() => {
        library.completeLocalImport({ id: "b-new", title: "Fresh Import" })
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

    it("handles single-task Cancel import, Clear errors, and Cancel remaining buttons while guarding terminal tasks", async () => {
      const initialSnap = makeImportSnapshot({
        revision: 1,
        visible: true,
        tasks: [
          makeImportTask({
            id: 10,
            fileName: "active.epub",
            status: {
              state: "active",
              stage: "staging",
              progressPercent: 30,
              bytesProcessed: 300,
              totalBytes: 1000,
              speedBytesPerSec: 100,
              etaSeconds: 7,
            },
          }),
          makeImportTask({ id: 11, fileName: "queued.epub" }),
          makeImportTask({
            id: 12,
            fileName: "done.epub",
            status: { state: "succeeded", bookId: "b-done", title: "Done" },
          }),
          makeImportTask({
            id: 13,
            fileName: "broken.pdf",
            status: {
              state: "failed",
              error: makeRustErrorEvent({ message: "Read failed" }),
            },
          }),
        ],
      })

      const library = new FakeLibrary().setImportSnapshot(initialSnap)
      // Calling importCancelTask on succeeded/failed tasks is a no-op matching Rust cancel_task_internal!
      expect(await library.importCancelTask(12)).toBe(initialSnap)
      expect(await library.importCancelTask(13)).toBe(initialSnap)

      const cancelTaskSpy = vi.spyOn(library, "importCancelTask")
      const clearErrorsSpy = vi.spyOn(library, "importDismissErrors")
      const cancelAllSpy = vi.spyOn(library, "importCancelAll")

      const { user } = renderDesktopApp({
        bootstrap: readyLocalState(),
        library,
      })

      expect(await screen.findByText("queued.epub")).toBeInTheDocument()
      expect(screen.getByText("broken.pdf")).toBeInTheDocument()

      // Single-task Cancel import on queued.epub (id: 11)
      const queuedCard = screen
        .getByText("queued.epub")
        .closest<HTMLElement>("[data-import-task]")!
      await user.click(
        within(queuedCard).getByRole("button", { name: "Cancel import" })
      )
      expect(cancelTaskSpy).toHaveBeenCalledWith(11)
      await waitFor(() => {
        expect(screen.queryByText("queued.epub")).not.toBeInTheDocument()
      })

      // Clear errors button dismisses failed tasks
      await user.click(screen.getByRole("button", { name: "Clear errors" }))
      expect(clearErrorsSpy).toHaveBeenCalledTimes(1)
      await waitFor(() => {
        expect(screen.queryByText("broken.pdf")).not.toBeInTheDocument()
      })

      // Cancel remaining button cancels remaining active tasks while keeping succeeded tasks
      await user.click(screen.getByRole("button", { name: "Cancel remaining" }))
      expect(cancelAllSpy).toHaveBeenCalledTimes(1)
      await waitFor(() => {
        expect(screen.queryByText("active.epub")).not.toBeInTheDocument()
      })
      expect(screen.getByText("done.epub")).toBeInTheDocument()
    })

    it("caps rendered task items at 100 and shows overflow summary for massive queues", async () => {
      const tasks = Array.from({ length: 125 }, (_, i) =>
        makeImportTask({ id: i + 1, fileName: `book-${i + 1}.epub` })
      )
      tauriTestHost.attachLibrary(new FakeLibrary())

      renderWithProviders(<ImportPanel />, { withRuntime: true })
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("get_bootstrap_state")).toHaveLength(1)
      })
      act(() => {
        applyImportSnapshot(
          makeImportSnapshot({ revision: 1, visible: true, tasks })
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

      fireEvent.change(concurrencyInput, { target: { value: "1" } })
      expect(concurrencyInput.value).toBe("1")
      expect(setConcurrencySpy).toHaveBeenNthCalledWith(1, 1)

      fireEvent.change(concurrencyInput, { target: { value: "12" } })
      expect(concurrencyInput.value).toBe("12")
      expect(setConcurrencySpy).toHaveBeenNthCalledWith(2, 12)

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

      fireEvent.change(concurrencyInput, { target: { value: "2abc" } })
      expect(concurrencyInput.value).toBe("2abc")
      expect(setConcurrencySpy).toHaveBeenCalledTimes(2)

      fireEvent.blur(concurrencyInput)
      expect(concurrencyInput.value).toBe("12")
      expect(setConcurrencySpy).toHaveBeenCalledTimes(2)
    })

    it("enqueues dropped paths only once under React StrictMode, clears on leave/Escape/blur, and ignores empty-path drops", async () => {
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

      // drag leave dismisses overlay cleanly
      act(() => {
        tauriTestHost.emitDragDrop({ type: "leave" })
      })
      expect(
        screen.queryByText("Drop e-books to import")
      ).not.toBeInTheDocument()

      // Escape dismisses stuck overlay cleanly
      act(() => {
        tauriTestHost.emitDragDrop({
          type: "enter",
          paths: ["/books/a.epub"],
          position: { x: 10, y: 10 },
        })
      })
      fireEvent.keyDown(window, { key: "Escape" })
      expect(
        screen.queryByText("Drop e-books to import")
      ).not.toBeInTheDocument()

      // Blur also clears overlay cleanly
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

      // Empty-paths drop clears overlay and does NOT invoke import_enqueue_paths
      act(() => {
        tauriTestHost.emitDragDrop({
          type: "over",
          position: { x: 20, y: 20 },
        })
      })
      await act(async () => {
        tauriTestHost.emitDragDrop({
          type: "drop",
          paths: [],
          position: { x: 20, y: 20 },
        })
        await Promise.resolve()
      })
      expect(
        screen.queryByText("Drop e-books to import")
      ).not.toBeInTheDocument()
      expect(enqueuePaths).not.toHaveBeenCalled()

      // Non-empty drop invokes import_enqueue_paths EXACTLY once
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

      const { user } = renderMobileApp({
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

      await user.click(screen.getByRole("button", { name: "More" }))
      expect(await screen.findByText("Settings")).toBeInTheDocument()
      expect(screen.queryByText("Tasks")).not.toBeInTheDocument()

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

    it("on Android opens empty full-screen import UI via More -> Tasks and closes via button or Back", async () => {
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
      await user.click(await screen.findByText("Tasks"))

      const dialog = await screen.findByRole("dialog", { name: "Import Queue" })
      expect(dialog).toBeInTheDocument()
      expect(within(dialog).getByText("No import tasks")).toBeInTheDocument()
      expect(
        within(dialog).queryByRole("button", { name: "Import book" })
      ).not.toBeInTheDocument()

      await user.click(
        within(dialog).getByRole("button", { name: "Close import screen" })
      )
      expect(document.querySelector("[data-import-panel]")).toBeNull()

      await user.click(screen.getByRole("button", { name: "More" }))
      await user.click(await screen.findByText("Tasks"))
      expect(
        await screen.findByRole("dialog", { name: "Import Queue" })
      ).toBeInTheDocument()

      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
    })

    it("on Android keeps import UI closed during pick, opens via More -> Tasks with badges, and supports dismiss and clear completed", async () => {
      tauriTestHost.reset()
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary()
      const dismissSpy = vi.spyOn(library, "importDismissTask")
      const clearCompletedSpy = vi.spyOn(library, "importClearCompleted")
      let rev = 0
      library.setPickHandler(async () => {
        rev += 1
        return makeImportSnapshot({
          revision: rev,
          visible: true,
          stats: {
            total: 3,
            remaining: 1,
            active: 1,
            succeeded: 1,
            failed: 1,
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
            makeImportTask({
              id: 3,
              fileName: "Broken Android.pdf",
              status: {
                state: "failed",
                error: makeRustErrorEvent({ message: "Bad PDF" }),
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
      const importButtons = screen.getAllByRole("button", {
        name: "Import book",
      })
      expect(importButtons.length).toBeGreaterThanOrEqual(2)
      expect(tauriTestHost.dragDropListenerCount()).toBe(0)

      await user.click(importButtons[0]!)
      await act(async () => {
        await Promise.resolve()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(
        screen.queryByRole("button", { name: "Expand import panel" })
      ).not.toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "More" }))
      const tasksMenuItem = (await screen.findByText("Tasks")).closest(
        '[role="menuitem"]'
      ) as HTMLElement
      expect(
        tasksMenuItem.querySelector("[data-import-menu-remaining]")
      ).toHaveTextContent("1")
      expect(
        tasksMenuItem.querySelector("[data-import-menu-failed]")
      ).toHaveTextContent("1")

      await user.click(tasksMenuItem)
      const dialog = await screen.findByRole("dialog", { name: "Import Queue" })
      expect(dialog).toBeInTheDocument()
      expect(screen.getByText("Done Android.epub")).toBeInTheDocument()
      expect(screen.getByText("Active Android.epub")).toBeInTheDocument()
      expect(screen.getByText("Broken Android.pdf")).toBeInTheDocument()

      const doneCard = screen
        .getByText("Done Android.epub")
        .closest<HTMLElement>("[data-import-task]")!
      await user.click(
        within(doneCard).getByRole("button", { name: "Dismiss" })
      )
      expect(dismissSpy).toHaveBeenCalledWith(1)
      await waitFor(() => {
        expect(screen.queryByText("Done Android.epub")).not.toBeInTheDocument()
      })

      rev = 10
      act(() => {
        const completedSnap = makeImportSnapshot({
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
        library.setImportSnapshot(completedSnap)
        tauriTestHost.emitImportState(completedSnap)
      })
      expect(screen.getByText("2/2 processed")).toBeInTheDocument()

      await user.click(
        within(dialog).getByRole("button", { name: "Clear completed" })
      )
      expect(clearCompletedSpy).toHaveBeenCalledTimes(1)
      expect(await within(dialog).findByText("No import tasks")).toBeInTheDocument()

      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
    })

    it("keeps underlying Settings dialog open while MobileImportScreen focuses inputs and closes via Back or Escape regardless of focus target", async () => {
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
      const overDialogSnap = makeImportSnapshot({
        revision: 1,
        visible: true,
        concurrency: 4,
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
        openMobileImportPanel()
      })

      expect(
        screen.getByRole("dialog", { name: "Import Queue" })
      ).toBeInTheDocument()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      await user.click(
        screen.getByRole("button", { name: "Import concurrency settings" })
      )
      const concurrencyInput = (await screen.findByLabelText(
        /Concurrent imports/i
      )) as HTMLInputElement
      await user.clear(concurrencyInput)
      await user.type(concurrencyInput, "8{Enter}")
      expect(concurrencyInput.value).toBe("8")
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // First Android Back closes ONLY MobileImportScreen; Settings stays open
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // Re-open while focus remains inside underlying Settings dialog -> Escape still closes ONLY MobileImportScreen!
      act(() => {
        langButton.focus()
        openMobileImportPanel()
      })
      expect(
        screen.getByRole("dialog", { name: "Import Queue" })
      ).toBeInTheDocument()
      await user.keyboard("{Escape}")
      expect(document.querySelector("[data-import-panel]")).toBeNull()
      expect(screen.getByText("Color Theme")).toBeInTheDocument()

      // Next Android Back closes Settings dialog without exiting app
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(screen.queryByText("Color Theme")).not.toBeInTheDocument()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
    })
  })
})
