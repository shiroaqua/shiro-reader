import { useState, type FormEvent, type JSX } from "react"
import { Check, LoaderCircle } from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@shiro/ui-shared/components/ui/alert-dialog"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { Input } from "@shiro/ui-shared/components/ui/input"
import { cn } from "cn"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  collectGroupSubtreeIds,
  flattenGroupTargets,
  formatGroupContentsSummary,
  getGroupPath,
  hasSiblingGroupName,
  validateGroupName,
  type GroupSummary,
  type GroupTargetRow,
} from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type Book,
  type GroupTreeNode,
  type UUID,
} from "@shiro/ui-shared/lib/types"

const TARGET_ROW_CLASS_NAME =
  "h-11 w-full justify-start gap-2 px-3 text-left font-normal pointer-coarse:h-11 active:bg-accent"
const CURRENT_TARGET_ROW_CLASS_NAME =
  "bg-accent text-accent-foreground disabled:opacity-100"

export function CreateGroupDialog({
  open,
  onOpenChange,
  parentId,
  parentPath,
  groupTree,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  parentId: string | null
  parentPath: readonly GroupTreeNode[]
  groupTree: readonly GroupTreeNode[]
}) {
  const { t } = useTranslation()
  const [name, setName] = useState("")
  const [isCreating, setIsCreating] = useState(false)
  const [prevOpen, setPrevOpen] = useState(open)
  if (open !== prevOpen) {
    setPrevOpen(open)
    if (open) setName("")
  }

  const trimmed = name.trim()
  const validationError = validateGroupName(trimmed)
  const isReservedPrefix = validationError === "reserved_prefix"
  const isInvalidFormat = validationError === "invalid_format"
  const isConflict =
    trimmed.length > 0 &&
    validationError === null &&
    hasSiblingGroupName(groupTree, parentId, trimmed)
  const canSubmit =
    trimmed.length > 0 &&
    validationError === null &&
    !isConflict &&
    !isCreating

  const locationText =
    parentPath.length > 0
      ? t("local.group.location_path").replace(
          "{path}",
          parentPath.map((item) => item.name).join(" / ")
        )
      : null

  const handleSubmit = async (event: FormEvent) => {
    event.preventDefault()
    if (!canSubmit) return
    setIsCreating(true)
    try {
      const groupId = createCommandId()
      const commandId = createCommandId()
      await library.group.create(
        {
          id: groupId,
          name: trimmed,
          parent_id: parentId,
        },
        commandId
      )
      setName("")
      onOpenChange(false)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsCreating(false)
    }
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!isCreating) onOpenChange(nextOpen)
      }}
    >
      <DialogContent className="sm:max-w-sm">
        <form onSubmit={(event) => void handleSubmit(event)} className="grid gap-4">
          <DialogHeader>
            <DialogTitle>{t("local.group.create_title")}</DialogTitle>
            {locationText && (
              <DialogDescription>{locationText}</DialogDescription>
            )}
          </DialogHeader>
          <div className="grid gap-1.5">
            <Input
              autoFocus
              value={name}
              onChange={(event) => setName(event.currentTarget.value)}
              placeholder={t("local.group.name_placeholder")}
              aria-label={t("local.group.name")}
              aria-invalid={isReservedPrefix || isInvalidFormat || isConflict}
              disabled={isCreating}
              enterKeyHint="done"
            />
            {isReservedPrefix ? (
              <p className="text-xs text-destructive">
                {t("local.common.validation.reserved_prefix").replace(
                  "{prefix}",
                  RESERVED_TEMP_NAME_PREFIX
                )}
              </p>
            ) : isInvalidFormat ? (
              <p className="text-xs text-destructive">
                {t("local.group.name_invalid")}
              </p>
            ) : isConflict ? (
              <p className="text-xs text-destructive">
                {t("local.group.name_conflict")}
              </p>
            ) : null}
          </div>
          <DialogFooter>
            <DialogClose
              disabled={isCreating}
              render={<Button type="button" variant="soft" />}
            >
              {t("local.common.cancel")}
            </DialogClose>
            <Button
              type="submit"
              disabled={!canSubmit}
              aria-busy={isCreating}
            >
              {isCreating && (
                <LoaderCircle aria-hidden="true" className="animate-spin" />
              )}
              {t("local.group.create_submit")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}

