import { useMemo, useState } from "react"
import { GitMerge, LoaderCircle, Trash2 } from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { Label } from "@shiro/ui-shared/components/ui/label"
import {
  CreateTagDialog,
  TAG_DIALOG_CONTENT_CLASS_NAME,
  TagDialogHeader,
  TagSearchBar,
  TagTreeBox,
  useTagTreeExpansion,
} from "@shiro/ui-shared/features/tags/tag-dialog-parts"
import {
  BatchDeleteTagDialog,
  DeleteTagDialog,
  ManageTreeRow,
} from "@shiro/ui-shared/features/tags/tag-manage-controls"
import {
  addPendingCreates,
  applyPendingMoves,
  areTagValueRulesCompatible,
  collectCascadeDeletedIds,
  collectSelectedRoots,
  commitTagChanges,
  countTagChanges,
  extractTagSplitSuffix,
  prepareChanges,
  resolveParentAfterPartialCommit,
  TagManageCommitError,
  type PendingCreate,
  type PendingDelete,
} from "@shiro/ui-shared/features/tags/tag-manage-model"
import { MoveTagDialog } from "@shiro/ui-shared/features/tags/move-tag-dialog"
import { useTagTreeDrag } from "@shiro/ui-shared/features/tags/use-tag-tree-drag"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  formatCountMessage,
  translateTagName,
  useTranslation,
} from "@shiro/ui-shared/lib/i18n"
import { collectSubtreeIds, findTag } from "@shiro/ui-shared/lib/tag-tree"
import { filterTagTree } from "@shiro/ui-shared/lib/tag-filter"
import { resolveTagValueRule } from "@shiro/ui-shared/lib/tag-value-patterns"
import type {
  TagDefinitionInput,
  TagTreeNode,
  UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"
import {
  useLibraryRegion,
  type LibraryRegionState,
} from "@shiro/ui-shared/region"

const EMPTY_TAG_TREE: TagTreeNode[] = []

type ActiveDialog =
  | { kind: "create"; parentId: string | null }
  | { kind: "delete"; tag: TagTreeNode }
  | { kind: "move"; tag: TagTreeNode }
  | { kind: "batch-delete"; tags: TagTreeNode[]; count: number }
  | { kind: "merge"; tags: TagTreeNode[] }

type DialogFeedback =
  | { readonly kind: "error"; readonly message: string }
  | { readonly kind: "success"; readonly message: string }

function extractErrorMessage(error: unknown): string {
  if (typeof error === "string" && error.trim() !== "") return error.trim()
  if (error instanceof Error && error.message.trim() !== "") {
    return error.message.trim()
  }
  if (typeof error === "object" && error !== null) {
    if (
      "message" in error &&
      typeof error.message === "string" &&
      error.message.trim() !== ""
    ) {
      return error.message.trim()
    }
    if (
      "error" in error &&
      typeof error.error === "string" &&
      error.error.trim() !== ""
    ) {
      return error.error.trim()
    }
  }
  return ""
}

/** Stages tag definitions, moves, renames and deletions until Done is pressed. */
export function TagManageDialog({
  open,
  onOpenChange,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const [isSaving, setIsSaving] = useState(false)
  const tagTreeRegion = useLibraryRegion(open ? { kind: "tag_tree" } : null)

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!isSaving) onOpenChange(next)
      }}
    >
      <DialogContent className={TAG_DIALOG_CONTENT_CLASS_NAME}>
        {open && (
          <TagManageForm
            tagTreeRegion={tagTreeRegion}
            onClose={() => onOpenChange(false)}
            onSavingChange={setIsSaving}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function TagManageForm({
  tagTreeRegion,
  onClose,
  onSavingChange,
}: {
  tagTreeRegion: LibraryRegionState<TagTreeNode[]>
  onClose: () => void
  onSavingChange: (isSaving: boolean) => void
}) {
  const { locale, t } = useTranslation()
  const [isSaving, setIsSaving] = useState(false)
  const [isMerging, setIsMerging] = useState(false)
  const [feedback, setFeedback] = useState<DialogFeedback | null>(null)
  const [frozenServerTree, setFrozenServerTree] = useState<
    TagTreeNode[] | null
  >(null)
  const isBusy = isSaving || isMerging
  const liveServerTree = tagTreeRegion.data ?? EMPTY_TAG_TREE
  const serverTree = frozenServerTree ?? liveServerTree
  const [query, setQueryState] = useState("")
  const [active, setActive] = useState<ActiveDialog | null>(null)
  const [pendingCreates, setPendingCreates] = useState<PendingCreate[]>([])
  const [pendingRenames, setPendingRenames] = useState<
    ReadonlyMap<string, string>
  >(() => new Map())
  const [pendingRecolors, setPendingRecolors] = useState<
    ReadonlyMap<string, string>
  >(() => new Map())
  const [pendingMoves, setPendingMoves] = useState<
    ReadonlyMap<string, string | null>
  >(() => new Map())
  const [pendingDeletes, setPendingDeletes] = useState<
    ReadonlyMap<string, PendingDelete>
  >(() => new Map())
  const [selectionDraft, setSelected] = useState<ReadonlySet<string>>(
    () => new Set()
  )
  const tree = useMemo(
    () =>
      applyPendingMoves(
        addPendingCreates(serverTree, pendingCreates),
        pendingMoves
      ),
    [serverTree, pendingCreates, pendingMoves]
  )
  const visibleTree = useMemo(
    () => filterTagTree(tree, query, locale),
    [tree, query, locale]
  )
  const { expanded, toggleExpand, expand, resetExpanded } =
    useTagTreeExpansion(visibleTree)
  const setQuery = (next: string) => {
    setQueryState(next)
    resetExpanded()
  }
  // Tags that no longer exist (deleted here or elsewhere) drop out of the selection.
  const selectedTags = useMemo(
    () =>
      [...selectionDraft]
        .map((id) => findTag(tree, id))
        .filter((tag): tag is TagTreeNode => tag !== undefined),
    [selectionDraft, tree]
  )
  const selected = useMemo(
    () => new Set(selectedTags.map((tag) => tag.id)),
    [selectedTags]
  )
  const selectedRoots = useMemo(
    () => collectSelectedRoots(tree, selected),
    [tree, selected]
  )
  const cascadeDeletedIds = useMemo(
    () => collectCascadeDeletedIds(tree, pendingDeletes),
    [tree, pendingDeletes]
  )
  const mergeCandidateTags = useMemo(
    () =>
      selectedTags.filter(
        (tag) =>
          !tag.id.startsWith("draft:") &&
          !pendingDeletes.has(tag.id) &&
          !cascadeDeletedIds.has(tag.id)
      ),
    [selectedTags, pendingDeletes, cascadeDeletedIds]
  )
  const hasMergeSelection =
    selectedTags.length >= 2 && mergeCandidateTags.length === selectedTags.length
  const areMergeRulesCompatible = useMemo(() => {
    if (!hasMergeSelection) return false
    const [first, ...rest] = mergeCandidateTags
    if (!first) return false
    const baseRule = resolveTagValueRule(first)
    return rest.every((tag) =>
      areTagValueRulesCompatible(baseRule, resolveTagValueRule(tag))
    )
  }, [hasMergeSelection, mergeCandidateTags])
  const canMergeSelected = hasMergeSelection && areMergeRulesCompatible
  const preparedChanges = useMemo(
    () =>
      prepareChanges(
        serverTree,
        tree,
        pendingCreates,
        pendingMoves,
        pendingRenames,
        pendingRecolors,
        pendingDeletes
      ),
    [
      serverTree,
      tree,
      pendingCreates,
      pendingMoves,
      pendingRenames,
      pendingRecolors,
      pendingDeletes,
    ]
  )
  const pendingCount = countTagChanges(preparedChanges)

  const stageCreate = (definition: TagDefinitionInput) => {
    setFeedback(null)
    if (definition.parent_id) expand(definition.parent_id)
    setPendingCreates((current) => [
      ...current,
      { ...definition, draftId: `draft:${definition.id}` },
    ])
  }

  const stageRename = (id: string, name: string) => {
    setFeedback(null)
    if (pendingCreates.some((create) => create.draftId === id)) {
      setPendingCreates((current) =>
        current.map((create) =>
          create.draftId === id ? { ...create, name } : create
        )
      )
      return
    }
    setPendingRenames((current) => {
      const next = new Map(current)
      const originalName = findTag(tree, id)?.name
      if (name === originalName) next.delete(id)
      else next.set(id, name)
      return next
    })
  }

  const stageRecolor = (id: string, color: string) => {
    setFeedback(null)
    if (pendingCreates.some((create) => create.draftId === id)) {
      setPendingCreates((current) =>
        current.map((create) =>
          create.draftId === id ? { ...create, color } : create
        )
      )
      return
    }
    setPendingRecolors((current) => {
      const next = new Map(current)
      const originalColor = findTag(tree, id)?.color
      if (color.toLowerCase() === originalColor?.toLowerCase()) next.delete(id)
      else next.set(id, color)
      return next
    })
  }

  const stageDelete = (id: string, strategy: UndefineTagStrategy) => {
    setFeedback(null)
    const draft = pendingCreates.find((create) => create.draftId === id)
    if (draft) {
      const draftNode = findTag(tree, id)
      if (strategy === "CASCADE") {
        const subtreeIds = new Set(
          draftNode ? collectSubtreeIds(draftNode) : [id]
        )
        setPendingCreates((current) =>
          current.filter((create) => !subtreeIds.has(create.draftId))
        )
        const serverSubtreeIds = [...subtreeIds].filter(
          (nodeId) => !nodeId.startsWith("draft:")
        )
        if (serverSubtreeIds.length > 0) {
          setPendingMoves((current) => {
            const next = new Map(current)
            for (const nodeId of serverSubtreeIds) next.delete(nodeId)
            return next
          })
          setPendingDeletes((current) => {
            const next = new Map(current)
            for (const nodeId of serverSubtreeIds) {
              next.set(nodeId, { strategy: "CASCADE" })
            }
            return next
          })
        }
      } else {
        setPendingCreates((current) =>
          current
            .filter((create) => create.draftId !== id)
            .map((create) =>
              create.parent_id === id
                ? { ...create, parent_id: draft.parent_id }
                : create
            )
        )
        setPendingMoves((current) => {
          const next = new Map<string, string | null>()
          for (const [nodeId, targetParentId] of current) {
            const nextParentId =
              targetParentId === id ? draft.parent_id : targetParentId
            if (findTag(serverTree, nodeId)?.parent_id !== nextParentId) {
              next.set(nodeId, nextParentId)
            }
          }
          return next
        })
      }
      return
    }
    setPendingDeletes((current) => new Map(current).set(id, { strategy }))
  }

  const restoreDelete = (id: string) => {
    setFeedback(null)
    setPendingDeletes((current) => {
      const next = new Map(current)
      next.delete(id)
      return next
    })
  }

  const stageMove = (id: string, parentId: string | null) => {
    setFeedback(null)
    const node = findTag(tree, id)
    if (
      !node ||
      node.parent_id === parentId ||
      (parentId &&
        (collectSubtreeIds(node).includes(parentId) ||
          pendingDeletes.has(parentId) ||
          cascadeDeletedIds.has(parentId)))
    ) {
      return
    }
    if (parentId) expand(parentId)
    if (id.startsWith("draft:")) {
      setPendingCreates((current) =>
        current.map((create) =>
          create.draftId === id ? { ...create, parent_id: parentId } : create
        )
      )
    } else {
      setPendingMoves((current) => {
        const next = new Map(current)
        next.delete(id)
        if (
          serverTree.length === 0 ||
          findTag(serverTree, id)?.parent_id !== parentId
        ) {
          next.set(id, parentId)
        }
        return next
      })
    }
  }

  const { isDragging, startDrag } = useTagTreeDrag({
    isSaving: isBusy,
    pendingDeletes,
    cascadeDeletedIds,
    pendingRenames,
    pendingRecolors,
    onMove: stageMove,
  })

  const labelForTag = (tag: TagTreeNode) =>
    translateTagName(pendingRenames.get(tag.id) ?? tag.name, locale)

  const handleMergeConfirm = async (
    tags: readonly TagTreeNode[],
    keepTagId: string
  ): Promise<string | null> => {
    if (isBusy) return null
    const keepTag = tags.find((tag) => tag.id === keepTagId)
    const mergeTags = tags.filter((tag) => tag.id !== keepTagId)
    if (!keepTag || mergeTags.length === 0) return null

    const mergeTagIds = mergeTags.map((tag) => tag.id)
    setIsMerging(true)
    onSavingChange(true)
    setFeedback(null)
    try {
      await library.tag.merge({ keepTagId, mergeTagIds }, createCommandId())
      const mergedIdSet = new Set(mergeTagIds)
      setSelected((current) => {
        const next = new Set(current)
        next.delete(keepTagId)
        for (const id of mergeTagIds) next.delete(id)
        return next
      })
      setPendingRenames(
        (current) =>
          new Map([...current].filter(([id]) => !mergedIdSet.has(id)))
      )
      setPendingRecolors(
        (current) =>
          new Map([...current].filter(([id]) => !mergedIdSet.has(id)))
      )
      setPendingMoves(
        (current) =>
          new Map(
            [...current]
              .filter(([id]) => !mergedIdSet.has(id))
              .map(([id, parentId]) => [
                id,
                parentId && mergedIdSet.has(parentId) ? keepTagId : parentId,
              ])
          )
      )
      setPendingDeletes(
        (current) =>
          new Map([...current].filter(([id]) => !mergedIdSet.has(id)))
      )
      setPendingCreates((current) =>
        current.map((create) =>
          create.parent_id && mergedIdSet.has(create.parent_id)
            ? { ...create, parent_id: keepTagId }
            : create
        )
      )
      const sourceNames = mergeTags.map((tag) => labelForTag(tag)).join(", ")
      const targetName = labelForTag(keepTag)
      setFeedback({
        kind: "success",
        message: translateTagName("tags.merge.success", locale)
          .replace("{source}", sourceNames)
          .replace("{target}", targetName),
      })
      setActive(null)
      return null
    } catch (error) {
      const message =
        extractErrorMessage(error) ||
        translateTagName("tags.merge.incompatible_rule", locale)
      return message
    } finally {
      setIsMerging(false)
      onSavingChange(false)
    }
  }

  const submit = async () => {
    if (isBusy) return
    if (pendingCount === 0) {
      onClose()
      return
    }

    const preCommitTree = tree
    const changesToCommit = preparedChanges
    const snapshotDeletes = pendingDeletes
    const snapshotCreates = pendingCreates

    setFeedback(null)
    setFrozenServerTree(serverTree)
    setIsSaving(true)
    onSavingChange(true)
    let failed = false
    try {
      await commitTagChanges(changesToCommit)
    } catch (error) {
      failed = true
      if (error instanceof TagManageCommitError) {
        const message = extractErrorMessage(error.cause) || error.message
        setFeedback({ kind: "error", message })
        const createdDraftIds = new Set(error.progress.createdIds.keys())
        const movedIds = new Set(error.progress.movedIds)
        const renamedIds = new Set(error.progress.renamedIds)
        const recoloredIds = new Set(error.progress.recoloredIds)
        const deletedIds = new Set(error.progress.deletedIds)
        const removedIds = new Set<string>()
        for (const [id, strategy] of [
          ...changesToCommit.earlyDeletes,
          ...changesToCommit.lateDeletes,
        ]) {
          if (!deletedIds.has(id)) continue
          const tag = findTag(preCommitTree, id)
          if (strategy === "CASCADE" && tag) {
            for (const descendantId of collectSubtreeIds(tag)) {
              removedIds.add(descendantId)
            }
          } else {
            removedIds.add(id)
          }
        }
        setPendingRenames(
          (current) =>
            new Map(
              [...current].filter(
                ([id]) => !renamedIds.has(id) && !removedIds.has(id)
              )
            )
        )
        setPendingRecolors(
          (current) =>
            new Map(
              [...current].filter(
                ([id]) => !recoloredIds.has(id) && !removedIds.has(id)
              )
            )
        )
        setPendingMoves(
          (current) =>
            new Map(
              [...current]
                .filter(([id]) => !movedIds.has(id) && !removedIds.has(id))
                .map(([id, parentId]) => {
                  const resolvedParentId = resolveParentAfterPartialCommit(
                    parentId,
                    deletedIds,
                    snapshotDeletes,
                    snapshotCreates,
                    preCommitTree
                  )
                  return [
                    id,
                    resolvedParentId
                      ? (error.progress.createdIds.get(resolvedParentId) ??
                        resolvedParentId)
                      : null,
                  ]
                })
            )
        )
        setPendingDeletes(
          (current) =>
            new Map([...current].filter(([id]) => !removedIds.has(id)))
        )
        setPendingCreates((current) =>
          current
            .filter(
              (create) =>
                !createdDraftIds.has(create.draftId) &&
                !removedIds.has(create.draftId)
            )
            .map((create) => {
              const committedParentId = resolveParentAfterPartialCommit(
                create.parent_id,
                deletedIds,
                snapshotDeletes,
                snapshotCreates,
                preCommitTree
              )
              return {
                ...create,
                parent_id: committedParentId
                  ? (error.progress.createdIds.get(committedParentId) ??
                    committedParentId)
                  : null,
              }
            })
        )
      } else {
        const message = extractErrorMessage(error)
        if (message !== "") {
          setFeedback({ kind: "error", message })
        }
      }
    } finally {
      setFrozenServerTree(null)
      setIsSaving(false)
      onSavingChange(false)
    }
    if (!failed) {
      onClose()
    }
  }

  const toggleSelect = (node: TagTreeNode, checked: boolean) =>
    setSelected((current) => {
      const next = new Set(current)
      for (const id of collectSubtreeIds(node)) {
        if (checked) next.add(id)
        else next.delete(id)
      }
      return next
    })

  const closeActive = () => setActive(null)

  const renderRow = (node: TagTreeNode, depth: number) => (
    <ManageTreeRow
      key={node.id}
      node={node}
      depth={depth}
      expanded={expanded}
      selected={selected}
      onToggleExpand={toggleExpand}
      onToggleSelect={toggleSelect}
      pendingRename={pendingRenames.get(node.id)}
      pendingRecolor={pendingRecolors.get(node.id)}
      pendingMove={pendingMoves.has(node.id)}
      pendingDelete={pendingDeletes.has(node.id)}
      pendingCreate={pendingCreates.some(
        (create) => create.draftId === node.id
      )}
      coveredByCascade={
        cascadeDeletedIds.has(node.id) && !pendingDeletes.has(node.id)
      }
      disabled={isBusy}
      dragging={isDragging}
      onStageRename={stageRename}
      onStageRecolor={stageRecolor}
      onPointerDown={(event) => startDrag(node, event)}
      onRestoreDelete={restoreDelete}
      onAddChild={(parent) =>
        setActive({ kind: "create", parentId: parent.id })
      }
      onMove={(tag) => setActive({ kind: "move", tag })}
      onDelete={(tag) => setActive({ kind: "delete", tag })}
      renderChild={(child) => renderRow(child, depth + 1)}
    />
  )

  return (
    <>
      <TagDialogHeader
        title={t("local.tag.manage")}
        start={
          <DialogClose
            disabled={isBusy}
            render={<Button variant="ghost" size="sm" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
        }
        end={
          <Button
            size="sm"
            disabled={isBusy || tagTreeRegion.status !== "ready"}
            aria-busy={isSaving}
            onClick={() => {
              void submit()
            }}
          >
            {isSaving && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.common.done")}
          </Button>
        }
      />

      <TagSearchBar
        query={query}
        disabled={isBusy}
        onQueryChange={setQuery}
        onDefine={() => setActive({ kind: "create", parentId: null })}
      />

      {feedback !== null && (
        <div
          role={feedback.kind === "error" ? "alert" : "status"}
          className={
            feedback.kind === "error"
              ? "rounded-lg bg-destructive/10 px-3 py-2 text-xs text-destructive"
              : "rounded-lg bg-secondary px-3 py-2 text-xs text-secondary-foreground"
          }
        >
          {feedback.message}
        </div>
      )}

      <TagTreeBox
        tree={tree}
        visibleTree={visibleTree}
        isLoading={tagTreeRegion.status !== "ready" && frozenServerTree === null}
        multiselectable
        renderRow={(node) => renderRow(node, 0)}
      />

      {hasMergeSelection && !areMergeRulesCompatible && (
        <p className="text-xs text-muted-foreground">
          {translateTagName("tags.merge.incompatible_rule", locale)}
        </p>
      )}

      <div className="flex flex-wrap items-center gap-2">
        <span className="mr-auto text-xs text-muted-foreground">
          {t("local.tag.selected_count").replace(
            "{count}",
            String(selected.size)
          )}
          {pendingCount > 0 && (
            <Badge variant="warning" size="sm" className="ml-2">
              {formatCountMessage(
                pendingCount,
                "local.tag.pending_changes_one",
                "local.tag.pending_changes",
                t
              )}
            </Badge>
          )}
        </span>
        <Button
          type="button"
          variant="soft"
          disabled={!canMergeSelected || isBusy}
          title={
            hasMergeSelection && !areMergeRulesCompatible
              ? translateTagName("tags.merge.incompatible_rule", locale)
              : undefined
          }
          onClick={() =>
            setActive({
              kind: "merge",
              tags: mergeCandidateTags,
            })
          }
        >
          <GitMerge aria-hidden="true" />
          {translateTagName("tags.merge.action", locale)}
        </Button>
        <Button
          type="button"
          variant="destructive"
          disabled={selectedRoots.length === 0 || isBusy}
          onClick={() =>
            setActive({
              kind: "batch-delete",
              tags: selectedRoots,
              count: selectedTags.length,
            })
          }
        >
          <Trash2 aria-hidden="true" />
          {t("local.tag.batch_delete")}
        </Button>
      </div>

      {active?.kind === "create" && (
        <CreateTagDialog
          parentId={active.parentId}
          onStage={stageCreate}
          onClose={closeActive}
        />
      )}
      {active?.kind === "move" && (
        <MoveTagDialog
          node={active.tag}
          tree={tree}
          excluded={
            new Set([
              ...collectSubtreeIds(active.tag),
              ...pendingDeletes.keys(),
              ...cascadeDeletedIds,
            ])
          }
          labelFor={labelForTag}
          onSelect={(parentId) => {
            stageMove(active.tag.id, parentId)
            closeActive()
          }}
          onClose={closeActive}
        />
      )}
      {active?.kind === "delete" && (
        <DeleteTagDialog
          tag={active.tag}
          displayName={labelForTag(active.tag)}
          onConfirm={(strategy) => {
            stageDelete(active.tag.id, strategy)
            closeActive()
          }}
          onClose={closeActive}
        />
      )}
      {active?.kind === "batch-delete" && (
        <BatchDeleteTagDialog
          count={active.count}
          hasChildren={active.tags.some((tag) => tag.children.length > 0)}
          onConfirm={(strategy) => {
            for (const tag of active.tags) stageDelete(tag.id, strategy)
            closeActive()
          }}
          onClose={closeActive}
        />
      )}
      {active?.kind === "merge" && (
        <MergeTagsDialog
          tags={active.tags}
          isMerging={isMerging}
          labelFor={labelForTag}
          rawNameFor={(tag) => pendingRenames.get(tag.id) ?? tag.name}
          onConfirm={(keepTagId) => handleMergeConfirm(active.tags, keepTagId)}
          onClose={() => {
            if (!isMerging) closeActive()
          }}
        />
      )}
    </>
  )
}

function MergeTagsDialog({
  tags,
  isMerging,
  labelFor,
  rawNameFor,
  onConfirm,
  onClose,
}: {
  tags: readonly TagTreeNode[]
  isMerging: boolean
  labelFor: (tag: TagTreeNode) => string
  rawNameFor: (tag: TagTreeNode) => string
  onConfirm: (keepTagId: string) => Promise<string | null>
  onClose: () => void
}) {
  const { locale, t } = useTranslation()
  const defaultKeepTag =
    tags.find((tag) => extractTagSplitSuffix(rawNameFor(tag)) === null) ??
    tags[0]
  const [keepTagId, setKeepTagId] = useState<string>(defaultKeepTag?.id ?? "")
  const [errorMessage, setErrorMessage] = useState<string | null>(null)

  const keepTag = tags.find((tag) => tag.id === keepTagId) ?? tags[0]
  const sourceTags = tags.filter((tag) => tag.id !== keepTag?.id)
  const targetName = keepTag ? labelFor(keepTag) : ""
  const sourceNames = sourceTags.map((tag) => labelFor(tag)).join(", ")

  const submitMerge = async () => {
    if (!keepTag || isMerging) return
    setErrorMessage(null)
    const err = await onConfirm(keepTag.id)
    if (err !== null) {
      setErrorMessage(err)
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !isMerging) onClose()
      }}
    >
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{translateTagName("tags.merge.title", locale)}</DialogTitle>
          <p className="text-sm text-muted-foreground">
            {translateTagName("tags.merge.description", locale).replace(
              "{source}",
              sourceNames
            )}
          </p>
        </DialogHeader>
        <div className="grid gap-2">
          <span className="text-sm font-medium">
            {translateTagName("tags.merge.select_target", locale)}
          </span>
          <div role="radiogroup" className="grid gap-2">
            {tags.map((tag) => (
              <Label
                key={tag.id}
                className="cursor-pointer items-center gap-3 rounded-xl bg-muted p-3 text-left font-normal transition-colors select-auto hover:bg-accent/60 has-checked:bg-secondary has-checked:text-secondary-foreground has-checked:ring-2 has-checked:ring-primary/40 has-focus-visible:ring-2 has-focus-visible:ring-ring/50"
              >
                <input
                  type="radio"
                  name="merge-target-tag"
                  value={tag.id}
                  checked={keepTag?.id === tag.id}
                  disabled={isMerging}
                  onChange={() => {
                    setKeepTagId(tag.id)
                    setErrorMessage(null)
                  }}
                  className="accent-primary outline-none"
                />
                <span className="min-w-0 flex-1 truncate text-sm font-medium">
                  {labelFor(tag)}
                </span>
              </Label>
            ))}
          </div>
          {errorMessage !== null && (
            <div
              role="alert"
              className="rounded-lg bg-destructive/10 px-3 py-2 text-xs text-destructive"
            >
              {errorMessage}
            </div>
          )}
        </div>
        <DialogFooter>
          <DialogClose
            disabled={isMerging}
            render={<Button variant="soft" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
          <Button
            type="button"
            disabled={!keepTag || sourceTags.length === 0 || isMerging}
            aria-busy={isMerging}
            onClick={() => {
              void submitMerge()
            }}
          >
            {isMerging && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {translateTagName("tags.merge.confirm", locale).replace(
              "{target}",
              targetName
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
