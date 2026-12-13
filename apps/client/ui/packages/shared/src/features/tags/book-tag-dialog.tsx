import { useEffect, useMemo, useRef, useState, type ReactNode } from "react"
import { LoaderCircle, Settings2 } from "lucide-react"
import { TagColorName } from "@shiro/ui-shared/features/tags/tag-color-picker"
import { library } from "@shiro/ui-shared/api/library"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Checkbox } from "@shiro/ui-shared/components/ui/checkbox"
import { Dialog, DialogClose, DialogContent } from "@shiro/ui-shared/components/ui/dialog"
import {
  CreateTagDialog,
  TAG_DIALOG_CONTENT_CLASS_NAME,
  TagDialogHeader,
  TagSearchBar,
  TagTreeBox,
  TagTreeItem,
  useTagTreeView,
} from "@shiro/ui-shared/features/tags/tag-dialog-parts"
import { TagManageDialog } from "@shiro/ui-shared/features/tags/tag-manage-dialog"
import { TagValueInput } from "@shiro/ui-shared/features/tags/tag-value-input"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { formatCountMessage, translateTagName, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { collectSubtreeIds, findTag } from "@shiro/ui-shared/lib/tag-tree"
import {
  isValueValid,
  resolveTagValueRule,
  tagHasValue,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import type {
  Book,
  BookDetail,
  BookTag,
  TagDefinitionInput,
  TagTreeNode,
} from "@shiro/ui-shared/lib/types"
import {
  getRegionSnapshot,
  useLibraryRegion,
  type LibraryRegionState,
} from "@shiro/ui-shared/region"

const EMPTY_BOOK_TAGS: BookTag[] = []
const EMPTY_TAG_TREE: TagTreeNode[] = []
const EMPTY_OPTIMISTIC_COLORS: ReadonlyMap<string, string> = new Map()

function isBookUnavailableError(error: unknown): boolean {
  return (
    error instanceof CommandError &&
    (error.payload.key === "library.book.not_found" ||
      error.payload.key === "library.book.already_archived")
  )
}

/** Picks which tags are bound to a book. Changes are saved only when "Done" is pressed. */
export function BookTagDialog({
  book,
  open,
  onOpenChange,
}: {
  book: Book
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const [isSaving, setIsSaving] = useState(false)
  const detailRegion = useLibraryRegion(
    open && book.id ? { kind: "book_detail", bookId: book.id } : null
  )
  useLibraryRegion(open ? { kind: "tag_tree" } : null)
  const isDetailMissing =
    open && detailRegion.status === "ready" && detailRegion.data === null

  useEffect(() => {
    if (isDetailMissing) {
      onOpenChange(false)
    }
  }, [isDetailMissing, onOpenChange])

  const handleSave = async (changes: ReturnType<typeof diffBindings>) => {
    if (isSaving) return
    setIsSaving(true)
    let failed = false
    try {
      for (const tagId of changes.unbind) {
        await library.bookshelf.book.unbindTag(
          book.id,
          tagId,
          createCommandId()
        )
      }
      for (const binding of changes.bind) {
        await library.bookshelf.book.bindTag(
          book.id,
          binding,
          createCommandId()
        )
      }
    } catch (error) {
      failed = true
      if (isBookUnavailableError(error)) {
        onOpenChange(false)
      }
    } finally {
      setIsSaving(false)
    }
    if (!failed) {
      onOpenChange(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSaving) onOpenChange(next)
      }}
    >
      <DialogContent className={TAG_DIALOG_CONTENT_CLASS_NAME}>
        {open && !isDetailMissing && (
          <BookTagForm
            key={book.id}
            detailRegion={detailRegion}
            isSaving={isSaving}
            onSave={(changes) => {
              void handleSave(changes)
            }}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function BookTagForm({
  detailRegion,
  isSaving,
  onSave,
  onClose,
}: {
  detailRegion: LibraryRegionState<BookDetail | null>
  isSaving: boolean
  onSave: (changes: ReturnType<typeof diffBindings>) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const { pendingCreatedTags, addPendingCreatedTag } = usePendingCreatedTags()
  const { optimisticColors, recolor } = useTagRecolor(pendingCreatedTags)
  const view = useTagTreeView(optimisticColors, pendingCreatedTags)
  const { tree, expanded, toggleExpand } = view
  const bindings = detailRegion.data?.tags ?? EMPTY_BOOK_TAGS
  const existingIds = useMemo(
    () => new Set(tree.flatMap(collectSubtreeIds)),
    [tree]
  )
  const [creating, setCreating] = useState(false)
  const [managing, setManaging] = useState(false)
  // tag id -> value (an empty string means the tag is bound without a value)
  const initialSelection = useMemo(
    () =>
      new Map(
        bindings.map((binding) => [binding.tag_id, binding.value ?? ""])
      ),
    [bindings]
  )
  const [selectionDraft, setSelected] = useState<ReadonlyMap<
    string,
    string
  > | null>(null)
  // Tags undefined in the manage dialog must not stay selected, or saving would try to bind them.
  const selected = useMemo(() => {
    const source = selectionDraft ?? initialSelection
    if (!view.isReady) return source
    return new Map([...source].filter(([id]) => existingIds.has(id)))
  }, [selectionDraft, initialSelection, view.isReady, existingIds])
  const changes = useMemo(
    () => diffBindings(bindings, selected),
    [bindings, selected]
  )
  const hasChanges = changes.bind.length + changes.unbind.length > 0
  const hasInvalidValue = useMemo(
    () =>
      [...selected].some(([id, value]) => {
        const node = findTag(tree, id)
        return (
          node !== undefined &&
          !isValueValid(resolveTagValueRule(node), value)
        )
      }),
    [selected, tree]
  )
  const isLoading = view.isLoading || detailRegion.status !== "ready"
  const canSubmit = !isSaving && !isLoading && !hasInvalidValue

  // Each tag is bound on its own; checking a parent leaves its children alone.
  const toggleSelect = (node: TagTreeNode, checked: boolean) =>
    setSelected((current) => {
      const next = new Map(current ?? initialSelection)
      if (checked) next.set(node.id, next.get(node.id) ?? "")
      else next.delete(node.id)
      return next
    })

  const changeValue = (id: string, value: string) =>
    setSelected((current) =>
      new Map(current ?? initialSelection).set(id, value)
    )

  // Nothing changed: "Done" simply closes the dialog.
  const submit = () => {
    if (!canSubmit) return
    if (hasChanges) onSave(changes)
    else onClose()
  }

  const renderRow = (node: TagTreeNode, depth: number): ReactNode => (
    <BindTreeRow
      key={node.id}
      node={node}
      depth={depth}
      expanded={expanded}
      selected={selected}
      disabled={isSaving}
      onToggleExpand={toggleExpand}
      onToggleSelect={toggleSelect}
      onChangeValue={changeValue}
      onRecolor={recolor}
      renderChild={(child) => renderRow(child, depth + 1)}
    />
  )

  return (
    <>
      <TagDialogHeader
        title={t("local.book.tags")}
        start={
          <DialogClose
            disabled={isSaving}
            render={<Button variant="ghost" size="sm" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
        }
        end={
          <Button
            size="sm"
            disabled={!canSubmit}
            aria-busy={isSaving}
            onClick={submit}
          >
            {isSaving && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.common.done")}
          </Button>
        }
      />

      <TagSearchBar
        query={view.query}
        disabled={isSaving}
        onQueryChange={view.setQuery}
        onDefine={() => setCreating(true)}
      />

      <TagTreeBox
        tree={tree}
        visibleTree={view.visibleTree}
        isLoading={isLoading}
        multiselectable
        renderRow={(node) => renderRow(node, 0)}
      />

      <div className="flex items-center gap-2">
        <span className="mr-auto text-xs text-muted-foreground">
          {t("local.tag.selected_count").replace(
            "{count}",
            String(selected.size)
          )}
        </span>
        <Button
          type="button"
          variant="soft"
          disabled={isSaving}
          onClick={() => setManaging(true)}
        >
          <Settings2 aria-hidden="true" />
          {t("local.tag.manage")}
        </Button>
      </div>

      {creating && (
        <CreateTagDialog
          parentId={null}
          onCreated={(newTagId, definition) => {
            addPendingCreatedTag(newTagId, definition)
            setSelected((current) =>
              new Map(current ?? initialSelection).set(newTagId, "")
            )
          }}
          onClose={() => setCreating(false)}
        />
      )}
      <TagManageDialog open={managing} onOpenChange={setManaging} />
    </>
  )
}

/** Picks tags to bind to multiple books at once. Only binds; never unbinds or opens tag management. */
export function BatchBookTagDialog({
  bookIds,
  open,
  onOpenChange,
  onSuccess,
}: {
  bookIds: readonly string[]
  open: boolean
  onOpenChange: (open: boolean) => void
  onSuccess?: (() => void) | undefined
}) {
  const [isSaving, setIsSaving] = useState(false)
  useLibraryRegion(open ? { kind: "tag_tree" } : null)

  const handleSave = async (
    targetBookIds: readonly string[],
    bindings: BookTag[]
  ) => {
    if (isSaving) return
    setIsSaving(true)
    let firstError: unknown
    try {
      const tasks: { bookId: string; binding: BookTag }[] = []
      for (const bookId of targetBookIds) {
        for (const binding of bindings) {
          tasks.push({ bookId, binding })
        }
      }
      let aborted = false
      const concurrency = Math.min(4, tasks.length)
      let cursor = 0
      await Promise.all(
        Array.from({ length: concurrency }, async () => {
          while (!aborted && cursor < tasks.length) {
            const task = tasks[cursor]
            cursor += 1
            if (!task) continue
            try {
              await library.bookshelf.book.bindTag(
                task.bookId,
                task.binding,
                createCommandId()
              )
            } catch (error) {
              if (firstError === undefined) firstError = error
              aborted = true
            }
          }
        })
      )
    } finally {
      setIsSaving(false)
    }
    if (firstError === undefined) {
      onSuccess?.()
      onOpenChange(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSaving) onOpenChange(next)
      }}
    >
      <DialogContent className={TAG_DIALOG_CONTENT_CLASS_NAME}>
        {open && (
          <BatchBookTagForm
            bookCount={bookIds.length}
            isSaving={isSaving}
            onSave={(bindings) => {
              void handleSave([...bookIds], bindings)
            }}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function BatchBookTagForm({
  bookCount,
  isSaving,
  onSave,
}: {
  bookCount: number
  isSaving: boolean
  onSave: (bindings: BookTag[]) => void
}) {
  const { t } = useTranslation()
  const { pendingCreatedTags, addPendingCreatedTag } = usePendingCreatedTags()
  const { optimisticColors, recolor } = useTagRecolor(pendingCreatedTags)
  const view = useTagTreeView(optimisticColors, pendingCreatedTags)
  const { tree, expanded, toggleExpand } = view
  const existingIds = useMemo(
    () => new Set(tree.flatMap(collectSubtreeIds)),
    [tree]
  )
  const [creating, setCreating] = useState(false)
  const [selectionDraft, setSelected] = useState<ReadonlyMap<string, string>>(
    () => new Map()
  )
  const selected = useMemo(
    () =>
      new Map([...selectionDraft].filter(([id]) => existingIds.has(id))),
    [selectionDraft, existingIds]
  )
  const hasInvalidValue = useMemo(
    () =>
      [...selected].some(([id, value]) => {
        const node = findTag(tree, id)
        return (
          node !== undefined &&
          !isValueValid(resolveTagValueRule(node), value)
        )
      }),
    [selected, tree]
  )
  const canSubmit =
    bookCount > 0 &&
    !isSaving &&
    !view.isLoading &&
    selected.size > 0 &&
    !hasInvalidValue

  const toggleSelect = (node: TagTreeNode, checked: boolean) =>
    setSelected((current) => {
      const next = new Map(current)
      if (checked) next.set(node.id, next.get(node.id) ?? "")
      else next.delete(node.id)
      return next
    })

  const changeValue = (id: string, value: string) =>
    setSelected((current) => new Map(current).set(id, value))

  const submit = () => {
    if (!canSubmit) return
    const bindings: BookTag[] = [...selected].map(([tag_id, value]) => ({
      tag_id,
      value: value === "" ? null : value,
    }))
    onSave(bindings)
  }

  const renderRow = (node: TagTreeNode, depth: number): ReactNode => (
    <BindTreeRow
      key={node.id}
      node={node}
      depth={depth}
      expanded={expanded}
      selected={selected}
      disabled={isSaving}
      onToggleExpand={toggleExpand}
      onToggleSelect={toggleSelect}
      onChangeValue={changeValue}
      onRecolor={recolor}
      renderChild={(child) => renderRow(child, depth + 1)}
    />
  )

  return (
    <>
      <TagDialogHeader
        title={t("local.book.tags")}
        start={
          <DialogClose
            disabled={isSaving}
            render={<Button variant="ghost" size="sm" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
        }
        end={
          <Button
            size="sm"
            disabled={!canSubmit}
            aria-busy={isSaving}
            onClick={submit}
          >
            {isSaving && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.common.done")}
          </Button>
        }
      />

      <TagSearchBar
        query={view.query}
        disabled={isSaving}
        onQueryChange={view.setQuery}
        onDefine={() => setCreating(true)}
      />

      <TagTreeBox
        tree={tree}
        visibleTree={view.visibleTree}
        isLoading={view.isLoading}
        multiselectable
        renderRow={(node) => renderRow(node, 0)}
      />

      <div className="flex items-center justify-between gap-2 text-xs text-muted-foreground">
        <span className="shrink-0 tabular-nums">
          {t("local.tag.selected_count").replace(
            "{count}",
            String(selected.size)
          )}
        </span>
        <span className="truncate">
          {formatCountMessage(
            bookCount,
            "local.book.batch_tags_hint_one",
            "local.book.batch_tags_hint",
            t
          )}
        </span>
      </div>

      {creating && (
        <CreateTagDialog
          parentId={null}
          onCreated={(newTagId, definition) => {
            addPendingCreatedTag(newTagId, definition)
            setSelected((current) => new Map(current).set(newTagId, ""))
          }}
          onClose={() => setCreating(false)}
        />
      )}
    </>
  )
}

function usePendingCreatedTags() {
  const tagTreeRegion = useLibraryRegion({ kind: "tag_tree" })
  const rawTree = tagTreeRegion.data ?? EMPTY_TAG_TREE
  const [pendingCreatedTags, setPendingCreatedTags] = useState<
    ReadonlyMap<string, TagTreeNode>
  >(() => new Map())
  const [prevRawTree, setPrevRawTree] = useState(rawTree)

  if (rawTree !== prevRawTree) {
    setPrevRawTree(rawTree)
    if (pendingCreatedTags.size > 0) {
      let changed = false
      const next = new Map(pendingCreatedTags)
      for (const id of next.keys()) {
        if (findTag(rawTree, id)) {
          next.delete(id)
          changed = true
        }
      }
      if (changed) {
        setPendingCreatedTags(next)
      }
    }
  }

  const addPendingCreatedTag = (
    newTagId: string,
    definition: TagDefinitionInput
  ) => {
    const snapshotTree = getRegionSnapshot({ kind: "tag_tree" })
    if (snapshotTree && findTag(snapshotTree, newTagId)) {
      return
    }
    const now = new Date().toISOString()
    const optimisticNode: TagTreeNode = {
      id: newTagId,
      name: definition.name,
      parent_id: definition.parent_id,
      color: definition.color,
      value_rule: definition.value_rule ?? { kind: "flag_only" },
      created_at: now,
      updated_at: now,
      children: [],
    }
    setPendingCreatedTags((current) =>
      new Map(current).set(newTagId, optimisticNode)
    )
  }

  return { pendingCreatedTags, addPendingCreatedTag }
}

interface PendingRecolor {
  readonly color: string
  readonly opId: number
  readonly settled: boolean
}

function useTagRecolor(
  pendingCreatedTags?: ReadonlyMap<string, TagTreeNode> | undefined
) {
  const tagTreeRegion = useLibraryRegion({ kind: "tag_tree" })
  const rawTree = tagTreeRegion.data ?? EMPTY_TAG_TREE
  const nextOpIdRef = useRef(0)
  const [pendingRecolors, setPendingRecolors] = useState<
    ReadonlyMap<string, PendingRecolor>
  >(() => new Map())
  const [prevRawTree, setPrevRawTree] = useState(rawTree)

  if (rawTree !== prevRawTree) {
    setPrevRawTree(rawTree)
    if (pendingRecolors.size > 0) {
      let changed = false
      const next = new Map(pendingRecolors)
      for (const [id, entry] of next) {
        if (!entry.settled) continue
        const rawNode = findTag(rawTree, id)
        if (
          (!rawNode && !pendingCreatedTags?.has(id)) ||
          rawNode?.color.toLowerCase() === entry.color.toLowerCase()
        ) {
          next.delete(id)
          changed = true
        }
      }
      if (changed) {
        setPendingRecolors(next)
      }
    }
  }

  const optimisticColors = useMemo(() => {
    if (pendingRecolors.size === 0) {
      return EMPTY_OPTIMISTIC_COLORS
    }
    const next = new Map<string, string>()
    for (const [id, entry] of pendingRecolors) {
      if (entry.settled) {
        const rawNode = findTag(rawTree, id)
        if (
          (!rawNode && !pendingCreatedTags?.has(id)) ||
          rawNode?.color.toLowerCase() === entry.color.toLowerCase()
        ) {
          continue
        }
      }
      next.set(id, entry.color)
    }
    return next
  }, [pendingRecolors, pendingCreatedTags, rawTree])

  const recolor = (node: TagTreeNode, color: string) => {
    if (color.toLowerCase() === node.color.toLowerCase()) return
    const opId = nextOpIdRef.current + 1
    nextOpIdRef.current = opId
    setPendingRecolors((current) =>
      new Map(current).set(node.id, { color, opId, settled: false })
    )
    void library.tag
      .recolor(node.id, color, createCommandId())
      .then(() => {
        const snapshotTree = getRegionSnapshot({ kind: "tag_tree" })
        const rawNode = snapshotTree ? findTag(snapshotTree, node.id) : undefined
        const alreadyApplied =
          rawNode !== undefined &&
          rawNode.color.toLowerCase() === color.toLowerCase()
        setPendingRecolors((current) => {
          const entry = current.get(node.id)
          if (!entry || entry.opId !== opId) return current
          const next = new Map(current)
          if (alreadyApplied) {
            next.delete(node.id)
          } else {
            next.set(node.id, { ...entry, settled: true })
          }
          return next
        })
      })
      .catch(() => {
        // Error notification handled by global shiro://error stream.
        setPendingRecolors((current) => {
          const entry = current.get(node.id)
          if (!entry || entry.opId !== opId) return current
          const next = new Map(current)
          next.delete(node.id)
          return next
        })
      })
  }

  return { optimisticColors, recolor }
}

function BindTreeRow({
  node,
  depth,
  expanded,
  selected,
  disabled,
  onToggleExpand,
  onToggleSelect,
  onChangeValue,
  onRecolor,
  renderChild,
}: {
  node: TagTreeNode
  depth: number
  expanded: ReadonlySet<string>
  selected: ReadonlyMap<string, string>
  disabled: boolean
  onToggleExpand: (id: string) => void
  onToggleSelect: (node: TagTreeNode, checked: boolean) => void
  onChangeValue: (id: string, value: string) => void
  onRecolor: (node: TagTreeNode, color: string) => void
  renderChild: (child: TagTreeNode) => ReactNode
}) {
  const { locale, t } = useTranslation()
  const checked = selected.has(node.id)
  const value = selected.get(node.id) ?? ""
  const displayName = translateTagName(node.name, locale)

  return (
    <TagTreeItem
      node={node}
      depth={depth}
      expanded={expanded}
      disabled={disabled}
      selected={checked}
      onToggleExpand={onToggleExpand}
      renderChild={renderChild}
    >
      <div className="flex min-w-0 flex-1 items-center gap-2 py-1.5 text-sm">
        <Checkbox
          className="relative shrink-0 before:absolute before:-inset-1 before:content-['']"
          checked={checked}
          disabled={disabled}
          aria-label={t("local.tag.select").replace("{name}", displayName)}
          onCheckedChange={(next) => onToggleSelect(node, next === true)}
        />
        <TagColorName
          name={node.name}
          color={node.color}
          disabled={disabled}
          label={t("local.tag.color.change").replace("{name}", displayName)}
          onSelect={(color) => onRecolor(node, color)}
        />
      </div>
      {checked && tagHasValue(node) && (
        <TagValueInput
          tag={{ value_rule: resolveTagValueRule(node) }}
          value={value}
          disabled={disabled}
          onChange={(next) => onChangeValue(node.id, next)}
        />
      )}
    </TagTreeItem>
  )
}

/** Which tags to bind (new or changed value) and which to unbind, compared with the initial bindings. */
function diffBindings(
  initial: BookTag[],
  selected: ReadonlyMap<string, string>
) {
  const before = new Map<string, string>(
    initial.map((binding): [string, string] => [
      binding.tag_id,
      binding.value ?? "",
    ])
  )
  const bind: BookTag[] = []
  for (const [tagId, value] of selected) {
    if (before.get(tagId) !== value) {
      bind.push({ tag_id: tagId, value: value === "" ? null : value })
    }
  }
  const unbind = [...before.keys()].filter((tagId) => !selected.has(tagId))
  return { bind, unbind }
}
