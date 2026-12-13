import { useState } from "react"
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { BookPropertiesDialog } from "@shiro/ui-shared/features/books/book-properties-dialog"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { MAX_BOOK_AUTHORS } from "@shiro/ui-shared/lib/book-metadata"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  formatBookDateTime,
  formatBookPublishedDate,
} from "@shiro/ui-shared/lib/format"
import type { DirtyBookMetadataPatch } from "@shiro/ui-shared/lib/types"
import {
  makeBook,
  makeBookMetadata,
  makeBookTag,
  makeTagNode,
  readyLocalState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { triggerTouchLongPress } from "../support/media"
import { tauriTestHost } from "../support/mock-tauri"
import { renderMobileApp, renderWithProviders } from "../support/render"

function BookshelfHarness() {
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [search, setSearch] = useState("")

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

describe("BookPropertiesDialog integration", () => {
  it("opens from desktop right-click menu, displays application fields in view mode, and edits or clears changed fields", async () => {
    const book = makeBook({
      id: "b-epub",
      title: "Twelve Kingdoms",
      book_type: "EPUB",
      page_count: 0,
      created_at: "2026-11-23T08:00:00.000Z",
      updated_at: "2026-11-27T08:00:00.000Z",
    })
    const pdfBook = makeBook({
      id: "b-pdf",
      title: "Sample PDF",
      book_type: "PDF",
      page_count: 320,
      created_at: "2026-11-20T08:00:00.000Z",
      updated_at: "2026-11-21T08:00:00.000Z",
    })
    const epubMeta = makeBookMetadata({
      book_id: book.id,
      subtitle: "Shadow of the Moon",
      authors: ["Fuyumi Ono", "Akihiro Yamada"],
      publisher: "Kodansha",
      published_date: "2021-09-27",
      language: "zh-TW",
      description: "Classic fantasy epic",
      identifier: null,
      book_type: "EPUB",
      file_size: 10_905_190,
      created_at: book.created_at,
      updated_at: book.updated_at,
    })
    const pdfMeta = makeBookMetadata({
      book_id: pdfBook.id,
      book_type: "PDF",
      file_size: 2_097_152,
      created_at: pdfBook.created_at,
      updated_at: pdfBook.updated_at,
    })

    const library = new FakeLibrary()
      .seedBooks([book, pdfBook])
      .seedMetadata([epubMeta, pdfMeta])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />)

    const heading = await screen.findByRole("heading", {
      name: "Twelve Kingdoms",
    })
    const card = heading.closest("li")!
    fireEvent.contextMenu(card)

    const propertiesItem = await screen.findByRole("menuitem", {
      name: "Properties",
    })
    await user.click(propertiesItem)

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    const header = dialog.querySelector("header")!
    expect(within(header).getByText("Book Details")).toBeInTheDocument()
    const editButton = within(header).getByRole("button", { name: "Edit" })
    expect(editButton).toBeEnabled()

    // Cover hero displays Title -> Subtitle -> Author in exact order and omits "Book title" label.
    expect(within(dialog).queryByText("Book title")).not.toBeInTheDocument()
    const dl = dialog.querySelector("dl")!
    const heroColumn = dl.previousElementSibling!.lastElementChild as HTMLElement
    const heroTexts = Array.from(heroColumn.querySelectorAll("p")).map(
      (node) => node.textContent
    )
    expect(heroTexts).toEqual([
      "Twelve Kingdoms",
      "Shadow of the Moon",
      "Fuyumi Ono, Akihiro Yamada",
    ])

    // Property list starts with Description and does not duplicate Subtitle or Author below the hero.
    const dtLabels = Array.from(dl.querySelectorAll("dt")).map(
      (node) => node.textContent
    )
    expect(dtLabels).toEqual([
      "Description",
      "Language",
      "Publisher",
      "Identifier",
      "Format",
      "File size",
      "Published date",
      "Date added",
      "Date updated",
      "Group",
    ])
    expect(within(dl).queryByText("Subtitle")).not.toBeInTheDocument()
    expect(within(dl).queryByText("Author")).not.toBeInTheDocument()

    const publisherTerm = within(dl).getByText("Publisher")
    expect(publisherTerm.tagName).toBe("DT")
    expect(publisherTerm.nextElementSibling?.tagName).toBe("DD")
    expect(publisherTerm.nextElementSibling).toHaveTextContent("Kodansha")

    expect(
      within(dl).getByText("Published date").nextElementSibling
    ).toHaveTextContent(formatBookPublishedDate("2021-09-27", "en")!)
    // Server "zh-TW" is fuzzy-matched and translated to its display label.
    expect(within(dl).getByText("繁體中文")).toBeInTheDocument()
    expect(within(dl).queryByText("zh-TW")).not.toBeInTheDocument()
    expect(within(dl).getByText("Classic fantasy epic")).toBeInTheDocument()
    expect(within(dl).getByText("Unknown")).toBeInTheDocument()
    expect(within(dl).getByText("EPUB")).toBeInTheDocument()
    expect(within(dl).getByText("10.4 MB")).toBeInTheDocument()
    expect(
      within(dl).getByText("Date added").nextElementSibling
    ).toHaveTextContent(formatBookDateTime(book.created_at, "en"))
    expect(
      within(dl).getByText("Date updated").nextElementSibling
    ).toHaveTextContent(formatBookDateTime(book.updated_at, "en"))
    expect(within(dl).queryByText("Pages")).not.toBeInTheDocument()
    expect(within(dialog).queryByText("Series")).not.toBeInTheDocument()
    expect(
      within(dialog).queryByRole("button", { name: "Delete" })
    ).not.toBeInTheDocument()
    expect(
      within(dialog).queryByRole("button", { name: "Search" })
    ).not.toBeInTheDocument()
    // No tags bound -> Tags section is completely hidden.
    expect(
      within(dialog).queryByRole("region", { name: "Tags" })
    ).not.toBeInTheDocument()

    // Switch to Edit mode: hides read-only fields, bolds all labels, Save starts disabled.
    await user.click(editButton)
    expect(
      await screen.findByRole("dialog", { name: "Edit Metadata" })
    ).toBeInTheDocument()
    expect(within(dialog).queryByText("Format")).not.toBeInTheDocument()
    expect(within(dialog).queryByText("File size")).not.toBeInTheDocument()
    expect(within(dialog).queryByText("Date added")).not.toBeInTheDocument()
    expect(within(dialog).queryByText("Date updated")).not.toBeInTheDocument()

    const saveButton = within(dialog).getByRole("button", { name: "Save" })
    expect(saveButton).toBeDisabled()

    const titleInput = within(dialog).getByLabelText(/Book title/)
    const subtitleInput = within(dialog).getByLabelText("Subtitle")
    const author1Input = within(dialog).getByLabelText("Author 1")
    const author2Input = within(dialog).getByLabelText("Author 2")
    const publisherInput = within(dialog).getByLabelText("Publisher")
    const publishedDateInput = within(dialog).getByLabelText("Published date")
    const datePickerInput = within(dialog).getByLabelText("Pick date")
    const languageSelect = within(dialog).getByLabelText("Language")
    const identifierInput = within(dialog).getByLabelText("Identifier")
    const descriptionInput = within(dialog).getByLabelText("Description")

    for (const control of [
      titleInput,
      subtitleInput,
      publisherInput,
      publishedDateInput,
      languageSelect,
      identifierInput,
      descriptionInput,
    ]) {
      const label = dialog.querySelector(`label[for="${control.id}"]`)
      expect(label).not.toBeNull()
    }
    expect(author1Input).toHaveValue("Fuyumi Ono")
    expect(author2Input).toHaveValue("Akihiro Yamada")

    // Subtitle stays in the cover-row right column directly below Book title, while Author sits below the cover row.
    const editForm = dialog.querySelector("form")!
    const editHeroRow = editForm.firstElementChild as HTMLElement
    expect(within(editHeroRow).getByLabelText(/Book title/)).toBe(titleInput)
    expect(within(editHeroRow).getByLabelText("Subtitle")).toBe(subtitleInput)
    expect(within(editHeroRow).queryByLabelText("Author 1")).not.toBeInTheDocument()
    expect(titleInput.closest("div")?.nextElementSibling).toContainElement(subtitleInput)
    expect(
      Array.from(editForm.children)
        .slice(2)
        .map((field) => field.querySelector("label")?.textContent)
    ).toEqual([
      "Description",
      "Language",
      "Publisher",
      "Identifier",
      "Published date",
    ])

    // Adding an empty author row does not dirty the form.
    await user.click(within(dialog).getByRole("button", { name: "Add author" }))
    const author3Input = within(dialog).getByLabelText("Author 3")
    expect(author3Input).toHaveFocus()
    expect(saveButton).toBeDisabled()
    await user.click(within(dialog).getByRole("button", { name: "Remove author 3" }))
    expect(within(dialog).queryByLabelText("Author 3")).not.toBeInTheDocument()

    // Published date supports manual text input + auxiliary date picker; Language uses select matched to zh-Hant.
    expect(publishedDateInput).not.toHaveAttribute("type", "date")
    expect(publishedDateInput).toHaveValue("2021-09-27")
    expect(datePickerInput).toHaveAttribute("type", "date")
    expect(datePickerInput).toHaveValue("2021-09-27")
    expect(languageSelect.tagName).toBe("SELECT")
    expect(languageSelect).toHaveValue("zh-Hant")

    // Empty title disables Save.
    await user.clear(titleInput)
    expect(saveButton).toBeDisabled()

    await user.type(titleInput, "  Twelve Kingdoms Revised  ")
    await user.clear(subtitleInput)
    await user.type(subtitleInput, "  Sea of Wind  ")
    await user.click(within(dialog).getByRole("button", { name: "Remove author 2" }))
    await user.click(within(dialog).getByRole("button", { name: "Add author" }))
    await user.type(within(dialog).getByLabelText("Author 2"), "  Fuyumi Ono ")
    await user.click(within(dialog).getByRole("button", { name: "Add author" }))
    await user.type(within(dialog).getByLabelText("Author 3"), "  Natsumi  ")
    await user.clear(publisherInput)
    await user.type(publisherInput, "   ")
    // Pick a date via the auxiliary native date picker.
    fireEvent.change(datePickerInput, { target: { value: "2025-12-01" } })
    expect(publishedDateInput).toHaveValue("2025-12-01")
    await user.selectOptions(languageSelect, "ja")
    await user.type(identifierInput, " 9780306406157 ")
    expect(saveButton).toBeEnabled()

    tauriTestHost.clearInvokeCalls()
    await user.click(saveButton)

    // Returns to Book Details view after save completes.
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })

    // Title stays on its separate command; only dirty metadata fields are sent in patch.
    expect(tauriTestHost.invokeCalls("book_rename").map((c) => c.args)).toEqual(
      [{ commandId: expect.any(String), id: book.id, title: "Twelve Kingdoms Revised" }]
    )
    expect(tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          subtitle: "Sea of Wind",
          authors: ["Fuyumi Ono", "Natsumi"],
          publisher: null,
          published_date: "2025-12-01",
          language: "ja",
          identifier: "9780306406157",
        },
      },
    ])

    const updatedDl = dialog.querySelector("dl")!
    const updatedHero = updatedDl.previousElementSibling!
      .lastElementChild as HTMLElement
    expect(
      Array.from(updatedHero.querySelectorAll("p")).map((n) => n.textContent)
    ).toEqual([
      "Twelve Kingdoms Revised",
      "Sea of Wind",
      "Fuyumi Ono, Natsumi",
    ])
    expect(
      within(updatedDl).getByText("Published date").nextElementSibling
    ).toHaveTextContent(formatBookPublishedDate("2025-12-01", "en")!)
    expect(within(updatedDl).getByText("日本語")).toBeInTheDocument()
    expect(within(updatedDl).getByText("9780306406157")).toBeInTheDocument()

    // Edit again to clear subtitle, all authors, language & published date.
    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    await user.clear(within(dialog).getByLabelText("Subtitle"))
    await user.click(within(dialog).getByRole("button", { name: "Remove author 2" }))
    await user.click(within(dialog).getByRole("button", { name: "Remove author 1" }))
    await user.selectOptions(within(dialog).getByLabelText("Language"), "")
    await user.clear(within(dialog).getByLabelText("Published date"))
    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          subtitle: null,
          authors: [],
          published_date: null,
          language: null,
        },
      },
    ])

    // Close and verify PDF hides unset Subtitle/Author in cover hero without duplicating them in <dl>, and shows Pages when non-null.
    await user.click(within(dialog).getByRole("button", { name: "Close" }))
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })

    const pdfHeading = screen.getByRole("heading", { name: "Sample PDF" })
    fireEvent.contextMenu(pdfHeading.closest("li")!)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )
    const pdfDialog = await screen.findByRole("dialog", {
      name: "Book Details",
    })
    const pdfDl = pdfDialog.querySelector("dl")!
    const pdfHero = pdfDl.previousElementSibling!
      .lastElementChild as HTMLElement
    expect(
      Array.from(pdfHero.querySelectorAll("p")).map((n) => n.textContent)
    ).toEqual(["Sample PDF"])
    expect(
      Array.from(pdfDl.querySelectorAll("dt")).map((n) => n.textContent)
    ).toEqual([
      "Description",
      "Language",
      "Publisher",
      "Identifier",
      "Format",
      "File size",
      "Pages",
      "Published date",
      "Date added",
      "Date updated",
      "Group",
    ])
    expect(within(pdfDl).queryByText("Subtitle")).not.toBeInTheDocument()
    expect(within(pdfDl).queryByText("Author")).not.toBeInTheDocument()
    expect(within(pdfDl).getByText("Pages")).toBeInTheDocument()
    expect(within(pdfDl).getByText("320")).toBeInTheDocument()
  })

  it("displays created and updated timestamps with minutes and seconds using Chinese regional conventions", async () => {
    const createdAt = new Date(2026, 0, 2, 2, 11, 5).toISOString()
    const updatedAt = new Date(2026, 0, 3, 15, 4, 9).toISOString()
    const book = makeBook({
      id: "b-zh-time",
      title: "中文日期测试",
      created_at: createdAt,
      updated_at: updatedAt,
    })
    const meta = makeBookMetadata({
      book_id: book.id,
      published_date: "2021-09-27",
      created_at: createdAt,
      updated_at: updatedAt,
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />, {
      locale: "zh",
    })
    const card = (
      await screen.findByRole("heading", { name: "中文日期测试" })
    ).closest("li")!
    fireEvent.contextMenu(card)
    await user.click(await screen.findByRole("menuitem", { name: "属性" }))

    const dialog = await screen.findByRole("dialog", { name: "书籍详情" })
    const dl = dialog.querySelector("dl")!
    expect(
      within(dl).getByText("出版日期").nextElementSibling
    ).toHaveTextContent("2021年9月27日")
    expect(
      within(dl).getByText("添加日期").nextElementSibling
    ).toHaveTextContent("2026年1月2日 02:11:05")
    expect(
      within(dl).getByText("更新日期").nextElementSibling
    ).toHaveTextContent("2026年1月3日 15:04:09")
  })

  it("commits book_rename baseline and avoids re-invoking book_rename on retry after partial save failure", async () => {
    const book = makeBook({ id: "b-partial", title: "Original" })
    const meta = makeBookMetadata({
      book_id: book.id,
      publisher: null,
      identifier: null,
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])

    let failIdentifier = true
    const originalMetadataEdit = library.bookMetadataEdit
    library.bookMetadataEdit = async (id, patch, commandId) => {
      if (failIdentifier) {
        throw library.dispatchCommandError({
          code: 2015,
          key: "library.book.invalid_identifier",
          itemId: book.id,
        })
      }
      return originalMetadataEdit(id, patch, commandId)
    }
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />, {
      withRuntime: true,
      withErrorAlerts: true,
    })
    const card = (
      await screen.findByRole("heading", { name: "Original" })
    ).closest("li")!
    fireEvent.contextMenu(card)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    await user.click(within(dialog).getByRole("button", { name: "Edit" }))

    const titleInput = within(dialog).getByLabelText(/Book title/)
    await user.clear(titleInput)
    await user.type(titleInput, "Renamed Title")
    await user.type(within(dialog).getByLabelText("Subtitle"), "Part I")
    await user.click(within(dialog).getByRole("button", { name: "Add author" }))
    await user.type(within(dialog).getByLabelText("Author 1"), "Alice")
    await user.type(within(dialog).getByLabelText("Publisher"), "Shiro Press")
    await user.type(within(dialog).getByLabelText("Identifier"), "bad-id")

    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))

    await waitFor(() => {
      expect(tauriTestHost.invokeCalls("book_metadata_edit")).toHaveLength(1)
    })
    expect(tauriTestHost.invokeCalls("book_rename").map((c) => c.args)).toEqual(
      [{ commandId: expect.any(String), id: book.id, title: "Renamed Title" }]
    )
    expect(await screen.findByText("Invalid book identifier.")).toBeInTheDocument()
    expect(
      screen.getByRole("dialog", { name: "Edit Metadata" })
    ).toBeInTheDocument()
    expect(within(dialog).getByLabelText(/Book title/)).toHaveValue(
      "Renamed Title"
    )
    expect(within(dialog).getByLabelText("Subtitle")).toHaveValue("Part I")
    expect(within(dialog).getByLabelText("Author 1")).toHaveValue("Alice")
    expect(within(dialog).getByLabelText("Publisher")).toHaveValue(
      "Shiro Press"
    )
    expect(within(dialog).getByLabelText("Identifier")).toHaveValue("bad-id")

    // Fix identifier and retry: book_rename is NOT re-invoked because commitBaseline() updated title baseline!
    failIdentifier = false
    const idInput = within(dialog).getByLabelText("Identifier")
    await user.clear(idInput)
    await user.type(idInput, "9780306406157")

    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))

    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.invokeCalls("book_rename")).toHaveLength(0)
    expect(
      tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)
    ).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          subtitle: "Part I",
          authors: ["Alice"],
          publisher: "Shiro Press",
          identifier: "9780306406157",
        },
      },
    ])
    expect(within(dialog).getByText("Renamed Title")).toBeInTheDocument()
  })

  it("renders fullscreen on mobile from long-press menu and navigates back through edit -> details -> closed", async () => {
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

    const book = makeBook({ id: "b-mobile", title: "Mobile Book" })
    const meta = makeBookMetadata({
      book_id: book.id,
      publisher: "Mobile Press",
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])

    const { user } = renderMobileApp({
      bootstrap: readyLocalState(),
      library,
    })

    const heading = await screen.findByRole("heading", { name: "Mobile Book" })
    const card = heading.closest("li")!

    triggerTouchLongPress(card)

    await user.click(await screen.findByRole("button", { name: "Properties" }))

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    const header = dialog.querySelector("header")!
    const scrollBody = header.nextElementSibling!
    expect(header.className).toContain("env(safe-area-inset-top")
    expect(header.className).not.toContain("--shiro-safe-top")
    expect(scrollBody.className).toContain("env(safe-area-inset-bottom")
    expect(scrollBody.className).not.toContain("--shiro-safe-bottom")
    expect(within(dialog).getByRole("button", { name: "Back" })).toBeInTheDocument()
    expect(within(dialog).queryByRole("button", { name: "Close" })).not.toBeInTheDocument()
    expect(within(dialog).getByText("Mobile Press")).toBeInTheDocument()

    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    expect(
      await screen.findByRole("dialog", { name: "Edit Metadata" })
    ).toBeInTheDocument()

    // Android back inside edit mode returns to Book Details without closing dialog.
    act(() => {
      tauriTestHost.triggerAndroidBack()
    })
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.exitCalls).toEqual([])

    // Android back inside Book Details closes the screen without exiting the app.
    act(() => {
      tauriTestHost.triggerAndroidBack()
    })
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })
    expect(tauriTestHost.exitCalls).toEqual([])
  })

  it("supports manual partial dates and preserves unmatched server languages without false dirty state", async () => {
    const book = makeBook({ id: "b-partial-date", title: "Partial Meta Book" })
    const meta = makeBookMetadata({
      book_id: book.id,
      published_date: "2024-05",
      language: "tlh",
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />)
    const card = (
      await screen.findByRole("heading", { name: "Partial Meta Book" })
    ).closest("li")!
    fireEvent.contextMenu(card)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    expect(
      within(dialog).getByText(formatBookPublishedDate("2024-05", "en")!)
    ).toBeInTheDocument()
    expect(within(dialog).getByText("tlh")).toBeInTheDocument()

    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    const dateInput = within(dialog).getByLabelText("Published date")
    const pickerInput = within(dialog).getByLabelText("Pick date")
    expect(dateInput).toHaveValue("2024-05")
    expect(pickerInput).toHaveValue("")
    expect(within(dialog).getByLabelText("Language")).toHaveValue("tlh")
    expect(within(dialog).getByRole("button", { name: "Save" })).toBeDisabled()

    // Editing publisher sends only the dirty publisher field in patch and preserves partial dates and unmatched languages.
    await user.type(within(dialog).getByLabelText("Publisher"), "Press")
    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          publisher: "Press",
        },
      },
    ])
    expect(
      within(dialog).getByText(formatBookPublishedDate("2024-05", "en")!)
    ).toBeInTheDocument()
    expect(within(dialog).getByText("tlh")).toBeInTheDocument()

    // Re-enter edit and manually update partial date to another partial year, then clear by deleting text.
    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    const editDateInput = within(dialog).getByLabelText("Published date")
    await user.clear(editDateInput)
    await user.type(editDateInput, "2023")
    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          published_date: "2023",
        },
      },
    ])

    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    await user.clear(within(dialog).getByLabelText("Published date"))
    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => {
      expect(
        screen.getByRole("dialog", { name: "Book Details" })
      ).toBeInTheDocument()
    })
    expect(tauriTestHost.invokeCalls("book_metadata_edit").map((c) => c.args)).toEqual([
      {
        commandId: expect.any(String),
        id: book.id,
        patch: {
          published_date: null,
        },
      },
    ])
  })

  it("displays bound tags at the bottom of Book Details and jumps to tag search on click across desktop and mobile", async () => {
    const sciFi = makeTagNode({ id: "t-scifi", name: "SciFi", color: "#75a9cc" })
    const author = makeTagNode({
      id: "t-author",
      name: "Author",
      color: "#a4bd69",
      value_rule: { kind: "free_text" },
    })
    const dune = makeBook({ id: "b-dune", title: "Dune" })
    const tea = makeBook({ id: "b-tea", title: "The Book of Tea" })

    const desktopLib = new FakeLibrary()
      .seedBooks([dune, tea])
      .seedTags([sciFi, author])
      .seedBindings("b-dune", [
        makeBookTag("t-scifi"),
        makeBookTag("t-author", "Frank Herbert"),
      ])
    tauriTestHost.attachLibrary(desktopLib)

    const { user: desktopUser, unmount: unmountDesktop } = renderWithProviders(
      <BookshelfHarness />
    )
    const duneCard = (
      await screen.findByRole("heading", { name: "Dune" })
    ).closest("li")!
    fireEvent.contextMenu(duneCard)
    await desktopUser.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )

    const desktopDialog = await screen.findByRole("dialog", {
      name: "Book Details",
    })
    const tagsSection = await within(desktopDialog).findByRole("region", {
      name: "Tags",
    })
    const sciFiButton = within(tagsSection).getByRole("button", {
      name: /SciFi/,
    })
    const authorButton = within(tagsSection).getByRole("button", {
      name: /Author.*Frank Herbert/,
    })
    expect(sciFiButton).toBeInTheDocument()
    expect(authorButton).toBeInTheDocument()

    // Clicking a valued tag closes Book Details and filters the bookshelf via BookSearch.
    await desktopUser.click(authorButton)
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "Dune" })).toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "The Book of Tea" })
      ).not.toBeInTheDocument()
    })
    expect(
      screen.getAllByRole("button", {
        name: "Remove filter Author: Frank Herbert",
      }).length
    ).toBeGreaterThanOrEqual(1)

    unmountDesktop()

    // Mobile: tapping a tag in Book Details closes details, opens the mobile search bar, and filters books.
    tauriTestHost.reset()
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

    const mobileLib = new FakeLibrary()
      .seedBooks([dune, tea])
      .seedTags([sciFi, author])
      .seedBindings("b-dune", [makeBookTag("t-scifi")])

    const { user: mobileUser } = renderMobileApp({
      bootstrap: readyLocalState(),
      library: mobileLib,
    })

    const mobileCard = (
      await screen.findByRole("heading", { name: "Dune" })
    ).closest("li")!
    triggerTouchLongPress(mobileCard)

    await mobileUser.click(
      await screen.findByRole("button", { name: "Properties" })
    )
    const mobileDialog = await screen.findByRole("dialog", {
      name: "Book Details",
    })
    const mobileTagsSection = await within(mobileDialog).findByRole("region", {
      name: "Tags",
    })
    await mobileUser.click(
      within(mobileTagsSection).getByRole("button", { name: /SciFi/ })
    )

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })
    expect(
      await screen.findByRole("combobox", { name: "Search books" })
    ).toBeInTheDocument()
    await waitFor(() => {
      expect(
        screen.getAllByRole("button", { name: "Remove filter SciFi" }).length
      ).toBeGreaterThanOrEqual(1)
    })
    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "Dune" })).toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "The Book of Tea" })
      ).not.toBeInTheDocument()
    })
  })

  it("auto-closes dialog when book_detail pushes null on archive or missing book, and closes on already_archived save", async () => {
    const activeThenArchived = makeBook({
      id: "b-gone",
      title: "Vanished Book",
    })
    const archivedOnSave = makeBook({
      id: "b-archived",
      title: "Soon Archived",
    })
    const nonexistent = makeBook({
      id: "b-nonexistent",
      title: "Never Existed",
    })
    const library = new FakeLibrary().seedBooks([
      activeThenArchived,
      archivedOnSave,
    ])
    tauriTestHost.attachLibrary(library)

    // 1. Direct BookPropertiesDialog opened for a non-existent book receives BookDetail = null and auto-closes
    const onDirectOpenChange = vi.fn()
    const { unmount: unmountDirect } = renderWithProviders(
      <BookPropertiesDialog
        book={nonexistent}
        open
        onOpenChange={onDirectOpenChange}
      />
    )
    await waitFor(() => {
      expect(onDirectOpenChange).toHaveBeenCalledWith(false)
    })
    unmountDirect()

    // 2. Open Properties for an active book, then archive it in the background -> BookDetail = null auto-closes dialog!
    const { user } = renderWithProviders(<BookshelfHarness />)
    expect(
      await screen.findByRole("heading", { name: "Vanished Book" })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: "Soon Archived" })
    ).toBeInTheDocument()

    const goneCard = screen
      .getByRole("heading", { name: "Vanished Book" })
      .closest("li")!
    fireEvent.contextMenu(goneCard)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )
    expect(
      await screen.findByRole("dialog", { name: "Book Details" })
    ).toBeInTheDocument()

    await act(async () => {
      await library.booksArchive([activeThenArchived.id], createCommandId())
    })

    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Vanished Book" })
      ).not.toBeInTheDocument()
    })

    // 3. Open Soon Archived, enter edit mode, then simulate book_metadata_edit returning 2009 library.book.already_archived
    const archivedCard = screen
      .getByRole("heading", { name: "Soon Archived" })
      .closest("li")!
    fireEvent.contextMenu(archivedCard)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    const editBtn = await within(dialog).findByRole("button", { name: "Edit" })
    await waitFor(() => {
      expect(editBtn).toBeEnabled()
    })
    await user.click(editBtn)
    await user.type(within(dialog).getByLabelText("Publisher"), "Archive Press")

    library.bookMetadataEdit = async () => {
      await library.booksArchive([archivedOnSave.id], createCommandId())
      throw library.dispatchCommandError({
        code: 2009,
        key: "library.book.already_archived",
        itemId: archivedOnSave.id,
      })
    }

    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      expect(
        screen.queryByRole("heading", { name: "Soon Archived" })
      ).not.toBeInTheDocument()
    })
  })

  it("disables Edit while book_detail snapshot is pending and enables Edit once resolved", async () => {
    const book = makeBook({
      id: "b-pending-prop",
      title: "Pending Prop Book",
      file_hash: "deadbeef".repeat(8),
    })
    const meta = makeBookMetadata({
      book_id: book.id,
      publisher: "Sample Press",
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])
    tauriTestHost.attachLibrary(library)

    // Hold initial book_detail subscription in-flight briefly to verify loading skeleton & disabled Edit button
    let releaseDetailSubscribe!: () => void
    const baseHandlers = library.createTauriInvokeHandlers()
    tauriTestHost.onInvoke("library_subscribe", async (args) => {
      const region = args?.region as { kind?: string } | undefined
      if (region?.kind === "book_detail") {
        await new Promise<void>((resolve) => {
          releaseDetailSubscribe = resolve
        })
      }
      return baseHandlers.library_subscribe!(args)
    })

    renderWithProviders(
      <BookPropertiesDialog
        book={book}
        open
        onOpenChange={() => {}}
      />
    )

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    expect(within(dialog).getByRole("button", { name: "Edit" })).toBeDisabled()
    expect(dialog.querySelector("img")).not.toBeNull()

    await act(async () => {
      releaseDetailSubscribe()
    })

    expect(await within(dialog).findByText("Sample Press")).toBeInTheDocument()
    expect(within(dialog).getByRole("button", { name: "Edit" })).toBeEnabled()
  })

  it("returns from Edit Metadata to Book Details on first Escape and closes on second Escape, and enforces the 64-author limit", async () => {
    const authors63 = Array.from(
      { length: MAX_BOOK_AUTHORS - 1 },
      (_, index) => `Author ${index + 1}`
    )
    const book = makeBook({ id: "b-escape-authors", title: "Anthology" })
    const meta = makeBookMetadata({
      book_id: book.id,
      authors: authors63,
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />)
    const card = (
      await screen.findByRole("heading", { name: "Anthology" })
    ).closest("li")!
    fireEvent.contextMenu(card)
    await user.click(
      await screen.findByRole("menuitem", { name: "Properties" })
    )

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    expect(
      await screen.findByRole("dialog", { name: "Edit Metadata" })
    ).toBeInTheDocument()

    // 63 authors initially -> Add author is enabled; adding 64th disables Add author!
    const addAuthorBtn = within(dialog).getByRole("button", {
      name: "Add author",
    })
    expect(addAuthorBtn).toBeEnabled()
    await user.click(addAuthorBtn)
    expect(
      within(dialog).getByLabelText(`Author ${MAX_BOOK_AUTHORS}`)
    ).toBeInTheDocument()
    expect(addAuthorBtn).toBeDisabled()

    await user.click(
      within(dialog).getByRole("button", {
        name: `Remove author ${MAX_BOOK_AUTHORS}`,
      })
    )
    expect(addAuthorBtn).toBeEnabled()

    // Escape in edit mode returns to view mode without closing dialog
    await user.keyboard("{Escape}")
    expect(
      await screen.findByRole("dialog", { name: "Book Details" })
    ).toBeInTheDocument()

    // Second Escape in view mode closes dialog cleanly
    await user.keyboard("{Escape}")
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
    })
  })

  it("submits minimal DirtyBookMetadataPatch with commandId and displays top-level Book.page_count", async () => {
    const book = makeBook({ id: "b-dirty-patch", title: "Patch Target", book_type: "PDF", page_count: 256 })
    const meta = makeBookMetadata({
      book_id: book.id,
      subtitle: "Existing Subtitle",
      authors: ["Existing Author"],
      publisher: "Old Press",
      published_date: "2020-01-01",
      language: "en",
      description: "Untouched description",
      identifier: "9780306406157",
      book_type: "PDF",
    })
    const library = new FakeLibrary().seedBooks([book]).seedMetadata([meta])
    const receivedPatches: { readonly id: string; readonly patch: DirtyBookMetadataPatch; readonly commandId: string | undefined }[] = []
    const originalMetadataEdit = library.bookMetadataEdit
    library.bookMetadataEdit = async (id, patch, commandId) => {
      receivedPatches.push({ id, patch, commandId })
      return originalMetadataEdit(id, patch, commandId)
    }
    tauriTestHost.attachLibrary(library)

    const { user } = renderWithProviders(<BookshelfHarness />)
    const card = (await screen.findByRole("heading", { name: "Patch Target" })).closest("li")!
    fireEvent.contextMenu(card)
    await user.click(await screen.findByRole("menuitem", { name: "Properties" }))

    const dialog = await screen.findByRole("dialog", { name: "Book Details" })
    expect(within(dialog.querySelector("dl")!).getByText("Pages").nextElementSibling).toHaveTextContent("256")

    await user.click(within(dialog).getByRole("button", { name: "Edit" }))
    const publisherInput = within(dialog).getByLabelText("Publisher")
    await user.clear(publisherInput)
    await user.type(publisherInput, "New Press")
    tauriTestHost.clearInvokeCalls()
    await user.click(within(dialog).getByRole("button", { name: "Save" }))
    await waitFor(() => expect(screen.getByRole("dialog", { name: "Book Details" })).toBeInTheDocument())

    expect(tauriTestHost.invokeCalls("book_rename")).toHaveLength(0)
    expect(receivedPatches).toHaveLength(1)
    const delivered = receivedPatches[0]!
    expect(delivered.id).toBe(book.id)
    expect(delivered.patch).toEqual({ publisher: "New Press" })
    expect(Object.keys(delivered.patch)).toEqual(["publisher"])
    expect("authors" in delivered.patch).toBe(false)
    expect("subtitle" in delivered.patch).toBe(false)
    expect(delivered.commandId).toBeTruthy()
    expect(library.hasAppliedCommandId(delivered.commandId!)).toBe(true)

    const persisted = library.getBookMetadata(book.id)
    expect(persisted?.publisher).toBe("New Press")
    expect(persisted?.subtitle).toBe("Existing Subtitle")
    expect(persisted?.authors).toEqual(["Existing Author"])
    expect(persisted?.description).toBe("Untouched description")
  })
})
