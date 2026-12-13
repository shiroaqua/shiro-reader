import { useState } from "react"
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { ArchivedBookList } from "@shiro/ui-shared/features/books/archived-book-list"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { BookshelfHeaderTitle } from "@shiro/ui-shared/features/books/bookshelf-header-title"
import { MergeGroupsDialog } from "@shiro/ui-shared/features/books/group-dialogs"
import { dispatchBack } from "@shiro/ui-shared/lib/back-navigation"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type GroupTreeNode,
} from "@shiro/ui-shared/lib/types"
import {
  makeArchivedBookItem,
  makeArchivedGroupItem,
  makeBook,
  makeBookTag,
  makeGroupTreeNode,
  makeTagNode,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { setTouchDevice, triggerTouchLongPress } from "../support/media"
import { tauriTestHost } from "../support/mock-tauri"
import {
  renderDesktopApp,
  renderMobileApp,
  renderWithProviders,
} from "../support/render"

function BookshelfGroupHarness({
  initialSearch = "",
  enableDrag = true,
  onBooksArchived,
}: {
  initialSearch?: string
  enableDrag?: boolean
  onBooksArchived?: (bookIds: readonly string[]) => void
}) {
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [search, setSearch] = useState(initialSearch)
  const [currentGroupId, setCurrentGroupId] = useState<string | null>(null)

  return (
    <div>
      <header className="flex items-center gap-2">
        <BookshelfHeaderTitle
          currentGroupId={currentGroupId}
          onSelectGroup={setCurrentGroupId}
          enableDropTarget={enableDrag}
        />
        <div ref={setHeaderOverlay} />
        <BookSearch
          value={search}
          onChange={setSearch}
          groupId={currentGroupId}
        />
      </header>
      <BookshelfBooks
        headerOverlay={headerOverlay}
        search={search}
        enableDrag={enableDrag}
        onSearchChange={setSearch}
        currentGroupId={currentGroupId}
        onCurrentGroupIdChange={setCurrentGroupId}
        onBooksArchived={onBooksArchived}
      />
    </div>
  )
}

function stubElementFromPoint(
  resolver: (x: number, y: number) => Element | null
): () => void {
  const original = Object.getOwnPropertyDescriptor(
    document,
    "elementFromPoint"
  )
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: resolver,
  })
  return () => {
    if (original) {
      Object.defineProperty(document, "elementFromPoint", original)
    } else {
      delete (document as unknown as Record<string, unknown>)["elementFromPoint"]
    }
  }
}

