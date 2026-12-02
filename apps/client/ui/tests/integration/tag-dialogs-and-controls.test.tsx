import { useState } from "react"
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import {
  BatchBookTagDialog,
  BookTagDialog,
} from "@shiro/ui-shared/features/tags/book-tag-dialog"
import { MoveTagDialog } from "@shiro/ui-shared/features/tags/move-tag-dialog"
import { RenameTagInput } from "@shiro/ui-shared/features/tags/tag-manage-controls"
import { TagManageDialog } from "@shiro/ui-shared/features/tags/tag-manage-dialog"
import { TagValueInput } from "@shiro/ui-shared/features/tags/tag-value-input"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { tagsQueryKey } from "@shiro/ui-shared/lib/query-keys"
import type { TagTreeNode } from "@shiro/ui-shared/lib/types"
import {
  makeBook,
  makeBookTag,
  makeTag,
  makeTagNode,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { setTouchDevice } from "../support/media"
import { tauriTestHost } from "../support/mock-tauri"
import { renderWithProviders } from "../support/render"

describe("Tag UI subsystem components and dialogs", () => {
  describe("TagValueInput", () => {
    it("renders select for language, date input for date, decimal inputMode for number, and tracks aria-invalid", async () => {
      const onChange = vi.fn()
      const langTag = makeTag({ value_type: "language" })
      const { user, rerender } = renderWithProviders(
        <TagValueInput
          tag={langTag}
          value=""
          disabled={false}
          onChange={onChange}
        />
      )

      const select = screen.getByLabelText("Tag value")
      expect(select.tagName).toBe("SELECT")
      expect(select).toHaveAttribute("aria-invalid", "true")
      expect(within(select).getAllByRole("option")).toHaveLength(186)

      await user.selectOptions(select, "ja")
      expect(onChange).toHaveBeenCalledWith("ja")

      rerender(
        <TagValueInput
          tag={langTag}
          value="ja"
          disabled={false}
          onChange={onChange}
        />
      )
      expect(screen.getByLabelText("Tag value")).toHaveAttribute(
        "aria-invalid",
        "false"
      )

      const dateTag = makeTag({ value_type: "date" })
      rerender(
        <TagValueInput
          tag={dateTag}
          value="2026-02-31"
          disabled={false}
          onChange={onChange}
        />
      )
      const dateInput = screen.getByLabelText("Tag value")
      expect(dateInput).toHaveAttribute("type", "date")
      expect(dateInput).toHaveAttribute("aria-invalid", "true")

      const numberTag = makeTag({ value_type: "number" })
      rerender(
        <TagValueInput
          tag={numberTag}
          value="42.5"
          disabled={false}
          onChange={onChange}
        />
      )
      const numberInput = screen.getByLabelText("Tag value")
      expect(numberInput).toHaveAttribute("type", "text")
      expect(numberInput).toHaveAttribute("inputmode", "decimal")
      expect(numberInput).toHaveAttribute("aria-invalid", "false")
    })
  })

  describe("RenameTagInput", () => {
    it("stages trimmed valid names on Enter/blur, warns and blocks invalid names on Enter, and cancels on Escape without bubbling", async () => {
      const onStage = vi.fn()
      const onDone = vi.fn()
      const parentKeyDown = vi.fn()

      const { user, unmount } = renderWithProviders(
        <div onKeyDown={parentKeyDown}>
          <RenameTagInput
            initialName="SciFi"
            disabled={false}
            onStage={onStage}
            onDone={onDone}
          />
        </div>
      )

      const input = screen.getByRole("textbox", { name: "Rename" })
      await user.clear(input)
      await user.type(input, "invalid name")
      expect(input).toHaveAttribute("aria-invalid", "true")

      await user.keyboard("{Enter}")
      expect(onStage).not.toHaveBeenCalled()
      expect(onDone).not.toHaveBeenCalled()
      expect(getErrorNotifications()).toHaveLength(1)
      expect(getErrorNotifications()[0]!.translation).toEqual({
        source: "local",
        key: "local.tag.name_format",
      })

      // Escape cancels without staging and stops propagation to parent Dialog
      parentKeyDown.mockClear()
      await user.keyboard("{Escape}")
      expect(onStage).not.toHaveBeenCalled()
      expect(onDone).toHaveBeenCalledTimes(1)
      expect(parentKeyDown).not.toHaveBeenCalled()

      unmount()

      // Valid Enter stages trimmed name; invalid blur silently exits
      const onStage2 = vi.fn()
      const onDone2 = vi.fn()
      const second = renderWithProviders(
        <RenameTagInput
          initialName="OldName"
          disabled={false}
          onStage={onStage2}
          onDone={onDone2}
        />
      )
      const input2 = screen.getByRole("textbox", { name: "Rename" })
      await second.user.clear(input2)
      await second.user.type(input2, "  New.Name  {Enter}")
      expect(onStage2).toHaveBeenCalledWith("New.Name")
      expect(onDone2).toHaveBeenCalledTimes(1)
      second.unmount()

      const onStage3 = vi.fn()
      const onDone3 = vi.fn()
      renderWithProviders(
        <RenameTagInput
          initialName="OldName"
          disabled={false}
          onStage={onStage3}
          onDone={onDone3}
        />
      )
      const input3 = screen.getByRole("textbox", { name: "Rename" })
      fireEvent.change(input3, { target: { value: "bad-dash" } })
      fireEvent.blur(input3)
      expect(onStage3).not.toHaveBeenCalled()
      expect(onDone3).toHaveBeenCalledTimes(1)
    })
  })

  describe("MoveTagDialog", () => {
    it("flattens allowed targets, disables current parent, excludes own subtree and deleted tags, and emits selection", async () => {
      const child = makeTagNode({
        id: "child",
        name: "Cyberpunk",
        parent_id: "fiction",
      })
      const subChild = makeTagNode({
        id: "sub",
        name: "Biopunk",
        parent_id: "child",
      })
      child.children = [subChild]
      const fiction = makeTagNode({
        id: "fiction",
        name: "Fiction",
        children: [child],
      })
      const history = makeTagNode({ id: "history", name: "History" })
      const doomed = makeTagNode({ id: "doomed", name: "Doomed" })

      const onSelect = vi.fn()
      const onClose = vi.fn()

      const { user } = renderWithProviders(
        <MoveTagDialog
          node={child}
          tree={[fiction, history, doomed]}
          excluded={new Set(["child", "sub", "doomed"])}
          labelFor={(tag) => tag.name}
          onSelect={onSelect}
          onClose={onClose}
        />
      )

      const dialog = await screen.findByRole("dialog", {
        name: "Move “Cyberpunk” to",
      })
      expect(
        within(dialog).queryByRole("button", { name: "Cyberpunk" })
      ).not.toBeInTheDocument()
      expect(
        within(dialog).queryByRole("button", { name: "Biopunk" })
      ).not.toBeInTheDocument()
      expect(
        within(dialog).queryByRole("button", { name: "Doomed" })
      ).not.toBeInTheDocument()

      expect(
        within(dialog).getByRole("button", { name: "Fiction" })
      ).toBeDisabled()
      const rootBtn = within(dialog).getByRole("button", {
        name: "Top level (no parent)",
      })
      const historyBtn = within(dialog).getByRole("button", { name: "History" })
      expect(rootBtn).toBeEnabled()
      expect(historyBtn).toBeEnabled()

      await user.click(historyBtn)
      expect(onSelect).toHaveBeenCalledWith("history")

      await user.click(rootBtn)
      expect(onSelect).toHaveBeenCalledWith(null)

      await user.click(within(dialog).getByRole("button", { name: "Cancel" }))
      expect(onClose).toHaveBeenCalledTimes(1)
    })
  })

  describe("BookTagDialog", () => {
    it("computes delta bind/unbind calls, blocks submit on invalid tag values, and rolls back failed optimistic recolors", async () => {
      const keepTag = makeTagNode({
        id: "t-keep",
        name: "Classic",
        color: "#75a9cc",
      })
      const removeTag = makeTagNode({
        id: "t-remove",
        name: "Unread",
        color: "#a4bd69",
      })
      const dateTag = makeTagNode({
        id: "t-date",
        name: "ReadDate",
        color: "#df9a74",
        value_type: "date",
      })
      const isbnTag = makeTagNode({
        id: "t-isbn",
        name: "ISBN",
        color: "#8495d1",
        value_type: "issn_isbn",
      })
      const book = makeBook({ id: "b-1", title: "Dune" })

      const library = new FakeLibrary()
        .seedBooks([book])
        .seedTags([keepTag, removeTag, dateTag, isbnTag])
        .seedBindings(book.id, [
          makeBookTag(keepTag.id),
          makeBookTag(removeTag.id),
          makeBookTag(isbnTag.id, "978-0-306-40615-7"),
        ])
      tauriTestHost.attachLibrary(library)

      const onOpenChange = vi.fn()
      const { user, queryClient } = renderWithProviders(
        <BookTagDialog book={book} open onOpenChange={onOpenChange} />
      )

      const dialog = await screen.findByRole("dialog", { name: "Tags" })
      await within(dialog).findByText("3 selected")

      // Optimistic color update + failure rollback on tag_recolor
      let rejectRecolor!: (error: Error) => void
      const originalRecolor = library.tagRecolor
      library.tagRecolor = () =>
        new Promise<void>((_, reject) => {
          rejectRecolor = reject
        })

      await user.click(
        within(dialog).getByRole("button", {
          name: "Change the color of Classic",
        })
      )
      await user.click(
        await screen.findByRole("button", { name: "Color #d98282" })
      )

      await waitFor(() => {
        const cached = queryClient.getQueryData<TagTreeNode[]>(tagsQueryKey)
        expect(cached?.find((t) => t.id === "t-keep")?.color).toBe("#d98282")
      })

      library.tagRecolor = originalRecolor
      await act(async () => {
        rejectRecolor(
          library.dispatchCommandError({
            code: 9002,
            key: "common.internal_server_error",
          })
        )
      })
      await waitFor(() => {
        const cached = queryClient.getQueryData<TagTreeNode[]>(tagsQueryKey)
        expect(cached?.find((t) => t.id === "t-keep")?.color).toBe("#75a9cc")
      })

      // Uncheck Unread -> queued for book_tag_unbind; Classic stays untouched
      await user.click(
        within(dialog).getByRole("checkbox", { name: "Select tag Unread" })
      )

      // Check ReadDate -> empty date value blocks Done button!
      await user.click(
        within(dialog).getByRole("checkbox", { name: "Select tag ReadDate" })
      )
      const doneBtn = within(dialog).getByRole("button", { name: "Done" })
      expect(doneBtn).toBeDisabled()

      const valueInputs = within(dialog).getAllByLabelText("Tag value")
      const dateInput = valueInputs.find(
        (el) => el.getAttribute("type") === "date"
      )!
      fireEvent.change(dateInput, { target: { value: "2025-02-29" } })
      expect(doneBtn).toBeDisabled()

      fireEvent.change(dateInput, { target: { value: "2024-02-29" } })
      expect(doneBtn).toBeEnabled()

      const isbnInput = valueInputs.find(
        (el) => el.getAttribute("type") === "text"
      )!
      await user.clear(isbnInput)
      await user.type(isbnInput, "0-8044-2957-X")
      expect(doneBtn).toBeEnabled()

      tauriTestHost.clearInvokeCalls()
      await user.click(doneBtn)

      await waitFor(() => {
        expect(onOpenChange).toHaveBeenCalledWith(false)
      })
      expect(
        tauriTestHost.invokeCalls("book_tag_unbind").map((c) => c.args)
      ).toEqual([{ bookId: "b-1", tagId: "t-remove" }])
      expect(
        tauriTestHost.invokeCalls("book_tag_bind").map((c) => c.args)
      ).toEqual([
        { bookId: "b-1", tagId: "t-isbn", value: "0-8044-2957-X" },
        { bookId: "b-1", tagId: "t-date", value: "2024-02-29" },
      ])
    })
  })

  describe("BatchBookTagDialog", () => {
    it("bounds concurrent book_tag_bind calls to 4 at a time and aborts remaining tasks on first error", async () => {
      const tagA = makeTagNode({ id: "t-a", name: "Featured" })
      const books = Array.from({ length: 7 }, (_, i) =>
        makeBook({ id: `b-${i + 1}`, title: `Book ${i + 1}` })
      )
      const library = new FakeLibrary().seedBooks(books).seedTags([tagA])

      let inFlight = 0
      let maxInFlight = 0
      const pendingResolvers: (() => void)[] = []
      const originalBind = library.bookTagBind
      library.bookTagBind = async (bookId, binding) => {
        inFlight += 1
        maxInFlight = Math.max(maxInFlight, inFlight)
        await new Promise<void>((resolve) => {
          pendingResolvers.push(resolve)
        })
        inFlight -= 1
        return originalBind(bookId, binding)
      }
      tauriTestHost.attachLibrary(library)

      const onOpenChange = vi.fn()
      const onSuccess = vi.fn()
      const { user, unmount } = renderWithProviders(
        <BatchBookTagDialog
          bookIds={books.map((b) => b.id)}
          open
          onOpenChange={onOpenChange}
          onSuccess={onSuccess}
        />
      )

      const dialog = await screen.findByRole("dialog", { name: "Tags" })
      await user.click(
        await within(dialog).findByRole("checkbox", {
          name: "Select tag Featured",
        })
      )
      await user.click(within(dialog).getByRole("button", { name: "Done" }))

      await waitFor(() => {
        expect(pendingResolvers).toHaveLength(4)
      })
      expect(maxInFlight).toBe(4)

      while (pendingResolvers.length > 0) {
        const batch = pendingResolvers.splice(0, pendingResolvers.length)
        await act(async () => {
          for (const resolve of batch) resolve()
          await Promise.resolve()
        })
      }

      await waitFor(() => {
        expect(onSuccess).toHaveBeenCalledTimes(1)
        expect(onOpenChange).toHaveBeenCalledWith(false)
      })
      expect(maxInFlight).toBe(4)
      expect(tauriTestHost.invokeCalls("book_tag_bind")).toHaveLength(7)

      unmount()

      const library2 = new FakeLibrary().seedBooks(books).seedTags([tagA])
      let callCount = 0
      library2.bookTagBind = async (bookId, binding) => {
        callCount += 1
        if (callCount === 2) {
          throw library2.dispatchCommandError({
            code: 2006,
            key: "library.book.not_found",
            itemId: bookId,
          })
        }
        await new Promise((resolve) => setTimeout(resolve, 15))
        return originalBind.call(library2, bookId, binding)
      }
      tauriTestHost.attachLibrary(library2)

      const onOpenChange2 = vi.fn()
      const onSuccess2 = vi.fn()
      const second = renderWithProviders(
        <BatchBookTagDialog
          bookIds={books.map((b) => b.id)}
          open
          onOpenChange={onOpenChange2}
          onSuccess={onSuccess2}
        />
      )

      const dialog2 = await screen.findByRole("dialog", { name: "Tags" })
      await second.user.click(
        await within(dialog2).findByRole("checkbox", {
          name: "Select tag Featured",
        })
      )
      await second.user.click(
        within(dialog2).getByRole("button", { name: "Done" })
      )

      await waitFor(() => {
        expect(
          within(dialog2).getByRole("button", { name: "Done" })
        ).not.toHaveAttribute("aria-busy", "true")
      })
      expect(callCount).toBeLessThanOrEqual(4)
      expect(onSuccess2).not.toHaveBeenCalled()
      expect(onOpenChange2).not.toHaveBeenCalled()
    })
  })

  describe("TagManageDialog", () => {
    it("stages create, rename, touch move, and PROMOTE vs CASCADE deletions before committing", async () => {
      setTouchDevice(true)
      const childKeep = makeTagNode({
        id: "t-child-keep",
        name: "SpaceOpera",
        parent_id: "t-promote-parent",
      })
      const promoteParent = makeTagNode({
        id: "t-promote-parent",
        name: "SciFi",
        children: [childKeep],
      })
      const childGone = makeTagNode({
        id: "t-child-gone",
        name: "DraftSub",
        parent_id: "t-cascade-parent",
      })
      const cascadeParent = makeTagNode({
        id: "t-cascade-parent",
        name: "Obsolete",
        children: [childGone],
      })
      const movable = makeTagNode({ id: "t-movable", name: "Award" })

      const library = new FakeLibrary().seedTags([
        promoteParent,
        cascadeParent,
        movable,
      ])
      tauriTestHost.attachLibrary(library)

      const onOpenChange = vi.fn()
      const { user } = renderWithProviders(
        <TagManageDialog open onOpenChange={onOpenChange} />
      )

      const dialog = await screen.findByRole("dialog", { name: "Manage tags" })
      await within(dialog).findByText("SpaceOpera")

      // 1) Stage creating a new root tag "Literature"
      await user.click(
        within(dialog).getByRole("button", { name: "Define tag" })
      )
      const createDialog = await screen.findByRole("dialog", {
        name: "Define tag",
      })
      await user.type(within(createDialog).getByLabelText("Name"), "Literature")
      await user.click(
        within(createDialog).getByRole("button", { name: "Create" })
      )
      expect(await within(dialog).findByText("Literature")).toBeInTheDocument()

      // 2) Stage renaming "Award" -> "Prize"
      const awardRow = within(dialog)
        .getByText("Award")
        .closest<HTMLElement>('[data-tag-id="t-movable"]')!
      await user.click(within(awardRow).getByRole("button", { name: "Rename" }))
      const renameInput = within(awardRow).getByRole("textbox", {
        name: "Rename",
      })
      await user.clear(renameInput)
      await user.type(renameInput, "Prize{Enter}")
      expect(within(dialog).getByText("Prize")).toBeInTheDocument()

      // 3) Stage moving "Prize" under newly staged "Literature" via MoveTagDialog
      const prizeRow = within(dialog)
        .getByText("Prize")
        .closest<HTMLElement>('[data-tag-id="t-movable"]')!
      await user.click(
        within(prizeRow).getByRole("button", { name: "Move to…" })
      )
      const moveDialog = await screen.findByRole("dialog", {
        name: "Move “Prize” to",
      })
      await user.click(
        within(moveDialog).getByRole("button", { name: "Literature" })
      )

      // 4) Stage deleting "SciFi" with default PROMOTE strategy -> keeps "SpaceOpera" active
      const sciFiRow = within(dialog)
        .getByText("SciFi")
        .closest<HTMLElement>('[data-tag-id="t-promote-parent"]')!
      await user.click(
        within(sciFiRow).getByRole("button", { name: "Undefine" })
      )
      const promoteDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(promoteDialog).getByRole("button", { name: "Undefine" })
      )

      // Test Undo pending delete then re-stage PROMOTE
      await user.click(
        within(sciFiRow).getByRole("button", { name: "Undo pending deletion" })
      )
      await user.click(
        within(sciFiRow).getByRole("button", { name: "Undefine" })
      )
      const promoteDialog2 = await screen.findByRole("alertdialog")
      await user.click(
        within(promoteDialog2).getByRole("button", { name: "Undefine" })
      )

      // 5) Stage deleting "Obsolete" with CASCADE strategy -> covers "DraftSub" too
      const obsoleteRow = within(dialog)
        .getByText("Obsolete")
        .closest<HTMLElement>('[data-tag-id="t-cascade-parent"]')!
      await user.click(
        within(obsoleteRow).getByRole("button", { name: "Undefine" })
      )
      const cascadeDialog = await screen.findByRole("alertdialog")
      await user.click(
        within(cascadeDialog).getByRole("radio", {
          name: /Undefine with its child tags/,
        })
      )
      await user.click(
        within(cascadeDialog).getByRole("button", { name: "Undefine" })
      )

      expect(tauriTestHost.invokeCalls("tag_define")).toHaveLength(0)
      expect(tauriTestHost.invokeCalls("tag_undefine")).toHaveLength(0)

      await user.click(within(dialog).getByRole("button", { name: "Done" }))

      await waitFor(() => {
        expect(onOpenChange).toHaveBeenCalledWith(false)
      })

      const remainingTags = library.getTags()
      const literature = remainingTags.find((t) => t.name === "Literature")
      expect(literature).toBeDefined()
      expect(remainingTags.find((t) => t.id === "t-movable")).toMatchObject({
        name: "Prize",
        parent_id: literature!.id,
      })
      expect(
        remainingTags.find((t) => t.id === "t-promote-parent")
      ).toBeUndefined()
      expect(remainingTags.find((t) => t.id === "t-child-keep")).toMatchObject({
        parent_id: null,
      })
      expect(
        remainingTags.find((t) => t.id === "t-cascade-parent")
      ).toBeUndefined()
      expect(remainingTags.find((t) => t.id === "t-child-gone")).toBeUndefined()
    })

    it("aligns staged state after partial commit failure so retrying commits only remaining changes", async () => {
      setTouchDevice(true)
      const existing = makeTagNode({ id: "t-move-me", name: "Essays" })
      const library = new FakeLibrary().seedTags([existing])

      let failMoveOnce = true
      const originalMove = library.tagMove
      library.tagMove = async (id, parentId) => {
        if (failMoveOnce) {
          failMoveOnce = false
          throw library.dispatchCommandError({
            code: 9002,
            key: "common.internal_server_error",
            itemId: id,
          })
        }
        return originalMove(id, parentId)
      }
      tauriTestHost.attachLibrary(library)

      const onOpenChange = vi.fn()
      function Harness() {
        const [open, setOpen] = useState(true)
        return (
          <TagManageDialog
            open={open}
            onOpenChange={(next) => {
              setOpen(next)
              onOpenChange(next)
            }}
          />
        )
      }

      const { user } = renderWithProviders(<Harness />)
      const dialog = await screen.findByRole("dialog", { name: "Manage tags" })
      await within(dialog).findByText("Essays")

      await user.click(
        within(dialog).getByRole("button", { name: "Define tag" })
      )
      const createDialog = await screen.findByRole("dialog", {
        name: "Define tag",
      })
      await user.type(within(createDialog).getByLabelText("Name"), "NonFiction")
      await user.click(
        within(createDialog).getByRole("button", { name: "Create" })
      )

      const essaysRow = within(dialog)
        .getByText("Essays")
        .closest<HTMLElement>('[data-tag-id="t-move-me"]')!
      await user.click(
        within(essaysRow).getByRole("button", { name: "Move to…" })
      )
      const moveDialog = await screen.findByRole("dialog", {
        name: "Move “Essays” to",
      })
      await user.click(
        within(moveDialog).getByRole("button", { name: "NonFiction" })
      )
      expect(within(dialog).getByText("2 pending changes")).toBeInTheDocument()

      tauriTestHost.clearInvokeCalls()
      await user.click(within(dialog).getByRole("button", { name: "Done" }))

      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("tag_move")).toHaveLength(1)
      })
      expect(tauriTestHost.invokeCalls("tag_define")).toHaveLength(1)
      expect(onOpenChange).not.toHaveBeenCalled()

      expect(
        await within(dialog).findByText("1 pending change")
      ).toBeInTheDocument()

      tauriTestHost.clearInvokeCalls()
      await user.click(within(dialog).getByRole("button", { name: "Done" }))

      await waitFor(() => {
        expect(onOpenChange).toHaveBeenCalledWith(false)
      })
      expect(tauriTestHost.invokeCalls("tag_define")).toHaveLength(0)
      expect(tauriTestHost.invokeCalls("tag_move")).toHaveLength(1)

      const createdNonFiction = library
        .getTags()
        .find((t) => t.name === "NonFiction")!
      expect(
        library.getTags().find((t) => t.id === "t-move-me")?.parent_id
      ).toBe(createdNonFiction.id)
    })
  })
})