export function MoveGroupDialog({
  group,
  groupTree,
  onClose,
}: {
  group: GroupTreeNode | null
  groupTree: readonly GroupTreeNode[]
  onClose: () => void
}) {
  const { t } = useTranslation()
  const [isMoving, setIsMoving] = useState(false)

  const excluded = group ? new Set(collectGroupSubtreeIds(group)) : undefined
  const rows = group ? flattenGroupTargets(groupTree, excluded) : []

  const handleSelect = async (parentId: string | null) => {
    if (!group || isMoving || parentId === group.parent_id) return
    setIsMoving(true)
    try {
      await library.group.move(group.id, parentId, createCommandId())
      onClose()
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsMoving(false)
    }
  }

  return (
    <Dialog
      open={group !== null}
      onOpenChange={(open) => {
        if (!open && !isMoving) onClose()
      }}
    >
      <DialogContent className="max-h-[min(32rem,calc(100dvh-2rem))] sm:max-w-sm">
        <DialogHeader>
          <DialogTitle className="wrap-break-word">
            {group
              ? t("local.group.move_title").replace("{name}", group.name)
              : ""}
          </DialogTitle>
        </DialogHeader>
        {group && (
          <ul className="-mx-1 flex min-h-0 flex-col gap-0.5 overflow-y-auto overscroll-contain px-1">
            <li>
              <Button
                type="button"
                variant="ghost"
                disabled={isMoving || group.parent_id === null}
                className={cn(
                  TARGET_ROW_CLASS_NAME,
                  group.parent_id === null && CURRENT_TARGET_ROW_CLASS_NAME
                )}
                onClick={() => {
                  void handleSelect(null)
                }}
              >
                <span className="min-w-0 flex-1 truncate">
                  {t("local.dashboard.bookshelf")}
                </span>
                {group.parent_id === null && <Check aria-hidden="true" />}
              </Button>
            </li>
            {rows.map(({ node: target, depth }) => (
              <li key={target.id}>
                <Button
                  type="button"
                  variant="ghost"
                  disabled={isMoving || target.id === group.parent_id}
                  style={{ paddingLeft: `${(depth + 1) * 1.25 + 0.75}rem` }}
                  className={cn(
                    TARGET_ROW_CLASS_NAME,
                    target.id === group.parent_id && CURRENT_TARGET_ROW_CLASS_NAME
                  )}
                  onClick={() => {
                    void handleSelect(target.id)
                  }}
                >
                  <span className="min-w-0 flex-1 truncate">{target.name}</span>
                  {target.id === group.parent_id && (
                    <Check aria-hidden="true" />
                  )}
                </Button>
              </li>
            ))}
          </ul>
        )}
        <DialogClose
          disabled={isMoving}
          render={<Button type="button" variant="soft" />}
        >
          {t("local.common.cancel")}
        </DialogClose>
      </DialogContent>
    </Dialog>
  )
}

const EMPTY_GROUPS: readonly GroupTreeNode[] = []

/** Moves books and groups into `targetGroupId` sequentially (one command per item) so partial conflicts do not abort other items. */
export async function moveShelfItemsToGroup({
  books,
  groups,
  targetGroupId,
}: {
  books: readonly Book[]
  groups: readonly GroupTreeNode[]
  targetGroupId: string | null
}): Promise<{
  movedBookIds: string[]
  movedGroupIds: string[]
  hasError: boolean
}> {
  const movedGroupIds: string[] = []
  const movedBookIds: string[] = []
  let hasError = false

  for (const group of groups) {
    if (group.parent_id === targetGroupId) continue
    try {
      await library.group.move(group.id, targetGroupId, createCommandId())
      movedGroupIds.push(group.id)
    } catch {
      hasError = true
    }
  }

  for (const book of books) {
    if (book.group_id === targetGroupId) continue
    try {
      await library.bookshelf.book.moveToGroup(
        book.id,
        targetGroupId,
        createCommandId()
      )
      movedBookIds.push(book.id)
    } catch {
      hasError = true
    }
  }

  return { movedBookIds, movedGroupIds, hasError }
}