describe("Book Groups Frontend Integration", () => {
  it("creates root and nested groups with client validation and backend conflict feedback", async () => {
    const library = new FakeLibrary()
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />, {
      withRuntime: true,
      withErrorAlerts: true,
    })

    expect(
      await screen.findByText("Bookshelf has no books yet.")
    ).toBeInTheDocument()

    // Toolbar buttons are uniform icon-only controls
    const newGroupToolbarBtn = screen.getByRole("button", { name: "New group" })
    const sortToolbarBtn = screen.getByRole("button", { name: "Date modified" })
    const importToolbarBtn = screen.getAllByRole("button", {
      name: "Import book",
    })[0]!
    expect(newGroupToolbarBtn.textContent).toBe("")
    expect(sortToolbarBtn.textContent).toBe("")
    expect(importToolbarBtn.textContent).toBe("")

    // Open New group dialog at top level (no "Location: Root" hint)
    await user.click(newGroupToolbarBtn)
    const dialog = await screen.findByRole("dialog", { name: "New group" })
    expect(within(dialog).queryByText(/Location:/)).not.toBeInTheDocument()

    const nameInput = within(dialog).getByRole("textbox", {
      name: "Group name",
    })
    const createBtn = within(dialog).getByRole("button", { name: "Create" })
    expect(createBtn).toBeDisabled()

    // Invalid slash character blocked inline
    await user.type(nameInput, "Sci/Fi")
    expect(
      within(dialog).getByText(/Name cannot contain slashes/)
    ).toBeInTheDocument()
    expect(createBtn).toBeDisabled()

    // Create valid root group
    await user.clear(nameInput)
    await user.type(nameInput, "Fiction")
    expect(createBtn).toBeEnabled()
    await user.click(createBtn)

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })
    expect(
      screen.getByRole("heading", { name: "Fiction" })
    ).toBeInTheDocument()
    expect(screen.queryByText("1 group")).not.toBeInTheDocument()

    // Duplicate sibling name is blocked inline
    await user.click(screen.getAllByRole("button", { name: "New group" })[0]!)
    const dupDialog = await screen.findByRole("dialog", { name: "New group" })
    await user.type(
      within(dupDialog).getByRole("textbox", { name: "Group name" }),
      "Fiction"
    )
    expect(
      within(dupDialog).getByText("A group with this name already exists here.")
    ).toBeInTheDocument()
    expect(
      within(dupDialog).getByRole("button", { name: "Create" })
    ).toBeDisabled()
    await user.click(within(dupDialog).getByRole("button", { name: "Cancel" }))

    // Enter Fiction and verify empty state has no "Go up" button, while header shows Bookshelf > Fiction
    await user.click(screen.getByRole("heading", { name: "Fiction" }))
    expect(
      await screen.findByText("This group is empty.")
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: "Go up" })
    ).not.toBeInTheDocument()

    const breadcrumb = screen.getByRole("navigation", { name: "Group path" })
    expect(within(breadcrumb).getByText("Bookshelf")).toBeInTheDocument()
    expect(within(breadcrumb).getByText("Fiction")).toBeInTheDocument()

    await user.click(screen.getAllByRole("button", { name: "New group" })[0]!)
    const childDialog = await screen.findByRole("dialog", { name: "New group" })
    expect(
      within(childDialog).getByText("Location: Fiction")
    ).toBeInTheDocument()
    await user.type(
      within(childDialog).getByRole("textbox", { name: "Group name" }),
      "Sci-Fi"
    )
    await user.click(
      within(childDialog).getByRole("button", { name: "Create" })
    )

    await waitFor(() => {
      expect(
        screen.getByRole("heading", { name: "Sci-Fi" })
      ).toBeInTheDocument()
    })
  })

  it("renders 2x2 folder previews (including recursive covers & undownloaded cloud safety) and navigates via breadcrumbs", async () => {
    const subGroup = makeGroupTreeNode({ id: "g-sub", name: "Classic" })
    const parentGroup = makeGroupTreeNode({
      id: "g-parent",
      name: "Literature",
      children: [subGroup],
    })
    const emptyGroup = makeGroupTreeNode({ id: "g-empty", name: "Empty" })

    const b1 = makeBook({ id: "b1", title: "Book One", group_id: "g-parent" })
    const b2 = makeBook({
      id: "b2",
      title: "Book Two",
      group_id: "g-sub",
    })
    const b3 = makeBook({ id: "b3", title: "Book Three", group_id: "g-sub" })
    const rootBook = makeBook({
      id: "b-root",
      title: "Root Book",
      group_id: null,
    })

    const library = new FakeLibrary()
      .seedGroups([parentGroup, emptyGroup])
      .seedBooks([b1, b2, b3, rootBook])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)

    const parentCard = (
      await screen.findByRole("heading", { name: "Literature" })
    ).closest("li")!
    const emptyCard = screen
      .getByRole("heading", { name: "Empty" })
      .closest("li")!

    // Literature has 3 books: renders 3 book-cover slots (no 4th placeholder), 3 cover imgs, no count badge or folder icon
    expect(within(parentCard).queryByText("3 books")).not.toBeInTheDocument()
    expect(
      parentCard.querySelectorAll('[data-slot="book-cover"]')
    ).toHaveLength(3)
    const coverImages = parentCard.querySelectorAll("img")
    expect(coverImages).toHaveLength(3)

    // Empty group has 0 cover images, 0 placeholder slots, and no folder icon svg
    expect(emptyCard.querySelectorAll('[data-slot="book-cover"]')).toHaveLength(0)
    expect(emptyCard.querySelectorAll("img")).toHaveLength(0)
    expect(emptyCard.querySelector('[data-slot="group-cover"] svg')).toBeNull()

    // Navigate Literature -> Classic -> back to Literature -> back to Bookshelf
    await user.click(screen.getByRole("heading", { name: "Literature" }))
    expect(
      await screen.findByRole("heading", { name: "Book One" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Classic" })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("heading", { name: "Root Book" })
    ).not.toBeInTheDocument()

    await user.click(screen.getByRole("heading", { name: "Classic" }))
    expect(
      await screen.findByRole("heading", { name: "Book Two" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Book Three" })
    ).toBeInTheDocument()

    const nav = screen.getByRole("navigation", { name: "Group path" })
    await user.click(within(nav).getByRole("button", { name: "Literature" }))
    expect(
      await screen.findByRole("heading", { name: "Book One" })
    ).toBeInTheDocument()

    await user.click(
      within(screen.getByRole("navigation", { name: "Group path" })).getByRole(
        "button",
        { name: "Bookshelf" }
      )
    )
    expect(
      await screen.findByRole("heading", { name: "Root Book" })
    ).toBeInTheDocument()
  })

  it("supports group inline rename, move (excluding subtree), dissolve, and archive with book eviction", async () => {
    const childGroup = makeGroupTreeNode({ id: "g-child", name: "Subgroup" })
    const parentGroup = makeGroupTreeNode({
      id: "g-parent",
      name: "Parent",
      children: [childGroup],
    })
    const targetGroup = makeGroupTreeNode({ id: "g-target", name: "Target" })
    const bChild = makeBook({
      id: "b-child",
      title: "Nested Book",
      group_id: "g-child",
    })
    const bParent = makeBook({
      id: "b-parent",
      title: "Parent Book",
      group_id: "g-parent",
    })

    const library = new FakeLibrary()
      .seedGroups([parentGroup, targetGroup])
      .seedBooks([bChild, bParent])
    tauriTestHost.attachLibrary(library)

    const onBooksArchived = vi.fn()
    const { user } = renderWithProviders(
      <BookshelfGroupHarness onBooksArchived={onBooksArchived} />
    )

    const parentHeading = await screen.findByRole("heading", { name: "Parent" })

    // Inline rename: Escape cancels, Enter submits
    await user.pointer({ keys: "[MouseRight]", target: parentHeading })
    await user.click(await screen.findByRole("menuitem", { name: "Rename" }))
    const renameInput = screen.getByRole("textbox", { name: "Group name" })
    expect(renameInput).toHaveValue("Parent")
    await user.keyboard("{Escape}")
    expect(tauriTestHost.invokeCalls("group_rename")).toHaveLength(0)

    await user.pointer({
      keys: "[MouseRight]",
      target: screen.getByRole("heading", { name: "Parent" }),
    })
    await user.click(await screen.findByRole("menuitem", { name: "Rename" }))
    const renameInput2 = screen.getByRole("textbox", { name: "Group name" })
    await user.clear(renameInput2)
    await user.type(renameInput2, "Renamed Parent{Enter}")

    await waitFor(() => {
      expect(
        screen.getByRole("heading", { name: "Renamed Parent" })
      ).toBeInTheDocument()
    })

    // Move group: self and descendants are excluded from targets
    await user.pointer({
      keys: "[MouseRight]",
      target: screen.getByRole("heading", { name: "Renamed Parent" }),
    })
    await user.click(await screen.findByRole("menuitem", { name: "Move to…" }))
    const moveDialog = await screen.findByRole("dialog", {
      name: 'Move group "Renamed Parent" to',
    })
    expect(
      within(moveDialog).queryByRole("button", { name: "Renamed Parent" })
    ).not.toBeInTheDocument()
    expect(
      within(moveDialog).queryByRole("button", { name: "Subgroup" })
    ).not.toBeInTheDocument()
    await user.click(
      within(moveDialog).getByRole("button", { name: "Target" })
    )

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Renamed Parent" })
      ).not.toBeInTheDocument()
    })

    // Enter Target -> Dissolve Renamed Parent -> promotes Subgroup & Parent Book into Target
    await user.click(screen.getByRole("heading", { name: "Target" }))
    expect(
      await screen.findByRole("heading", { name: "Renamed Parent" })
    ).toBeInTheDocument()

    await user.pointer({
      keys: "[MouseRight]",
      target: screen.getByRole("heading", { name: "Renamed Parent" }),
    })
    await user.click(
      await screen.findByRole("menuitem", { name: "Dissolve group" })
    )
    const dissolveAlert = await screen.findByRole("alertdialog")
    expect(
      within(dissolveAlert).getByText(
        /Only the group container will be removed/
      )
    ).toBeInTheDocument()
    await user.click(
      within(dissolveAlert).getByRole("button", { name: "Dissolve group" })
    )

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Renamed Parent" })
      ).not.toBeInTheDocument()
    })
    expect(
      screen.getByRole("heading", { name: "Subgroup" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Parent Book" })
    ).toBeInTheDocument()

    // Return to root and archive Target -> moves Target, Subgroup, Parent Book & Nested Book to trash
    await user.click(
      within(screen.getByRole("navigation", { name: "Group path" })).getByRole(
        "button",
        { name: "Bookshelf" }
      )
    )
    await user.pointer({
      keys: "[MouseRight]",
      target: await screen.findByRole("heading", { name: "Target" }),
    })
    await user.click(await screen.findByRole("menuitem", { name: "Delete" }))
    const archiveAlert = await screen.findByRole("alertdialog")
    expect(
      within(archiveAlert).getByText(/Contains 1 subgroup, 2 books/)
    ).toBeInTheDocument()
    await user.click(
      within(archiveAlert).getByRole("button", { name: "Delete" })
    )

    await waitFor(() => {
      expect(
        screen.getByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
    })
    expect(onBooksArchived).toHaveBeenCalledWith(
      expect.arrayContaining(["b-child", "b-parent"])
    )
    expect(library.getArchivedGroups()).toHaveLength(1)
  })

  it("moves books via context menu, touch ActionSheet, and batch selection bar", async () => {
    const fiction = makeGroupTreeNode({ id: "g-fiction", name: "Fiction" })
    const b1 = makeBook({ id: "b1", title: "Dune" })
    const b2 = makeBook({ id: "b2", title: "Foundation" })
    const b3 = makeBook({ id: "b3", title: "Solaris" })

    const library = new FakeLibrary()
      .seedGroups([fiction])
      .seedBooks([b1, b2, b3])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)

    // Single book via context menu
    const duneHeading = await screen.findByRole("heading", { name: "Dune" })
    await user.pointer({ keys: "[MouseRight]", target: duneHeading })
    await user.click(
      await screen.findByRole("menuitem", { name: "Move to group…" })
    )
    const singleDialog = await screen.findByRole("dialog", {
      name: 'Move "Dune" to group',
    })
    await user.click(
      within(singleDialog).getByRole("button", { name: "Fiction" })
    )
    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Dune" })
      ).not.toBeInTheDocument()
    })

    // Batch move remaining 2 books via selection bar
    await user.click(screen.getByRole("button", { name: 'Select "Foundation"' }))
    await user.click(screen.getByRole("button", { name: 'Select "Solaris"' }))
    const toolbar = screen.getByRole("toolbar", { name: "Selection actions" })
    await user.click(
      within(toolbar).getByRole("button", { name: "Move to group…" })
    )
    const batchDialog = await screen.findByRole("dialog", {
      name: "Move 2 selected books to group",
    })
    await user.click(
      within(batchDialog).getByRole("button", { name: "Fiction" })
    )

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Foundation" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Solaris" })
      ).not.toBeInTheDocument()
    })

    // Touch ActionSheet move back to root
    setTouchDevice(true)
    await user.click(screen.getByRole("heading", { name: "Fiction" }))
    const duneInGroupCard = (
      await screen.findByRole("heading", { name: "Dune" })
    ).closest("li")!
    triggerTouchLongPress(duneInGroupCard)
    await user.click(
      await screen.findByRole("button", { name: "Move to group…" })
    )
    const touchMoveDialog = await screen.findByRole("dialog", {
      name: 'Move "Dune" to group',
    })
    await user.click(
      within(touchMoveDialog).getByRole("button", { name: "Bookshelf" })
    )
    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Dune" })
      ).not.toBeInTheDocument()
    })
    expect(library.getBooks().find((b) => b.id === "b1")?.group_id).toBeNull()
  })

  it("supports desktop pointer drag-and-drop onto group cards and breadcrumbs, and cancels on Escape", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Sub" })
    const g1 = makeGroupTreeNode({
      id: "g-1",
      name: "Folder A",
      children: [sub],
    })
    const g2 = makeGroupTreeNode({ id: "g-2", name: "Folder B" })
    const b1 = makeBook({ id: "b1", title: "Book One" })
    const b2 = makeBook({ id: "b2", title: "Book Two" })

    const library = new FakeLibrary()
      .seedGroups([g1, g2])
      .seedBooks([b1, b2])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)

    const cardOne = (
      await screen.findByRole("heading", { name: "Book One" })
    ).closest("li")!
    const folderA = screen
      .getByRole("heading", { name: "Folder A" })
      .closest("li")!
    const folderB = screen
      .getByRole("heading", { name: "Folder B" })
      .closest("li")!

    // Escape cancels drag without moving
    let restoreHit = stubElementFromPoint(() => folderA)
    try {
      fireEvent.pointerDown(cardOne, {
        button: 0,
        pointerId: 1,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 1,
        clientX: 50,
        clientY: 50,
      })
      expect(folderA).toHaveAttribute("data-drop-active", "true")
      fireEvent.keyDown(window, { key: "Escape" })
      fireEvent.pointerUp(window, { pointerId: 1, clientX: 50, clientY: 50 })
    } finally {
      restoreHit()
    }
    expect(tauriTestHost.invokeCalls("books_move_to_group")).toHaveLength(0)

    // Drag selected books (b1 + b2) into Folder A
    await user.click(screen.getByRole("button", { name: 'Select "Book One"' }))
    await user.click(screen.getByRole("button", { name: 'Select "Book Two"' }))
    restoreHit = stubElementFromPoint(() => folderA)
    try {
      fireEvent.pointerDown(cardOne, {
        button: 0,
        pointerId: 2,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 2,
        clientX: 60,
        clientY: 60,
      })
      fireEvent.pointerUp(window, { pointerId: 2, clientX: 60, clientY: 60 })
    } finally {
      restoreHit()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Book One" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Book Two" })
      ).not.toBeInTheDocument()
    })

    // Drag Folder A into Folder B (and verify dropping Folder A on itself is rejected)
    restoreHit = stubElementFromPoint((x) => (x < 100 ? folderA : folderB))
    try {
      fireEvent.pointerDown(folderA, {
        button: 0,
        pointerId: 3,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 3,
        clientX: 50,
        clientY: 50,
      })
      expect(folderA).not.toHaveAttribute("data-drop-active")
      fireEvent.pointerMove(window, {
        pointerId: 3,
        clientX: 150,
        clientY: 50,
      })
      expect(folderB).toHaveAttribute("data-drop-active", "true")
      fireEvent.pointerUp(window, { pointerId: 3, clientX: 150, clientY: 50 })
    } finally {
      restoreHit()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Folder A" })
      ).not.toBeInTheDocument()
    })

    // Enter Folder B -> Enter Folder A -> Drag Book One onto Bookshelf breadcrumb to move to root
    await user.click(screen.getByRole("heading", { name: "Folder B" }))
    await user.click(await screen.findByRole("heading", { name: "Folder A" }))
    const bookOneInside = (
      await screen.findByRole("heading", { name: "Book One" })
    ).closest("li")!
    const rootBreadcrumb = within(
      screen.getByRole("navigation", { name: "Group path" })
    ).getByRole("button", { name: "Bookshelf" })

    restoreHit = stubElementFromPoint(() => rootBreadcrumb)
    try {
      fireEvent.pointerDown(bookOneInside, {
        button: 0,
        pointerId: 4,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 4,
        clientX: 30,
        clientY: 5,
      })
      expect(rootBreadcrumb).toHaveAttribute("data-drop-active", "true")
      fireEvent.pointerUp(window, { pointerId: 4, clientX: 30, clientY: 5 })
    } finally {
      restoreHit()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Book One" })
      ).not.toBeInTheDocument()
    })
    expect(library.getBooks().find((b) => b.id === "b1")?.group_id).toBeNull()
  })

  it("scopes text and #tag search inside the active group and subgroups, and resets cleanly when returning to root", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Sub" })
    const parent = makeGroupTreeNode({
      id: "g-parent",
      name: "Parent",
      children: [sub],
    })
    const other = makeGroupTreeNode({ id: "g-other", name: "Other" })

    const sciFi = makeTagNode({ id: "t-scifi", name: "SciFi" })
    const history = makeTagNode({ id: "t-history", name: "History" })

    const bParent = makeBook({
      id: "b-parent",
      title: "Dune",
      group_id: "g-parent",
    })
    const bSub = makeBook({
      id: "b-sub",
      title: "Dune Messiah",
      group_id: "g-sub",
    })
    const bOther = makeBook({
      id: "b-other",
      title: "Dune Elsewhere",
      group_id: "g-other",
    })

    const library = new FakeLibrary()
      .seedGroups([parent, other])
      .seedTags([sciFi, history])
      .seedBooks([bParent, bSub, bOther])
      .seedBindings("b-parent", [makeBookTag("t-scifi")])
      .seedBindings("b-other", [makeBookTag("t-history")])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)

    // Enter Parent
    await user.click(await screen.findByRole("heading", { name: "Parent" }))
    expect(
      await screen.findByRole("heading", { name: "Dune" })
    ).toBeInTheDocument()

    // Search "Dune": matches Parent + Sub, excludes Other
    const searchInput = screen.getByRole("combobox", { name: "Search books" })
    await user.type(searchInput, "Dune")
    expect(screen.getByRole("heading", { name: "Dune" })).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Dune Messiah" })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("heading", { name: "Dune Elsewhere" })
    ).not.toBeInTheDocument()
    expect(screen.getByText("2 of 2 books")).toBeInTheDocument()

    // Opening # suggestions inside Parent scopes tag counts to Parent + Sub only
    await user.clear(searchInput)
    await user.type(searchInput, "#")
    const listbox = await screen.findByRole("listbox")
    const scifiOption = within(listbox).getByRole("option", { name: /SciFi/ })
    const historyOption = within(listbox).getByRole("option", {
      name: /History/,
    })
    expect(within(scifiOption).getByText("1 book")).toBeInTheDocument()
    expect(within(historyOption).getByText("0 books")).toBeInTheDocument()

    // Tag filter #History yields 0 results inside Parent and shows Search entire bookshelf CTA
    await user.clear(searchInput)
    await user.type(searchInput, "#History ")
    expect(await screen.findByText("No matching books")).toBeInTheDocument()
    await user.click(
      screen.getByRole("button", { name: "Search entire bookshelf" })
    )

    // At root, #History matches Dune Elsewhere
    expect(
      await screen.findByRole("heading", { name: "Dune Elsewhere" })
    ).toBeInTheDocument()
    expect(screen.getByText("1 of 3 books")).toBeInTheDocument()
  })

  it("displays clickable group path in BookPropertiesDialog and handles Android back navigation hierarchy", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Classic" })
    const parent = makeGroupTreeNode({
      id: "g-parent",
      name: "Fiction",
      children: [sub],
    })
    const bookInSub = makeBook({
      id: "b-sub",
      title: "Foundation",
      group_id: "g-sub",
    })
    const rootBook = makeBook({
      id: "b-root",
      title: "Ungrouped Title",
      group_id: null,
    })

    tauriTestHost.setPlatform("android")
    tauriTestHost.onInvoke("trigger_long_press_haptic", () => undefined)
    tauriTestHost.onInvoke("import_get_state", () => ({
      revision: 0,
      visible: false,
      concurrency: 4,
      completedCounter: 0,
      stats: { total: 0, remaining: 0, active: 0, succeeded: 0, failed: 0 },
      hasDismissibleErrors: false,
      tasks: [],
    }))

    const library = new FakeLibrary()
      .seedGroups([parent])
      .seedBooks([bookInSub, rootBook])
    tauriTestHost.attachLibrary(library)

    const { user } = renderMobileApp({ library })

    // Open rootBook Properties -> shows Ungrouped
    const rootCard = (
      await screen.findByRole("heading", { name: "Ungrouped Title" })
    ).closest("li")!
    triggerTouchLongPress(rootCard)
    await user.click(await screen.findByRole("button", { name: "Properties" }))
    const rootDialog = await screen.findByRole("dialog", {
      name: "Book Details",
    })
    expect(within(rootDialog).getByText("Ungrouped")).toBeInTheDocument()
    await user.click(within(rootDialog).getByRole("button", { name: "Back" }))

    // Navigate into Fiction -> Classic -> open Foundation Properties -> shows Fiction / Classic
    await user.click(screen.getByRole("heading", { name: "Fiction" }))
    await user.click(await screen.findByRole("heading", { name: "Classic" }))
    const mobileHeader = document.querySelector("header")!
    expect(
      within(mobileHeader).getByRole("navigation", { name: "Group path" })
    ).toBeInTheDocument()
    expect(
      within(mobileHeader).getByRole("button", { name: "Search" })
    ).toBeInTheDocument()
    const subCard = (
      await screen.findByRole("heading", { name: "Foundation" })
    ).closest("li")!
    triggerTouchLongPress(subCard)
    await user.click(await screen.findByRole("button", { name: "Properties" }))
    const subDialog = await screen.findByRole("dialog", {
      name: "Book Details",
    })
    expect(
      within(subDialog).getByRole("button", { name: "Fiction / Classic" })
    ).toBeInTheDocument()

    // Clicking the group path closes dialog and keeps/navigates to Classic
    await user.click(
      within(subDialog).getByRole("button", { name: "Fiction / Classic" })
    )
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })

    // Android back steps up: Classic -> Fiction -> Root (bookshelf)
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    expect(
      await screen.findByRole("heading", { name: "Classic" })
    ).toBeInTheDocument()

    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    expect(
      await screen.findByRole("heading", { name: "Fiction" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Ungrouped Title" })
    ).toBeInTheDocument()
  })

  it("handles unified Trash with archived books and groups, same-ID key isolation, mixed restore & purge", async () => {
    const sameId = "shared-uuid"
    const archivedBookSameId = makeArchivedBookItem({
      id: sameId,
      title: "Book With Shared ID",
      archived_at: "2026-01-22T00:00:00.000Z",
    })
    const archivedGroupSameId = makeArchivedGroupItem({
      id: sameId,
      name: "Group With Shared ID",
      archived_at: "2026-01-21T00:00:00.000Z",
      child_group_count: 1,
      book_count: 2,
      preview_book_ids: ["p-local", "p-second"],
    })
    const emptyArchivedGroup = makeArchivedGroupItem({
      id: "g-empty",
      name: "Empty Folder",
      archived_at: "2026-01-20T00:00:00.000Z",
      child_group_count: 0,
      book_count: 0,
    })

    const library = new FakeLibrary()
      .seedArchive([archivedBookSameId])
      .seedArchivedGroups([archivedGroupSameId, emptyArchivedGroup])
    tauriTestHost.attachLibrary(library)

    const onBooksPurged = vi.fn()
    const { user } = renderWithProviders(
      <ArchivedBookList onBooksPurged={onBooksPurged} />,
      { withErrorAlerts: true }
    )

    expect(
      await screen.findByText("Book With Shared ID")
    ).toBeInTheDocument()
    const groupTrashRow = screen
      .getByText("Group With Shared ID")
      .closest("li")!
    expect(
      groupTrashRow.querySelector('[data-slot="group-cover"]')
    ).toBeInTheDocument()
    const groupTrashCovers = groupTrashRow.querySelectorAll("img")
    expect(groupTrashCovers).toHaveLength(2)
    expect(groupTrashCovers[0]!.getAttribute("src")).toContain("p-local")
    expect(groupTrashCovers[1]!.getAttribute("src")).toContain("p-second")
    expect(screen.getByText("Contains 1 subgroup, 2 books")).toBeInTheDocument()
    expect(screen.getByText("Empty Folder")).toBeInTheDocument()
    expect(screen.getByText("Empty group")).toBeInTheDocument()
    expect(screen.getByText("3 items")).toBeInTheDocument()

    // Select both the book and the group sharing the same ID -> mixed restore
    await user.click(
      screen.getByRole("checkbox", { name: 'Select "Book With Shared ID"' })
    )
    await user.click(
      screen.getByRole("checkbox", {
        name: 'Select group "Group With Shared ID"',
      })
    )
    expect(screen.getByText("2 selected")).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: "Restore selected" }))

    await waitFor(() => {
      expect(
        screen.queryByText("Book With Shared ID")
      ).not.toBeInTheDocument()
      expect(
        screen.queryByText("Group With Shared ID")
      ).not.toBeInTheDocument()
    })
    expect(library.getBooks().map((b) => b.id)).toEqual([sameId])
    expect(library.getGroups().map((g) => g.id)).toEqual([sameId])

    // Re-seed one archived book and test mixed batch permanent delete
    library.seedArchive([
      makeArchivedBookItem({
        id: "b-purge",
        title: "Doomed Book",
        archived_at: "2026-01-19T00:00:00.000Z",
      }),
    ])
    expect(await screen.findByText("Doomed Book")).toBeInTheDocument()
    await user.click(screen.getByRole("checkbox", { name: "Select all" }))
    await user.click(
      screen.getByRole("button", { name: "Delete selected permanently" })
    )

    const confirmDialog = await screen.findByRole("alertdialog")
    expect(
      within(confirmDialog).getByText("Permanently delete selected items?")
    ).toBeInTheDocument()
    expect(
      within(confirmDialog).getByText(/Subgroups and books inside selected groups/)
    ).toBeInTheDocument()

    await user.click(
      within(confirmDialog).getByRole("button", { name: "Permanently delete" })
    )

    await waitFor(() => {
      expect(screen.getByText("Trash is empty.")).toBeInTheDocument()
    })
    expect(onBooksPurged).toHaveBeenCalledWith(["b-purge"])
    expect(library.getArchive()).toHaveLength(0)
    expect(library.getArchivedGroups()).toHaveLength(0)
  })

  it("merges breadcrumb into DesktopApp header alongside search and shows archived group cover previews in Trash", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Classic" })
    const parent = makeGroupTreeNode({
      id: "g-parent",
      name: "Fiction",
      children: [sub],
    })
    const b1 = makeBook({ id: "b1", title: "Dune", group_id: "g-parent" })
    const b2 = makeBook({ id: "b2", title: "Foundation", group_id: "g-sub" })

    const library = new FakeLibrary()
      .seedGroups([parent])
      .seedBooks([b1, b2])
    const { user } = renderDesktopApp({ library })

    await user.click(await screen.findByRole("heading", { name: "Fiction" }))
    await user.click(await screen.findByRole("heading", { name: "Classic" }))

    const desktopHeader = document.querySelector("header")!
    expect(
      within(desktopHeader).getByRole("navigation", { name: "Group path" })
    ).toBeInTheDocument()
    expect(
      within(desktopHeader).getByRole("combobox", { name: "Search books" })
    ).toBeInTheDocument()
    expect(
      within(desktopHeader).getByRole("heading", { name: "Classic" })
    ).toBeInTheDocument()

    // Click Bookshelf in header breadcrumb -> archive Fiction -> check Trash cover previews
    await user.click(
      within(desktopHeader).getByRole("button", { name: "Bookshelf" })
    )
    await user.pointer({
      keys: "[MouseRight]",
      target: await screen.findByRole("heading", { name: "Fiction" }),
    })
    await user.click(await screen.findByRole("menuitem", { name: "Delete" }))
    const alertDialog = await screen.findByRole("alertdialog")
    await user.click(
      within(alertDialog).getByRole("button", { name: "Delete" })
    )

    await waitFor(() => {
      expect(
        screen.getByText("Bookshelf has no books yet.")
      ).toBeInTheDocument()
    })

    await user.click(screen.getByRole("button", { name: "Trash" }))
    const trashRow = (await screen.findByText("Fiction")).closest("li")!
    expect(
      trashRow.querySelector('[data-slot="group-cover"]')
    ).toBeInTheDocument()
    const imgs = trashRow.querySelectorAll("img")
    expect(imgs).toHaveLength(2)
    expect(imgs[0]!.getAttribute("src")).toContain("b1")
    expect(imgs[1]!.getAttribute("src")).toContain("b2")
  })

  it("supports mixed multi-selection (books + groups) and drags all selected items into a group with Explorer-style overlay", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Sub" })
    const folderA = makeGroupTreeNode({
      id: "g-a",
      name: "Folder A",
      children: [sub],
    })
    const folderB = makeGroupTreeNode({ id: "g-b", name: "Folder B" })
    const b1 = makeBook({ id: "b1", title: "Book One" })
    const b2 = makeBook({ id: "b2", title: "Book Two" })

    const library = new FakeLibrary()
      .seedGroups([folderA, folderB])
      .seedBooks([b1, b2])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)

    const cardA = (
      await screen.findByRole("heading", { name: "Folder A" })
    ).closest("li")!
    const cardB = screen
      .getByRole("heading", { name: "Folder B" })
      .closest("li")!
    const bookOneCard = screen
      .getByRole("heading", { name: "Book One" })
      .closest("li")!

    // Select Folder A + Book One + Book Two (mixed selection)
    await user.click(
      screen.getByRole("button", { name: 'Select group "Folder A"' })
    )
    await user.click(screen.getByRole("button", { name: 'Select "Book One"' }))
    await user.click(screen.getByRole("button", { name: 'Select "Book Two"' }))

    const toolbar = screen.getByRole("toolbar", { name: "Selection actions" })
    expect(within(toolbar).getByText("3 selected")).toBeInTheDocument()
    expect(
      within(toolbar).queryByRole("button", { name: "Tags" })
    ).not.toBeInTheDocument()

    // Drag Book One (one of the selected items) onto Folder B
    const restoreHit = stubElementFromPoint(() => cardB)
    try {
      fireEvent.pointerDown(bookOneCard, {
        button: 0,
        pointerId: 10,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 10,
        clientX: 60,
        clientY: 60,
      })

      const overlay = document.querySelector<HTMLElement>(
        '[data-slot="bookshelf-drag-overlay"]'
      )!
      expect(overlay).toBeInTheDocument()
      expect(overlay).toHaveAttribute("data-drag-phase", "dragging")
      expect(overlay).toHaveAttribute("data-drop-hover-status", "valid")
      expect(
        overlay.querySelector('[data-slot="bookshelf-drag-count"]')
      ).toHaveTextContent("3")
      expect(
        overlay.querySelector('[data-slot="bookshelf-drag-action"]')
      ).toHaveTextContent('Move to "Folder B"')
      expect(cardA).toHaveClass("opacity-35")
      expect(bookOneCard).toHaveClass("opacity-35")
      expect(cardB).toHaveAttribute("data-drop-active", "true")

      fireEvent.pointerUp(window, {
        pointerId: 10,
        clientX: 60,
        clientY: 60,
      })
    } finally {
      restoreHit()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Folder A" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Book One" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Book Two" })
      ).not.toBeInTheDocument()
    })

    // Each item moved individually (not merged into a single batch transaction)
    expect(
      tauriTestHost.invokeCalls("group_move").map((call) => call.args)
    ).toEqual([{ commandId: expect.any(String), id: "g-a", parentId: "g-b" }])
    expect(
      tauriTestHost
        .invokeCalls("books_move_to_group")
        .map((call) => call.args)
    ).toEqual([
      { commandId: expect.any(String), bookIds: ["b1"], groupId: "g-b" },
      { commandId: expect.any(String), bookIds: ["b2"], groupId: "g-b" },
    ])
    expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

    // Enter Folder B and verify all 3 items are inside
    await user.click(screen.getByRole("heading", { name: "Folder B" }))
    expect(
      await screen.findByRole("heading", { name: "Folder A" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Book One" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Book Two" })
    ).toBeInTheDocument()
  })

  it("moves mixed items one by one so partial conflicts leave only failing items in place and selected", async () => {
    const folderA = makeGroupTreeNode({ id: "g-a", name: "Folder A" })
    const folderB = makeGroupTreeNode({ id: "g-b", name: "Folder B" })
    const existingInB = makeBook({
      id: "b-existing",
      title: "Conflict Book",
      group_id: "g-b",
    })
    const conflicting = makeBook({
      id: "b-conflict",
      title: "Conflict Book",
      group_id: null,
    })
    const safeBook = makeBook({
      id: "b-safe",
      title: "Safe Book",
      group_id: null,
    })

    const library = new FakeLibrary()
      .seedGroups([folderA, folderB])
      .seedBooks([existingInB, conflicting, safeBook])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />, {
      withRuntime: true,
      withErrorAlerts: true,
    })

    const cardA = (
      await screen.findByRole("heading", { name: "Folder A" })
    ).closest("li")!
    const cardB = screen
      .getByRole("heading", { name: "Folder B" })
      .closest("li")!

    // Select Folder A + Conflict Book + Safe Book
    await user.click(
      screen.getByRole("button", { name: 'Select group "Folder A"' })
    )
    await user.click(
      screen.getByRole("button", { name: 'Select "Conflict Book"' })
    )
    await user.click(screen.getByRole("button", { name: 'Select "Safe Book"' }))

    const restoreHit = stubElementFromPoint(() => cardB)
    try {
      fireEvent.pointerDown(cardA, {
        button: 0,
        pointerId: 11,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 11,
        clientX: 60,
        clientY: 60,
      })
      fireEvent.pointerUp(window, {
        pointerId: 11,
        clientX: 60,
        clientY: 60,
      })
    } finally {
      restoreHit()
    }

    // Non-conflicting items succeed while conflicting book stays selected and reports error
    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Folder A" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Safe Book" })
      ).not.toBeInTheDocument()
    })

    expect(
      screen.getByRole("heading", { name: "Conflict Book" })
    ).toBeInTheDocument()
    expect(
      await screen.findByText("A book with this title already exists.")
    ).toBeInTheDocument()
    const toolbar = screen.getByRole("toolbar", { name: "Selection actions" })
    expect(within(toolbar).getByText("1 selected")).toBeInTheDocument()
    expect(library.getBooks().find((b) => b.id === "b-safe")?.group_id).toBe(
      "g-b"
    )
    expect(library.getBooks().find((b) => b.id === "b-conflict")?.group_id).toBeNull()
    expect(library.getGroups().find((g) => g.id === "g-a")?.parent_id).toBe("g-b")
  })

  it("shows invalid drop feedback when dragging a group onto itself or its descendant", async () => {
    const folderA = makeGroupTreeNode({ id: "g-a", name: "Folder A" })
    const b1 = makeBook({ id: "b1", title: "Book One" })
    const library = new FakeLibrary().seedGroups([folderA]).seedBooks([b1])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfGroupHarness />)
    const cardA = (
      await screen.findByRole("heading", { name: "Folder A" })
    ).closest("li")!
    const bookOneCard = screen
      .getByRole("heading", { name: "Book One" })
      .closest("li")!

    await user.click(
      screen.getByRole("button", { name: 'Select group "Folder A"' })
    )
    await user.click(screen.getByRole("button", { name: 'Select "Book One"' }))

    const restoreHit = stubElementFromPoint(() => cardA)
    try {
      fireEvent.pointerDown(bookOneCard, {
        button: 0,
        pointerId: 12,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 12,
        clientX: 40,
        clientY: 40,
      })

      expect(cardA).toHaveAttribute("data-drop-invalid", "true")
      expect(cardA).not.toHaveAttribute("data-drop-active")
      expect(document.documentElement.dataset["bookshelfDragging"]).toBe(
        "invalid"
      )
      const overlay = document.querySelector<HTMLElement>(
        '[data-slot="bookshelf-drag-overlay"]'
      )!
      expect(overlay).toHaveAttribute(
        "data-drop-hover-status",
        "self_or_descendant"
      )
      expect(
        overlay.querySelector('[data-slot="bookshelf-drag-action"]')
      ).toHaveTextContent("Cannot move into itself")

      fireEvent.pointerUp(window, {
        pointerId: 12,
        clientX: 40,
        clientY: 40,
      })
    } finally {
      restoreHit()
    }

    expect(tauriTestHost.invokeCalls("group_move")).toHaveLength(0)
    expect(tauriTestHost.invokeCalls("books_move_to_group")).toHaveLength(0)
    expect(document.documentElement.dataset["bookshelfDragging"]).toBeUndefined()
  })

  it("reveals header breadcrumbs during multi-select drag in DesktopApp and allows dropping onto sidebar Bookshelf root", async () => {
    const sub = makeGroupTreeNode({ id: "g-sub", name: "Subgroup" })
    const parent = makeGroupTreeNode({
      id: "g-parent",
      name: "Parent",
      children: [sub],
    })
    const b1 = makeBook({
      id: "b1",
      title: "Nested Book",
      group_id: "g-parent",
    })
    const library = new FakeLibrary().seedGroups([parent]).seedBooks([b1])
    const { user } = renderDesktopApp({ library })

    await user.click(await screen.findByRole("heading", { name: "Parent" }))
    expect(
      await screen.findByRole("heading", { name: "Subgroup" })
    ).toBeInTheDocument()

    // Select both Subgroup and Nested Book inside Parent -> selection bar replaces header breadcrumbs
    await user.click(
      screen.getByRole("button", { name: 'Select group "Subgroup"' })
    )
    await user.click(
      screen.getByRole("button", { name: 'Select "Nested Book"' })
    )
    expect(
      screen.getByRole("toolbar", { name: "Selection actions" })
    ).toBeInTheDocument()

    const nestedBookCard = screen
      .getByRole("heading", { name: "Nested Book" })
      .closest("li")!
    const sidebarBookshelfBtn = within(
      document.querySelector('[data-slot="sidebar"]')!
    ).getByRole("button", { name: "Bookshelf" })
    expect(sidebarBookshelfBtn).toHaveAttribute("data-drop-group-target", "true")

    let hitMode: "breadcrumb" | "sidebar" = "breadcrumb"
    const restoreHit = stubElementFromPoint(() => {
      if (hitMode === "sidebar") return sidebarBookshelfBtn
      return within(
        screen.getByRole("navigation", { name: "Group path" })
      ).getByRole("button", { name: "Bookshelf" })
    })

    try {
      fireEvent.pointerDown(nestedBookCard, {
        button: 0,
        pointerId: 13,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 13,
        clientX: 30,
        clientY: 10,
      })

      // Selection bar hides during active subgroup drag so header breadcrumbs appear
      expect(
        screen.queryByRole("toolbar", { name: "Selection actions" })
      ).not.toBeInTheDocument()
      const rootBreadcrumb = within(
        screen.getByRole("navigation", { name: "Group path" })
      ).getByRole("button", { name: "Bookshelf" })
      expect(rootBreadcrumb).toHaveAttribute("data-drop-active", "true")

      // Move pointer over sidebar Bookshelf button and drop
      hitMode = "sidebar"
      fireEvent.pointerMove(window, {
        pointerId: 13,
        clientX: 20,
        clientY: 120,
      })
      expect(sidebarBookshelfBtn).toHaveAttribute("data-drop-active", "true")
      fireEvent.pointerUp(window, {
        pointerId: 13,
        clientX: 20,
        clientY: 120,
      })
    } finally {
      restoreHit()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Subgroup" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Nested Book" })
      ).not.toBeInTheDocument()
    })
    expect(library.getGroups().find((g) => g.id === "g-sub")?.parent_id).toBeNull()
    expect(library.getBooks().find((b) => b.id === "b1")?.group_id).toBeNull()
  })

  it("triggers drop settling animations and prevents native image drag on covers", async () => {
    const folderA = makeGroupTreeNode({ id: "g-a", name: "Folder A" })
    const b1 = makeBook({ id: "b1", title: "Book One" })
    const library = new FakeLibrary().seedGroups([folderA]).seedBooks([b1])
    tauriTestHost.attachLibrary(library)

    renderWithProviders(<BookshelfGroupHarness />)

    const cardA = (
      await screen.findByRole("heading", { name: "Folder A" })
    ).closest("li")!
    const bookOneCard = screen
      .getByRole("heading", { name: "Book One" })
      .closest("li")!

    // Native HTML5 image/card drag is prevented so desktop WebView does not abort pointer drag
    const img = bookOneCard.querySelector("img")!
    expect(img).toHaveAttribute("draggable", "false")
    const dragStartEvent = new Event("dragstart", {
      bubbles: true,
      cancelable: true,
    })
    bookOneCard.dispatchEvent(dragStartEvent)
    expect(dragStartEvent.defaultPrevented).toBe(true)

    // Cancel transitions overlay to cancelling settling phase
    const restoreNoHit = stubElementFromPoint(() => null)
    try {
      fireEvent.pointerDown(bookOneCard, {
        button: 0,
        pointerId: 14,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 14,
        clientX: 40,
        clientY: 40,
      })
      fireEvent.keyDown(window, { key: "Escape" })
      const cancelOverlay = document.querySelector<HTMLElement>(
        '[data-slot="bookshelf-drag-overlay"]'
      )
      expect(cancelOverlay).toHaveAttribute("data-drag-phase", "cancelling")
    } finally {
      restoreNoHit()
    }

    // Valid drop sets data-drop-received on target and transitions overlay to dropping phase
    const restoreHitA = stubElementFromPoint(() => cardA)
    try {
      fireEvent.pointerDown(bookOneCard, {
        button: 0,
        pointerId: 15,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 15,
        clientX: 50,
        clientY: 50,
      })
      fireEvent.pointerUp(window, {
        pointerId: 15,
        clientX: 50,
        clientY: 50,
      })

      expect(cardA).toHaveAttribute("data-drop-received", "true")
      const dropOverlay = document.querySelector<HTMLElement>(
        '[data-slot="bookshelf-drag-overlay"]'
      )
      expect(dropOverlay).toHaveAttribute("data-drag-phase", "dropping")
    } finally {
      restoreHitA()
    }

    await waitFor(() => {
      expect(
        screen.queryByRole("heading", { name: "Book One" })
      ).not.toBeInTheDocument()
    })
  })

  it("completely disables drag-and-drop and drop targets on MobileApp", async () => {
    const folderA = makeGroupTreeNode({ id: "g-a", name: "Folder A" })
    const folderB = makeGroupTreeNode({ id: "g-b", name: "Folder B" })
    const b1 = makeBook({ id: "b1", title: "Mobile Book" })
    const library = new FakeLibrary()
      .seedGroups([folderA, folderB])
      .seedBooks([b1])

    // Even when platform() is left at default (not just android), MobileApp itself disables drag
    renderMobileApp({ library })

    const cardA = (
      await screen.findByRole("heading", { name: "Folder A" })
    ).closest("li")!
    const cardB = screen
      .getByRole("heading", { name: "Folder B" })
      .closest("li")!
    const bookCard = screen
      .getByRole("heading", { name: "Mobile Book" })
      .closest("li")!

    expect(
      document.querySelectorAll("[data-drop-group-target]")
    ).toHaveLength(0)

    const restoreHit = stubElementFromPoint(() => cardB)
    try {
      fireEvent.pointerDown(bookCard, {
        button: 0,
        pointerId: 16,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 16,
        clientX: 60,
        clientY: 60,
      })
      expect(
        document.querySelector('[data-slot="bookshelf-drag-overlay"]')
      ).toBeNull()
      fireEvent.pointerUp(window, {
        pointerId: 16,
        clientX: 60,
        clientY: 60,
      })

      fireEvent.pointerDown(cardA, {
        button: 0,
        pointerId: 17,
        pointerType: "mouse",
        clientX: 10,
        clientY: 10,
      })
      fireEvent.pointerMove(window, {
        pointerId: 17,
        clientX: 60,
        clientY: 60,
      })
      expect(
        document.querySelector('[data-slot="bookshelf-drag-overlay"]')
      ).toBeNull()
      fireEvent.pointerUp(window, {
        pointerId: 17,
        clientX: 60,
        clientY: 60,
      })
    } finally {
      restoreHit()
    }

    expect(tauriTestHost.invokeCalls("books_move_to_group")).toHaveLength(0)
    expect(tauriTestHost.invokeCalls("group_move")).toHaveLength(0)
  })

  it("blocks reserved prefix on group create and inline rename while separating entity groupId from commandId", async () => {
    const library = new FakeLibrary()
    tauriTestHost.attachLibrary(library)
    const { user } = renderWithProviders(<BookshelfGroupHarness />, { withRuntime: true })

    await screen.findByText("Bookshelf has no books yet.")
    await user.click(screen.getByRole("button", { name: "New group" }))
    const dialog = await screen.findByRole("dialog", { name: "New group" })
    const nameInput = within(dialog).getByRole("textbox", { name: "Group name" })
    const createBtn = within(dialog).getByRole("button", { name: "Create" })

    await user.type(nameInput, `${RESERVED_TEMP_NAME_PREFIX}draft`)
    expect(
      within(dialog).getByText(`Name cannot start with reserved prefix “${RESERVED_TEMP_NAME_PREFIX}”`)
    ).toBeInTheDocument()
    expect(createBtn).toBeDisabled()
    expect(tauriTestHost.invokeCalls("group_create")).toHaveLength(0)

    await user.clear(nameInput)
    await user.type(nameInput, "Archive Sync")
    expect(createBtn).toBeEnabled()
    await user.click(createBtn)
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())
    const heading = await screen.findByRole("heading", { name: "Archive Sync" })

    const createCalls = tauriTestHost.invokeCalls("group_create")
    expect(createCalls).toHaveLength(1)
    const args = createCalls[0]?.args as {
      readonly commandId?: string
      readonly id?: string
      readonly name?: string
      readonly parentId?: string | null
    }
    expect(args).toEqual({ commandId: expect.any(String), id: expect.any(String), name: "Archive Sync", parentId: null })
    expect(args.id).toBeTruthy()
    expect(args.commandId).toBeTruthy()
    expect(args.id).not.toBe(args.commandId)
    expect(library.getGroups().map((group) => group.id)).toEqual([args.id])
    expect(library.hasAppliedCommandId(args.commandId!)).toBe(true)

    await user.pointer({ keys: "[MouseRight]", target: heading })
    await user.click(await screen.findByRole("menuitem", { name: "Rename" }))
    const renameInput = screen.getByRole("textbox", { name: "Group name" })
    await user.clear(renameInput)
    await user.type(renameInput, `${RESERVED_TEMP_NAME_PREFIX}rename{Enter}`)
    expect(screen.getByRole("alert")).toHaveTextContent(
      `Name cannot start with reserved prefix “${RESERVED_TEMP_NAME_PREFIX}”`
    )
    expect(tauriTestHost.invokeCalls("group_rename")).toHaveLength(0)
  })

  it("merges split groups manually via MergeGroupsDialog and consolidates books and subgroups", async () => {
    const keepGroup = makeGroupTreeNode({ id: "11111111-keep-group", name: "Science", updated_at: "2026-01-16T10:00:00.000Z" })
    const splitSubgroup = makeGroupTreeNode({ id: "g-physics", name: "Physics" })
    const splitGroup = makeGroupTreeNode({
      id: "22222222-split-group",
      name: "Science",
      updated_at: "2026-01-15T10:00:00.000Z",
      children: [splitSubgroup],
    })
    const bookInKeep = makeBook({ id: "b-keep", title: "Astronomy", group_id: keepGroup.id })
    const bookInSplit = makeBook({ id: "b-split", title: "Quantum Mechanics", group_id: splitGroup.id })

    const library = new FakeLibrary().seedGroups([keepGroup, splitGroup]).seedBooks([bookInKeep, bookInSplit])
    tauriTestHost.attachLibrary(library)

    function SplitGroupMergeHarness({ sourceGroup, allGroups }: { sourceGroup: GroupTreeNode; allGroups: readonly GroupTreeNode[] }) {
      const [mergeOpen, setMergeOpen] = useState(false)
      return (
        <>
          <button type="button" onClick={() => setMergeOpen(true)}>Open split group merge</button>
          <BookshelfGroupHarness />
          <MergeGroupsDialog open={mergeOpen} onOpenChange={setMergeOpen} sourceGroups={[sourceGroup]} allGroups={allGroups} />
        </>
      )
    }

    const { user } = renderWithProviders(
      <SplitGroupMergeHarness sourceGroup={splitGroup} allGroups={[keepGroup, splitGroup]} />,
      { withRuntime: true }
    )
    expect(await screen.findAllByRole("heading", { name: "Science" })).toHaveLength(2)

    await user.click(screen.getByRole("button", { name: "Open split group merge" }))
    const mergeDialog = await screen.findByRole("dialog", { name: "Merge groups" })
    expect(within(mergeDialog).getAllByText("#11111111").length).toBeGreaterThan(0)
    expect(within(mergeDialog).getAllByText("#22222222").length).toBeGreaterThan(0)
    expect(within(mergeDialog).getAllByRole("button", { name: "Physics" })[0]).toBeDisabled()

    const confirmBtn = within(mergeDialog).getByRole("button", { name: "Merge into “Science”" })
    expect(confirmBtn).toBeEnabled()
    await user.click(confirmBtn)
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument())

    const mergeCalls = tauriTestHost.invokeCalls("merge_groups")
    expect(mergeCalls).toHaveLength(1)
    const mergePayload = (
      mergeCalls[0]?.args as { readonly input?: { readonly commandId?: string; readonly sourceGroupId?: string; readonly targetGroupId?: string } }
    ).input
    expect(mergePayload).toEqual({ commandId: expect.any(String), sourceGroupId: splitGroup.id, targetGroupId: keepGroup.id })
    expect(mergePayload?.commandId).toBeTruthy()
    expect(library.hasAppliedCommandId(mergePayload!.commandId!)).toBe(true)

    await waitFor(() => expect(screen.getAllByRole("heading", { name: "Science" })).toHaveLength(1))
    expect(library.getGroups().find((group) => group.id === splitGroup.id)).toBeUndefined()
    expect(library.getGroups().find((group) => group.id === splitSubgroup.id)?.parent_id).toBe(keepGroup.id)
    expect(library.getBooks().find((book) => book.id === bookInSplit.id)?.group_id).toBe(keepGroup.id)

    await user.click(screen.getByRole("heading", { name: "Science" }))
    expect(await screen.findByRole("heading", { name: "Physics" })).toBeInTheDocument()
    expect(screen.getByRole("heading", { name: "Astronomy" })).toBeInTheDocument()
    expect(screen.getByRole("heading", { name: "Quantum Mechanics" })).toBeInTheDocument()
  })
})
