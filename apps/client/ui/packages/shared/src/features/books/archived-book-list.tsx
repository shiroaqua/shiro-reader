import { useMemo, useState } from "react"
import {
  Info,
  LoaderCircle,
  RotateCcw,
  Trash,
  Trash2,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { EmptyState } from "@shiro/ui-shared/components/empty-state"
import { PageSection, PageToolbar } from "@shiro/ui-shared/components/page-layout"
import { SortMenu, type SortOrder } from "@shiro/ui-shared/components/sort-menu"
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@shiro/ui-shared/components/ui/alert-dialog"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Checkbox } from "@shiro/ui-shared/components/ui/checkbox"
import { Label } from "@shiro/ui-shared/components/ui/label"
import { Skeleton } from "@shiro/ui-shared/components/ui/skeleton"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { GroupCover } from "@shiro/ui-shared/features/books/group-cover"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { formatBookDate } from "@shiro/ui-shared/lib/format"
import { formatGroupContentsSummary } from "@shiro/ui-shared/lib/group-tree"
import { formatCountMessage, useTranslation } from "@shiro/ui-shared/lib/i18n"
import type {
  ArchivedBookItem,
  ArchivedGroupItem,
  ArchivedItem,
  UUID,
} from "@shiro/ui-shared/lib/types"
import { getRegionItemKey, useLibraryRegion } from "@shiro/ui-shared/region"
import { cn } from "cn"

type SortField = "title" | "archived_at"
type ArchiveSort = { field: SortField; order: SortOrder }

const DEFAULT_SORT: ArchiveSort = { field: "archived_at", order: "desc" }

const getArchivedItemName = (item: ArchivedItem) =>
  item.kind === "book" ? item.title : item.name

const compareArchivedAt = (a: ArchivedItem, b: ArchivedItem) =>
  (Date.parse(a.archived_at) || 0) - (Date.parse(b.archived_at) || 0)

function sortArchivedItems(
  items: readonly ArchivedItem[],
  sort: ArchiveSort,
  locale: string
): ArchivedItem[] {
  const collator = new Intl.Collator(locale, {
    numeric: true,
    sensitivity: "base",
  })
  const direction = sort.order === "asc" ? 1 : -1
  const compare =
    sort.field === "title"
      ? (a: ArchivedItem, b: ArchivedItem) =>
          direction *
            collator.compare(getArchivedItemName(a), getArchivedItemName(b)) ||
          compareArchivedAt(b, a)
      : (a: ArchivedItem, b: ArchivedItem) =>
          direction * compareArchivedAt(a, b) ||
          collator.compare(getArchivedItemName(a), getArchivedItemName(b))
  return [...items].sort(compare)
}

function partitionArchivedItems(items: readonly ArchivedItem[]): {
  bookIds: UUID[]
  groupIds: UUID[]
} {
  const bookIds: UUID[] = []
  const groupIds: UUID[] = []
  for (const item of items) {
    if (item.kind === "book") bookIds.push(item.id)
    else groupIds.push(item.id)
  }
  return { bookIds, groupIds }
}

export interface ArchivedBookListProps {
  readonly onBooksPurged?: ((ids: string[]) => void) | undefined
  readonly onBeforePurge?: ((bookIds: readonly UUID[]) => void | Promise<void>) | undefined
  readonly onPurgeBookIds?: ((bookIds: readonly UUID[]) => void) | undefined
}

export function ArchivedBookList({
  onBooksPurged,
  onBeforePurge,
  onPurgeBookIds,
}: ArchivedBookListProps = {}) {
  const { t, locale } = useTranslation()
  const [selectedDraft, setSelectedDraft] = useState<ReadonlySet<string>>(
    () => new Set()
  )
  const [sort, setSort] = useState<ArchiveSort>(DEFAULT_SORT)
  const [purgeConfirmOpen, setPurgeConfirmOpen] = useState(false)
  const [itemsToPurge, setItemsToPurge] = useState<readonly ArchivedItem[]>([])
  const [isRestoring, setIsRestoring] = useState(false)
  const [isPurging, setIsPurging] = useState(false)

  const archivedRegion = useLibraryRegion({ kind: "archived_items" })
  const archivedItems = archivedRegion.data
  const isPending = archivedRegion.isLoading

  const sortedArchivedItems = useMemo(
    () => (archivedItems ? sortArchivedItems(archivedItems, sort, locale) : []),
    [archivedItems, sort, locale]
  )
  const itemByKey = useMemo(() => {
    const map = new Map<string, ArchivedItem>()
    for (const item of sortedArchivedItems) {
      map.set(getRegionItemKey("archived_items", item), item)
    }
    return map
  }, [sortedArchivedItems])
  const validArchivedKeys = useMemo(
    () => new Set(itemByKey.keys()),
    [itemByKey]
  )
  const selectedKeys = useMemo(
    () => new Set([...selectedDraft].filter((key) => validArchivedKeys.has(key))),
    [selectedDraft, validArchivedKeys]
  )
  if (archivedRegion.isReady && selectedKeys.size !== selectedDraft.size) {
    setSelectedDraft(selectedKeys)
  }

  const runRestore = async (items: readonly ArchivedItem[]) => {
    if (items.length === 0 || isRestoring || isPurging) return
    const { bookIds, groupIds } = partitionArchivedItems(items)
    setIsRestoring(true)
    try {
      const operations: Promise<void>[] = []
      if (bookIds.length > 0) {
        operations.push(
          library.bookshelf.archive.restoreBatch(bookIds, createCommandId())
        )
      }
      if (groupIds.length > 0) {
        operations.push(
          library.bookshelf.archive.restoreGroupsBatch(
            groupIds,
            createCommandId()
          )
        )
      }
      await Promise.allSettled(operations)
    } finally {
      setIsRestoring(false)
    }
  }

  const runPurge = async (items: readonly ArchivedItem[]) => {
    if (items.length === 0 || isPurging || isRestoring) return
    const { bookIds, groupIds } = partitionArchivedItems(items)
    setIsPurging(true)
    try {
      const purgedKeys = new Set<string>()
      let anyFailed = false

      const tasks: Promise<void>[] = []
      if (bookIds.length > 0) {
        tasks.push(
          (async () => {
            try {
              await onBeforePurge?.(bookIds)
              await library.bookshelf.archive.purgeBatch(
                bookIds,
                createCommandId()
              )
              onBooksPurged?.(bookIds)
              onPurgeBookIds?.(bookIds)
              for (const id of bookIds) purgedKeys.add(`book:${id}`)
            } catch {
              anyFailed = true
            }
          })()
        )
      }
      if (groupIds.length > 0) {
        tasks.push(
          library.bookshelf.archive
            .purgeGroupsBatch(groupIds, createCommandId())
            .then(
              () => {
                for (const id of groupIds) purgedKeys.add(`group:${id}`)
              },
              () => {
                anyFailed = true
              }
            )
        )
      }

      await Promise.all(tasks)

      if (purgedKeys.size > 0) {
        setSelectedDraft(
          (selected) =>
            new Set([...selected].filter((key) => !purgedKeys.has(key)))
        )
      }
      if (!anyFailed) {
        setPurgeConfirmOpen(false)
        setItemsToPurge([])
      }
    } finally {
      setIsPurging(false)
    }
  }

  const handleSelectAll = (checked: boolean) => {
    if (checked && sortedArchivedItems.length > 0) {
      setSelectedDraft(new Set(validArchivedKeys))
    } else {
      setSelectedDraft(new Set())
    }
  }

  const handleSelectItem = (key: string, checked: boolean) => {
    const newSelected = new Set(selectedKeys)
    if (checked) {
      newSelected.add(key)
    } else {
      newSelected.delete(key)
    }
    setSelectedDraft(newSelected)
  }

  const getSelectedItems = (): ArchivedItem[] => {
    const items: ArchivedItem[] = []
    for (const key of selectedKeys) {
      const item = itemByKey.get(key)
      if (item) items.push(item)
    }
    return items
  }

  const handleRestoreSelected = () => {
    const items = getSelectedItems()
    if (items.length > 0) {
      void runRestore(items)
    }
  }

  const handlePurge = (item: ArchivedItem) => {
    setItemsToPurge([item])
    setPurgeConfirmOpen(true)
  }

  const handlePurgeSelected = () => {
    const items = getSelectedItems()
    if (items.length === 0) return
    setItemsToPurge(items)
    setPurgeConfirmOpen(true)
  }

  const confirmPurge = () => {
    if (itemsToPurge.length > 0) {
      void runPurge(itemsToPurge)
    }
  }

  const isAllSelected =
    !!archivedItems &&
    archivedItems.length > 0 &&
    selectedKeys.size === archivedItems.length
  const isSomeSelected = selectedKeys.size > 0 && !isAllSelected

  const singlePurgeItem = itemsToPurge.length === 1 ? itemsToPurge[0]! : null
  const hasGroupInPurgeSelection = itemsToPurge.some(
    (item) => item.kind === "group"
  )

  const purgeConfirmTitle = singlePurgeItem
    ? t(
        singlePurgeItem.kind === "group"
          ? "local.trash.permanently_delete_group_confirm_title"
          : "local.trash.permanently_delete_confirm_title"
      )
    : t(
        hasGroupInPurgeSelection
          ? "local.trash.permanently_delete_mixed_batch_confirm_title"
          : "local.trash.permanently_delete_batch_confirm_title"
      )

  const purgeConfirmDescription = singlePurgeItem
    ? singlePurgeItem.kind === "group"
      ? t(
          singlePurgeItem.child_group_count > 0 ||
            singlePurgeItem.book_count > 0
            ? "local.trash.permanently_delete_group_confirm_description"
            : "local.trash.permanently_delete_group_empty_confirm_description"
        ).replace("{name}", singlePurgeItem.name)
      : t("local.trash.permanently_delete_confirm_description").replace(
          "{title}",
          singlePurgeItem.title
        )
    : t(
        hasGroupInPurgeSelection
          ? "local.trash.permanently_delete_mixed_batch_confirm_description"
          : "local.trash.permanently_delete_batch_confirm_description"
      ).replace("{count}", String(itemsToPurge.length))

  return (
    <PageSection aria-label={t("local.dashboard.trash")}>
      <PageToolbar
        start={
          archivedItems &&
          archivedItems.length > 0 && (
            <Label className="cursor-pointer gap-2.5 font-normal text-muted-foreground">
              <Checkbox
                checked={isAllSelected}
                indeterminate={isSomeSelected}
                onCheckedChange={handleSelectAll}
                aria-label={t("local.trash.select_all")}
              />
              <span className="tabular-nums">
                {selectedKeys.size > 0
                  ? t("local.trash.selected_count").replace(
                      "{count}",
                      String(selectedKeys.size)
                    )
                  : formatCountMessage(
                      archivedItems.length,
                      "local.trash.count_one",
                      "local.trash.count",
                      t
                    )}
              </span>
            </Label>
          )
        }
        end={
          <>
            {selectedKeys.size > 0 && (
              <>
                <Button
                  type="button"
                  variant="soft"
                  size="sm"
                  onClick={handleRestoreSelected}
                  disabled={isRestoring || isPurging}
                  aria-busy={isRestoring}
                >
                  {isRestoring ? (
                    <LoaderCircle aria-hidden="true" className="animate-spin" />
                  ) : (
                    <RotateCcw aria-hidden="true" />
                  )}
                  {t("local.trash.restore_selected")}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  size="sm"
                  onClick={handlePurgeSelected}
                  disabled={isPurging || isRestoring}
                >
                  <Trash2 aria-hidden="true" />
                  {t("local.trash.permanently_delete_selected")}
                </Button>
              </>
            )}
            <SortMenu
              fields={[
                { value: "title", label: t("local.book.sort.title") },
                {
                  value: "archived_at",
                  label: t("local.trash.sort.deleted_date"),
                },
              ]}
              sort={sort}
              onChange={setSort}
            />
          </>
        }
      />

      <div
        role="note"
        className="flex items-start gap-2 rounded-xl border border-border/60 bg-muted/50 px-3 py-2 text-xs text-muted-foreground"
      >
        <Info aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
        <p>{t("local.archive.visibility_only_hint")}</p>
      </div>

      {isPending ? (
        <div
          aria-busy="true"
          aria-label={t("local.trash.loading")}
          className={LIST_CLASS_NAME}
        >
          {Array.from({ length: 5 }, (_, index) => (
            <div key={index} className={cn(ITEM_CLASS_NAME, "bg-card")}>
              <Skeleton className="size-4 shrink-0" />
              <Skeleton className="h-14 w-10.5 shrink-0 rounded-md" />
              <div className="min-w-0 flex-1 space-y-2">
                <Skeleton className="h-4 w-3/4" />
                <Skeleton className="h-3 w-1/4" />
              </div>
              <Skeleton className="h-7 w-16 shrink-0" />
            </div>
          ))}
        </div>
      ) : !archivedItems || archivedItems.length === 0 ? (
        <EmptyState
          icon={<Trash aria-hidden="true" />}
          title={t("local.trash.empty")}
          description={t("local.trash.empty_hint")}
        />
      ) : (
        <ul aria-label={t("local.trash.list")} className={LIST_CLASS_NAME}>
          {sortedArchivedItems.map((item) => {
            const key = getRegionItemKey("archived_items", item)
            return item.kind === "book" ? (
              <ArchivedBookListItem
                key={key}
                item={item}
                selected={selectedKeys.has(key)}
                onSelectChange={(checked) => handleSelectItem(key, checked)}
                onRestore={() => {
                  void runRestore([item])
                }}
                onPurge={() => handlePurge(item)}
                disabled={isRestoring || isPurging}
              />
            ) : (
              <ArchivedGroupListItem
                key={key}
                item={item}
                selected={selectedKeys.has(key)}
                onSelectChange={(checked) => handleSelectItem(key, checked)}
                onRestore={() => {
                  void runRestore([item])
                }}
                onPurge={() => handlePurge(item)}
                disabled={isRestoring || isPurging}
              />
            )
          })}
        </ul>
      )}

      <AlertDialog
        open={purgeConfirmOpen}
        onOpenChange={(open) => {
          if (!isPurging) {
            setPurgeConfirmOpen(open)
            if (!open) setItemsToPurge([])
          }
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{purgeConfirmTitle}</AlertDialogTitle>
            <AlertDialogDescription>
              {purgeConfirmDescription}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose
              disabled={isPurging}
              render={<Button variant="soft" />}
            >
              {t("local.common.cancel")}
            </AlertDialogClose>
            <Button
              variant="destructive"
              disabled={isPurging}
              aria-busy={isPurging}
              onClick={confirmPurge}
            >
              {isPurging && (
                <LoaderCircle aria-hidden="true" className="animate-spin" />
              )}
              {t("local.trash.permanently_delete")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </PageSection>
  )
}

const LIST_CLASS_NAME = "flex min-w-0 flex-col gap-2"

const ITEM_CLASS_NAME =
  "flex w-full min-w-0 items-center gap-2.5 overflow-hidden rounded-xl p-2.5 sm:gap-4 sm:p-3"

function ArchivedBookListItem({
  item,
  selected,
  onSelectChange,
  onRestore,
  onPurge,
  disabled,
}: {
  item: ArchivedBookItem
  selected: boolean
  onSelectChange: (checked: boolean) => void
  onRestore: () => void
  onPurge: () => void
  disabled: boolean
}) {
  const { t } = useTranslation()

  return (
    <li
      data-selected={selected || undefined}
      className={cn(
        ITEM_CLASS_NAME,
        "bg-card transition-colors hover:bg-accent/60 data-selected:bg-accent"
      )}
    >
      <Checkbox
        checked={selected}
        onCheckedChange={onSelectChange}
        aria-label={t("local.trash.select_item").replace("{title}", item.title)}
        disabled={disabled}
        className="shrink-0"
      />

      <BookCover
        bookId={item.id}
        className="h-14 w-10.5 shrink-0 rounded-md"
        iconClassName="size-5"
      />

      <div className="min-w-0 flex-1">
        <h3 title={item.title} className="truncate text-sm font-medium">
          {item.title}
        </h3>
        <p className="mt-1 truncate text-xs text-muted-foreground">
          {t("local.trash.deleted_at")}{" "}
          <time dateTime={item.archived_at} className="tabular-nums">
            {formatBookDate(item.archived_at)}
          </time>
        </p>
      </div>

      <ArchivedItemActions
        onRestore={onRestore}
        onPurge={onPurge}
        disabled={disabled}
      />
    </li>
  )
}

function ArchivedGroupListItem({
  item,
  selected,
  onSelectChange,
  onRestore,
  onPurge,
  disabled,
}: {
  item: ArchivedGroupItem
  selected: boolean
  onSelectChange: (checked: boolean) => void
  onRestore: () => void
  onPurge: () => void
  disabled: boolean
}) {
  const { t } = useTranslation()
  const contentsSummary =
    formatGroupContentsSummary(item.child_group_count, item.book_count, t) ??
    t("local.group.empty_contents")

  return (
    <li
      data-selected={selected || undefined}
      className={cn(
        ITEM_CLASS_NAME,
        "bg-card transition-colors hover:bg-accent/60 data-selected:bg-accent"
      )}
    >
      <Checkbox
        checked={selected}
        onCheckedChange={onSelectChange}
        aria-label={t("local.trash.select_group").replace("{name}", item.name)}
        disabled={disabled}
        className="shrink-0"
      />

      <GroupCover
        previewBookIds={item.preview_book_ids}
        className="h-14 w-10.5 shrink-0 rounded-md p-0.5"
        gridClassName="gap-0.5"
        coverClassName="rounded-xs"
        iconClassName="size-2.5"
      />

      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-1.5">
          <h3 title={item.name} className="truncate text-sm font-medium">
            {item.name}
          </h3>
          <Badge variant="muted" size="sm">
            {t("local.group.badge")}
          </Badge>
        </div>
        <p className="mt-1 truncate text-xs text-muted-foreground">
          {t("local.trash.deleted_at")}{" "}
          <time dateTime={item.archived_at} className="tabular-nums">
            {formatBookDate(item.archived_at)}
          </time>
          {" · "}
          <span>{contentsSummary}</span>
        </p>
      </div>

      <ArchivedItemActions
        onRestore={onRestore}
        onPurge={onPurge}
        disabled={disabled}
      />
    </li>
  )
}

function ArchivedItemActions({
  onRestore,
  onPurge,
  disabled,
}: {
  onRestore: () => void
  onPurge: () => void
  disabled: boolean
}) {
  const { t } = useTranslation()

  return (
    <div className="flex shrink-0 items-center gap-1.5">
      <Button
        type="button"
        variant="soft"
        size="sm"
        className="px-2 sm:px-2.5"
        onClick={onRestore}
        disabled={disabled}
        title={t("local.trash.restore")}
        aria-label={t("local.trash.restore")}
      >
        <RotateCcw aria-hidden="true" />
        <span className="hidden sm:inline">{t("local.trash.restore")}</span>
      </Button>
      <Button
        type="button"
        variant="destructive"
        size="icon-sm"
        onClick={onPurge}
        disabled={disabled}
        title={t("local.trash.permanently_delete")}
        aria-label={t("local.trash.permanently_delete")}
      >
        <Trash2 aria-hidden="true" />
      </Button>
    </div>
  )
}
