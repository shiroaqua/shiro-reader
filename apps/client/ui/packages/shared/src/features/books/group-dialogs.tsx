import { useState, type FormEvent } from "react"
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
  hasSiblingGroupName,
  validateGroupName,
  type GroupSummary,
} from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book, GroupTreeNode } from "@shiro/ui-shared/lib/types"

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
      await library.group.create({
        id: createCommandId(),
        name: trimmed,
        parent_id: parentId,
      })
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
              aria-invalid={isInvalidFormat || isConflict}
              disabled={isCreating}
              enterKeyHint="done"
            />
            {isInvalidFormat ? (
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
      await library.group.move(group.id, parentId)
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
      await library.group.move(group.id, targetGroupId)
      movedGroupIds.push(group.id)
    } catch {
      hasError = true
    }
  }

  for (const book of books) {
    if (book.group_id === targetGroupId) continue
    try {
      await library.bookshelf.book.moveToGroup(book.id, targetGroupId)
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
      await library.group.dissolve(group.id)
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
      await library.group.archive(group.id)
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