export function MoveBooksToGroupDialog({
  books,
  groups = EMPTY_GROUPS,
  open,
  onOpenChange,
  groupTree,
  onItemsMoved,
  onSuccess,
}: {
  books: readonly Book[]
  groups?: readonly GroupTreeNode[] | undefined
  open: boolean
  onOpenChange: (open: boolean) => void
  groupTree: readonly GroupTreeNode[]
  onItemsMoved?:
    | ((movedBookIds: readonly string[], movedGroupIds: readonly string[]) => void)
    | undefined
  onSuccess?: (() => void) | undefined
}) {
  const { t } = useTranslation()
  const [isMoving, setIsMoving] = useState(false)
  const excludedGroupIds =
    groups.length > 0
      ? new Set(groups.flatMap((item) => collectGroupSubtreeIds(item)))
      : undefined
  const rows = flattenGroupTargets(groupTree, excludedGroupIds)

  const totalItems = books.length + groups.length
  const firstLocation =
    books.length > 0
      ? books[0]!.group_id
      : groups.length > 0
        ? groups[0]!.parent_id
        : undefined
  const sharedGroupId: string | null | undefined =
    totalItems > 0 &&
    books.every((item) => item.group_id === firstLocation) &&
    groups.every((item) => item.parent_id === firstLocation)
      ? firstLocation
      : undefined

  const title =
    groups.length === 0 && books.length === 1
      ? t("local.book.move_to_group_title").replace("{title}", books[0]!.title)
      : groups.length === 0 && books.length > 1
        ? t("local.book.move_batch_to_group_title").replace(
            "{count}",
            String(books.length)
          )
        : books.length === 0 && groups.length === 1
          ? t("local.group.move_title").replace("{name}", groups[0]!.name)
          : t("local.group.move_batch_items_title").replace(
              "{count}",
              String(totalItems)
            )

  const handleSelect = async (targetGroupId: string | null) => {
    if (totalItems === 0 || isMoving || targetGroupId === sharedGroupId) {
      return
    }
    setIsMoving(true)
    try {
      const result = await moveShelfItemsToGroup({
        books,
        groups,
        targetGroupId,
      })
      if (result.movedBookIds.length > 0 || result.movedGroupIds.length > 0) {
        onItemsMoved?.(result.movedBookIds, result.movedGroupIds)
      }
      if (!result.hasError) {
        onSuccess?.()
        onOpenChange(false)
      } else if (
        result.movedBookIds.length > 0 ||
        result.movedGroupIds.length > 0
      ) {
        onOpenChange(false)
      }
    } finally {
      setIsMoving(false)
    }
  }

  return (
    <Dialog
      open={open && totalItems > 0}
      onOpenChange={(nextOpen) => {
        if (!isMoving) onOpenChange(nextOpen)
      }}
    >
      <DialogContent className="max-h-[min(32rem,calc(100dvh-2rem))] sm:max-w-sm">
        <DialogHeader>
          <DialogTitle className="wrap-break-word">{title}</DialogTitle>
        </DialogHeader>
        <ul className="-mx-1 flex min-h-0 flex-col gap-0.5 overflow-y-auto overscroll-contain px-1">
          <li>
            <Button
              type="button"
              variant="ghost"
              disabled={isMoving || sharedGroupId === null}
              className={cn(
                TARGET_ROW_CLASS_NAME,
                sharedGroupId === null && CURRENT_TARGET_ROW_CLASS_NAME
              )}
              onClick={() => {
                void handleSelect(null)
              }}
            >
              <span className="min-w-0 flex-1 truncate">
                {t("local.dashboard.bookshelf")}
              </span>
              {sharedGroupId === null && <Check aria-hidden="true" />}
            </Button>
          </li>
          {rows.map(({ node: target, depth }) => (
            <li key={target.id}>
              <Button
                type="button"
                variant="ghost"
                disabled={isMoving || target.id === sharedGroupId}
                style={{ paddingLeft: `${(depth + 1) * 1.25 + 0.75}rem` }}
                className={cn(
                  TARGET_ROW_CLASS_NAME,
                  target.id === sharedGroupId && CURRENT_TARGET_ROW_CLASS_NAME
                )}
                onClick={() => {
                  void handleSelect(target.id)
                }}
              >
                <span className="min-w-0 flex-1 truncate">{target.name}</span>
                {target.id === sharedGroupId && <Check aria-hidden="true" />}
              </Button>
            </li>
          ))}
        </ul>
        <DialogClose
          disabled={isMoving}
          render={<Button type="button" variant="soft" />}
        >
          {t("local.common.cancel")}
        </DialogClose>
      </DialogContent>
    </Dialog>
  )
}

export function DissolveGroupDialog({
  group,
  onClose,
  onDissolved,
}: {
  group: GroupTreeNode | null
  onClose: () => void
  onDissolved?: ((group: GroupTreeNode) => void) | undefined
}) {
  const { t } = useTranslation()
  const [isDissolving, setIsDissolving] = useState(false)

  const handleConfirm = async () => {
    if (!group || isDissolving) return
    setIsDissolving(true)
    try {
      await library.group.dissolve(group.id, createCommandId())
      onDissolved?.(group)
      onClose()
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsDissolving(false)
    }
  }

  return (
    <AlertDialog
      open={group !== null}
      onOpenChange={(open) => {
        if (!open && !isDissolving) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {group
              ? t("local.group.dissolve_confirm_title").replace(
                  "{name}",
                  group.name
                )
              : ""}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {group
              ? t(
                  group.parent_id === null
                    ? "local.group.dissolve_confirm_description_root"
                    : "local.group.dissolve_confirm_description"
                )
              : ""}
          </AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogClose
            disabled={isDissolving}
            render={<Button variant="soft" />}
          >
            {t("local.common.cancel")}
          </AlertDialogClose>
          <Button
            disabled={isDissolving || !group}
            aria-busy={isDissolving}
            onClick={() => {
              void handleConfirm()
            }}
          >
            {isDissolving && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.group.dissolve")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export function ArchiveGroupDialog({
  group,
  summary,
  subtreeBookIds,
  onClose,
  onArchived,
}: {
  group: GroupTreeNode | null
  summary: GroupSummary | undefined
  subtreeBookIds: readonly string[]
  onClose: () => void
  onArchived?:
    | ((group: GroupTreeNode, archivedBookIds: readonly string[]) => void)
    | undefined
}) {
  const { t } = useTranslation()
  const [isArchiving, setIsArchiving] = useState(false)

  const contentsSummary = summary
    ? formatGroupContentsSummary(
        summary.totalSubgroupCount,
        summary.totalBookCount,
        t
      )
    : null

  const description = !group
    ? ""
    : contentsSummary
      ? `${t("local.group.archive_confirm_description").replace("{name}", group.name)} ${contentsSummary}`
      : t("local.group.archive_confirm_description_empty").replace(
          "{name}",
          group.name
        )

  const handleConfirm = async () => {
    if (!group || isArchiving) return
    setIsArchiving(true)
    try {
      await library.group.archive(group.id, createCommandId())
      onArchived?.(group, subtreeBookIds)
      onClose()
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsArchiving(false)
    }
  }

  return (
    <AlertDialog
      open={group !== null}
      onOpenChange={(open) => {
        if (!open && !isArchiving) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {group
              ? t("local.group.archive_confirm_title").replace(
                  "{name}",
                  group.name
                )
              : ""}
          </AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogClose
            disabled={isArchiving}
            render={<Button variant="soft" />}
          >
            {t("local.common.cancel")}
          </AlertDialogClose>
          <Button
            variant="destructive"
            disabled={isArchiving || !group}
            aria-busy={isArchiving}
            onClick={() => {
              void handleConfirm()
            }}
          >
            {isArchiving && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.group.delete")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export interface MergeGroupsDialogProps {
  readonly open: boolean
  readonly onOpenChange: (open: boolean) => void
  readonly sourceGroups: readonly GroupTreeNode[]
  readonly allGroups: readonly GroupTreeNode[]
}

function collectUniqueGroupRows(
  groups: readonly GroupTreeNode[],
  extraGroups: readonly GroupTreeNode[] = []
): GroupTargetRow[] {
  const rows: GroupTargetRow[] = []
  const seen = new Set<UUID>()
  const visit = (nodes: readonly GroupTreeNode[], depth: number) => {
    for (const node of nodes) {
      if (seen.has(node.id)) continue
      seen.add(node.id)
      rows.push({ node, depth })
      visit(node.children, depth + 1)
    }
  }
  visit(groups, 0)
  visit(extraGroups, 0)
  return rows
}

function isSelfOrCycleMerge(
  keepGroupId: UUID,
  mergeGroupId: UUID,
  nodeById: ReadonlyMap<UUID, GroupTreeNode>
): boolean {
  if (keepGroupId === mergeGroupId) return true
  const visited = new Set<UUID>([keepGroupId])
  let cursor = nodeById.get(keepGroupId)?.parent_id ?? null
  while (cursor !== null) {
    if (cursor === mergeGroupId) return true
    if (visited.has(cursor)) break
    visited.add(cursor)
    cursor = nodeById.get(cursor)?.parent_id ?? null
  }
  const mergeNode = nodeById.get(mergeGroupId)
  return mergeNode ? collectGroupSubtreeIds(mergeNode).includes(keepGroupId) : false
}

function computeInitialMergeSelection(
  sourceGroups: readonly GroupTreeNode[],
  allRows: readonly GroupTargetRow[],
  nodeById: ReadonlyMap<UUID, GroupTreeNode>
): { keepGroupId: UUID | null; mergeGroupIds: UUID[] } {
  const uniqueSources = Array.from(
    new Map(sourceGroups.map((group) => [group.id, group])).values()
  )
  if (uniqueSources.length === 0) return { keepGroupId: null, mergeGroupIds: [] }
  if (uniqueSources.length === 1) {
    const source = uniqueSources[0]!
    const splitMatch = allRows.find(
      ({ node }) =>
        node.name === source.name &&
        !isSelfOrCycleMerge(node.id, source.id, nodeById)
    )
    return { keepGroupId: splitMatch?.node.id ?? null, mergeGroupIds: [source.id] }
  }
  const keepCandidate =
    uniqueSources.find((candidate) =>
      uniqueSources.some(
        (other) => !isSelfOrCycleMerge(candidate.id, other.id, nodeById)
      )
    ) ?? uniqueSources[0]!
  return {
    keepGroupId: keepCandidate.id,
    mergeGroupIds: uniqueSources
      .map((group) => group.id)
      .filter((id) => !isSelfOrCycleMerge(keepCandidate.id, id, nodeById)),
  }
}

export function MergeGroupsDialog({
  open,
  onOpenChange,
  sourceGroups,
  allGroups,
}: MergeGroupsDialogProps): JSX.Element | null {
  const { t } = useTranslation()
  const allRows = collectUniqueGroupRows(allGroups, sourceGroups)
  const nodeById = new Map<UUID, GroupTreeNode>(
    allRows.map(({ node }) => [node.id, node])
  )
  const sourceGroupIds = new Set<UUID>(sourceGroups.map((group) => group.id))
  const initialState = computeInitialMergeSelection(sourceGroups, allRows, nodeById)

  const currentSessionKey = open ? sourceGroups.map((g) => g.id).join(",") : null
  const [prevSessionKey, setPrevSessionKey] = useState<string | null>(
    currentSessionKey
  )
  const [keepGroupId, setKeepGroupId] = useState<UUID | null>(
    initialState.keepGroupId
  )
  const [mergeGroupIds, setMergeGroupIds] = useState<readonly UUID[]>(
    initialState.mergeGroupIds
  )
  const [isMerging, setIsMerging] = useState(false)

  if (currentSessionKey !== prevSessionKey) {
    setPrevSessionKey(currentSessionKey)
    if (open) {
      setKeepGroupId(initialState.keepGroupId)
      setMergeGroupIds(initialState.mergeGroupIds)
    }
  }

  if (sourceGroups.length === 0) return null

  const activeKeepGroup =
    keepGroupId !== null ? (nodeById.get(keepGroupId) ?? null) : null
  const effectiveKeepGroupId = activeKeepGroup?.id ?? null
  const effectiveMergeGroupIds = Array.from(new Set(mergeGroupIds)).filter(
    (id) =>
      nodeById.has(id) &&
      (effectiveKeepGroupId === null ||
        !isSelfOrCycleMerge(effectiveKeepGroupId, id, nodeById))
  )
  const effectiveMergeSet = new Set<UUID>(effectiveMergeGroupIds)

  const nameCounts = new Map<string, number>()
  for (const { node } of allRows) {
    nameCounts.set(node.name, (nameCounts.get(node.name) ?? 0) + 1)
  }

  const formatDisambiguator = (node: GroupTreeNode): string | null => {
    if ((nameCounts.get(node.name) ?? 0) <= 1) return null
    const path = getGroupPath(allGroups, node.id)
    const shortId = `#${node.id.slice(0, 8)}`
    return path.length > 1
      ? `${path.slice(0, -1).map((item) => item.name).join(" / ")} · ${shortId}`
      : shortId
  }

  const validMergeRows = allRows.filter(
    ({ node }) =>
      effectiveKeepGroupId === null ||
      !isSelfOrCycleMerge(effectiveKeepGroupId, node.id, nodeById)
  )

  const handleSelectKeepGroup = (nextKeepId: UUID) => {
    const prevKeepId = effectiveKeepGroupId
    setKeepGroupId(nextKeepId)
    setMergeGroupIds((current) => {
      const next = new Set<UUID>(current)
      if (prevKeepId && prevKeepId !== nextKeepId && sourceGroupIds.has(prevKeepId)) {
        next.add(prevKeepId)
      }
      const filtered = Array.from(next).filter(
        (id) => !isSelfOrCycleMerge(nextKeepId, id, nodeById)
      )
      return filtered.length > 0
        ? filtered
        : sourceGroups
            .map((group) => group.id)
            .filter((id) => !isSelfOrCycleMerge(nextKeepId, id, nodeById))
    })
  }

  const handleToggleMergeGroup = (candidateId: UUID) => {
    if (
      effectiveKeepGroupId !== null &&
      isSelfOrCycleMerge(effectiveKeepGroupId, candidateId, nodeById)
    ) {
      return
    }
    setMergeGroupIds((current) =>
      current.includes(candidateId)
        ? current.filter((id) => id !== candidateId)
        : [...current, candidateId]
    )
  }

  const canSubmit =
    !isMerging && effectiveKeepGroupId !== null && effectiveMergeGroupIds.length > 0

  const sourceSummary = (
    effectiveMergeGroupIds.length > 0
      ? effectiveMergeGroupIds
          .map((id) => nodeById.get(id)?.name)
          .filter((name): name is string => name !== undefined)
      : sourceGroups.map((group) => group.name)
  ).join(", ")

  const handleConfirm = async () => {
    if (!effectiveKeepGroupId || isMerging) return
    const sanitizedMergeGroupIds = effectiveMergeGroupIds.filter(
      (mergeId) => !isSelfOrCycleMerge(effectiveKeepGroupId, mergeId, nodeById)
    )
    if (sanitizedMergeGroupIds.length === 0) return
    setIsMerging(true)
    try {
      await library.group.merge(
        { keepGroupId: effectiveKeepGroupId, mergeGroupIds: sanitizedMergeGroupIds },
        createCommandId()
      )
      onOpenChange(false)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsMerging(false)
    }
  }

  const renderGroupRow = (
    { node, depth }: GroupTargetRow,
    selected: boolean,
    disabled: boolean,
    onClick: () => void,
    pressed?: boolean
  ) => {
    const disambiguator = formatDisambiguator(node)
    return (
      <li key={node.id}>
        <Button
          type="button"
          variant="ghost"
          disabled={disabled}
          aria-pressed={pressed}
          style={{ paddingLeft: `${depth * 1.25 + 0.75}rem` }}
          className={cn(
            TARGET_ROW_CLASS_NAME,
            selected && CURRENT_TARGET_ROW_CLASS_NAME
          )}
          onClick={onClick}
        >
          <span className="min-w-0 flex-1 truncate">
            {node.name}
            {disambiguator && (
              <span className="ml-1.5 text-xs text-muted-foreground">
                {disambiguator}
              </span>
            )}
          </span>
          {selected && <Check aria-hidden="true" />}
        </Button>
      </li>
    )
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!isMerging) onOpenChange(nextOpen)
      }}
    >
      <DialogContent className="max-h-[min(36rem,calc(100dvh-2rem))] sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("local.group.merge.title")}</DialogTitle>
          <DialogDescription>
            {t("local.group.merge.description").replace("{source}", sourceSummary)}
          </DialogDescription>
        </DialogHeader>
        <div className="grid min-h-0 gap-3">
          <div className="grid min-h-0 gap-1">
            <p className="text-xs font-medium text-muted-foreground">
              {t("local.group.merge.select_target")}
            </p>
            <ul className="-mx-1 flex max-h-44 flex-col gap-0.5 overflow-y-auto overscroll-contain px-1">
              {allRows.map((row) => {
                const { node } = row
                const hasMergeablePeer = allRows.some(
                  ({ node: peer }) => !isSelfOrCycleMerge(node.id, peer.id, nodeById)
                )
                const conflictsWithSelected =
                  !sourceGroupIds.has(node.id) &&
                  effectiveMergeGroupIds.length > 0 &&
                  effectiveMergeGroupIds.every((mergeId) =>
                    isSelfOrCycleMerge(node.id, mergeId, nodeById)
                  )
                return renderGroupRow(
                  row,
                  node.id === effectiveKeepGroupId,
                  isMerging || !hasMergeablePeer || conflictsWithSelected,
                  () => handleSelectKeepGroup(node.id)
                )
              })}
            </ul>
          </div>
          {validMergeRows.length > 0 && (
            <div className="grid min-h-0 gap-1">
              <p className="text-xs font-medium text-muted-foreground">
                {t("local.group.selected_items_count").replace(
                  "{count}",
                  String(effectiveMergeGroupIds.length)
                )}
              </p>
              <ul className="-mx-1 flex max-h-40 flex-col gap-0.5 overflow-y-auto overscroll-contain px-1">
                {validMergeRows.map((row) => {
                  const isChecked = effectiveMergeSet.has(row.node.id)
                  return renderGroupRow(
                    row,
                    isChecked,
                    isMerging,
                    () => handleToggleMergeGroup(row.node.id),
                    isChecked
                  )
                })}
              </ul>
            </div>
          )}
        </div>
        <DialogFooter>
          <DialogClose
            disabled={isMerging}
            render={<Button type="button" variant="soft" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
          <Button
            type="button"
            disabled={!canSubmit}
            aria-busy={isMerging}
            onClick={() => void handleConfirm()}
          >
            {isMerging && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {activeKeepGroup
              ? t("local.group.merge.confirm").replace(
                  "{target}",
                  activeKeepGroup.name
                )
              : t("local.group.merge.title")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
