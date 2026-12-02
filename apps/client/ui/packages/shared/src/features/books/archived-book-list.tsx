import { useMemo, useState } from "react"
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import {
  CircleAlert,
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
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Checkbox } from "@shiro/ui-shared/components/ui/checkbox"
import { Skeleton } from "@shiro/ui-shared/components/ui/skeleton"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { formatBookDate } from "@shiro/ui-shared/lib/format"
import { formatCountMessage, useTranslation } from "@shiro/ui-shared/lib/i18n"
import {
  archivedBooksQueryKey,
  booksQueryKey,
} from "@shiro/ui-shared/lib/query-keys"
import type { ArchivedBook } from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

type SortField = "title" | "archived_at"
type ArchiveSort = { field: SortField; order: SortOrder }

const DEFAULT_SORT: ArchiveSort = { field: "archived_at", order: "desc" }

const compareArchivedAt = (a: ArchivedBook, b: ArchivedBook) =>
  (Date.parse(a.archived_at) || 0) - (Date.parse(b.archived_at) || 0)

function sortArchivedBooks(
  books: readonly ArchivedBook[],
  sort: ArchiveSort,
  locale: string
): ArchivedBook[] {
  const collator = new Intl.Collator(locale, {
    numeric: true,
    sensitivity: "base",
  })
  const direction = sort.order === "asc" ? 1 : -1
  const compare =
    sort.field === "title"
      ? (a: ArchivedBook, b: ArchivedBook) =>
          direction * collator.compare(a.title, b.title) ||
          compareArchivedAt(b, a)
      : (a: ArchivedBook, b: ArchivedBook) =>
          direction * compareArchivedAt(a, b) ||
          collator.compare(a.title, b.title)
  return [...books].sort(compare)
}

export interface ArchivedBookListProps {
  readonly onBooksPurged?: ((ids: string[]) => void) | undefined
}

export function ArchivedBookList({
  onBooksPurged,
}: ArchivedBookListProps = {}) {
  const { t, locale } = useTranslation()
  const queryClient = useQueryClient()
  const [selectedDraft, setSelectedDraft] = useState<ReadonlySet<string>>(
    () => new Set()
  )
  const [sort, setSort] = useState<ArchiveSort>(DEFAULT_SORT)
  const [purgeConfirmOpen, setPurgeConfirmOpen] = useState(false)
  const [itemToPurge, setItemToPurge] = useState<ArchivedBook | null>(null)
  const [idsToPurge, setIdsToPurge] = useState<string[]>([])

  const {
    data: archivedBooks,
    isPending,
    isError,
    isFetching,
    refetch,
  } = useQuery<ArchivedBook[]>({
    queryKey: archivedBooksQueryKey,
    queryFn: () => library.bookshelf.archive.list(),
  })

  const sortedArchivedBooks = useMemo(
    () => (archivedBooks ? sortArchivedBooks(archivedBooks, sort, locale) : []),
    [archivedBooks, sort, locale]
  )
  const validArchivedIds = useMemo(
    () => new Set(sortedArchivedBooks.map((item) => item.id)),
    [sortedArchivedBooks]
  )
  const selectedIds = useMemo(
    () => new Set([...selectedDraft].filter((id) => validArchivedIds.has(id))),
    [selectedDraft, validArchivedIds]
  )

  const updateArchive = (
    update: (books: ArchivedBook[]) => ArchivedBook[]
  ) =>
    queryClient.setQueryData<ArchivedBook[]>(
      archivedBooksQueryKey,
      (books) => books && update(books)
    )

  const restoreMutation = useMutation({
    mutationFn: (ids: string[]) => library.bookshelf.archive.restoreBatch(ids),
    onSuccess: ({ restoredIds }) => {
      if (restoredIds.length === 0) return
      const restored = new Set(restoredIds)
      updateArchive((current) =>
        current.filter((item) => !restored.has(item.id))
      )
      setSelectedDraft(
        (selected) => new Set([...selected].filter((id) => !restored.has(id)))
      )
    },
    onSettled: () =>
      Promise.all([
        queryClient.invalidateQueries({ queryKey: archivedBooksQueryKey }),
        queryClient.invalidateQueries({ queryKey: booksQueryKey }),
      ]),
  })

  const purgeMutation = useMutation({
    mutationFn: (ids: string[]) => library.bookshelf.archive.purgeBatch(ids),
    onSuccess: (_, ids) => {
      onBooksPurged?.(ids)
      const purged = new Set(ids)
      updateArchive((current) =>
        current.filter((item) => !purged.has(item.id))
      )
      setSelectedDraft(
        (selected) => new Set([...selected].filter((id) => !purged.has(id)))
      )
      setPurgeConfirmOpen(false)
      setItemToPurge(null)
      setIdsToPurge([])
    },
    onSettled: () =>
      queryClient.invalidateQueries({ queryKey: archivedBooksQueryKey }),
  })

  const handleSelectAll = (checked: boolean) => {
    if (checked && archivedBooks) {
      setSelectedDraft(new Set(archivedBooks.map((item) => item.id)))
    } else {
      setSelectedDraft(new Set())
    }
  }

  const handleSelectItem = (id: string, checked: boolean) => {
    const newSelected = new Set(selectedIds)
    if (checked) {
      newSelected.add(id)
    } else {
      newSelected.delete(id)
    }
    setSelectedDraft(newSelected)
  }

  const handleRestoreSelected = () => {
    if (selectedIds.size > 0) {
      restoreMutation.mutate(Array.from(selectedIds))
    }
  }

  const handlePurge = (item: ArchivedBook) => {
    setItemToPurge(item)
    setIdsToPurge([item.id])
    setPurgeConfirmOpen(true)
  }

  const handlePurgeSelected = () => {
    const ids = Array.from(selectedIds)
    setItemToPurge(
      ids.length === 1
        ? (archivedBooks?.find((item) => item.id === ids[0]) ?? null)
        : null
    )
    setIdsToPurge(ids)
    setPurgeConfirmOpen(true)
  }

  const singlePurgeItem =
    itemToPurge ??
    (idsToPurge.length === 1
      ? (archivedBooks?.find((item) => item.id === idsToPurge[0]) ?? null)
      : null)

  const confirmPurge = () => {
    if (idsToPurge.length > 0) {
      purgeMutation.mutate(idsToPurge)
    }
  }

  const isAllSelected =
    !!archivedBooks &&
    archivedBooks.length > 0 &&
    selectedIds.size === archivedBooks.length
  const isSomeSelected = selectedIds.size > 0 && !isAllSelected

  return (
    <PageSection aria-label={t("local.dashboard.trash")}>
      <PageToolbar
        start={
          archivedBooks &&
          archivedBooks.length > 0 && (
            <label className="flex cursor-pointer items-center gap-2.5 select-none">
              <Checkbox
                checked={isAllSelected}
                indeterminate={isSomeSelected}
                onCheckedChange={handleSelectAll}
                aria-label={t("local.trash.select_all")}
              />
              <span className="tabular-nums">
                {selectedIds.size > 0
                  ? t("local.trash.selected_count").replace(
                      "{count}",
                      String(selectedIds.size)
                    )
                  : formatCountMessage(
                      archivedBooks.length,
                      "local.trash.count_one",
                      "local.trash.count",
                      t
                    )}
              </span>
            </label>
          )
        }
        end={
          <>
            {selectedIds.size > 0 && (
              <>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={handleRestoreSelected}
                  disabled={restoreMutation.isPending || purgeMutation.isPending}
                  aria-busy={restoreMutation.isPending}
                >
                  {restoreMutation.isPending ? (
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
                  disabled={purgeMutation.isPending || restoreMutation.isPending}
                >
                  <Trash2 aria-hidden="true" />
                  {t("local.trash.permanently_delete_selected")}
                </Button>
              </>
            )}
            <SortMenu
              fields={[
                { value: "title", label: t("local.book.sort.title") },
                { value: "archived_at", label: t("local.trash.sort.deleted_date") },
              ]}
              sort={sort}
              onChange={setSort}
            />
          </>
        }
      />

      {isPending ? (
        <div
          aria-busy="true"
          aria-label={t("local.trash.loading")}
          className={LIST_CLASS_NAME}
        >
          {Array.from({ length: 5 }, (_, index) => (
            <div key={index} className={cn(ITEM_CLASS_NAME, "bg-card")}>
              <Skeleton className="size-4 shrink-0" />
              <Skeleton className="h-14 w-[42px] shrink-0 rounded-md" />
              <div className="min-w-0 flex-1 space-y-2">
                <Skeleton className="h-4 w-3/4" />
                <Skeleton className="h-3 w-1/4" />
              </div>
              <Skeleton className="h-7 w-16 shrink-0" />
            </div>
          ))}
        </div>
      ) : isError ? (
        <EmptyState
          tone="destructive"
          icon={<CircleAlert aria-hidden="true" />}
          title={t("local.trash.load_failed")}
          action={
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={isFetching}
              onClick={() => void refetch()}
            >
              <RotateCcw aria-hidden="true" />
              {t("local.common.retry")}
            </Button>
          }
        />
      ) : archivedBooks.length === 0 ? (
        <EmptyState
          icon={<Trash aria-hidden="true" />}
          title={t("local.trash.empty")}
          description={t("local.trash.empty_hint")}
        />
      ) : (
        <ul aria-label={t("local.trash.list")} className={LIST_CLASS_NAME}>
          {sortedArchivedBooks.map((item) => (
            <ArchivedBookListItem
              key={item.id}
              item={item}
              selected={selectedIds.has(item.id)}
              onSelectChange={(checked) => handleSelectItem(item.id, checked)}
              onRestore={() => restoreMutation.mutate([item.id])}
              onPurge={() => handlePurge(item)}
              disabled={restoreMutation.isPending || purgeMutation.isPending}
            />
          ))}
        </ul>
      )}

      <AlertDialog
        open={purgeConfirmOpen}
        onOpenChange={(open) => {
          if (!purgeMutation.isPending) {
            setPurgeConfirmOpen(open)
            if (!open) setItemToPurge(null)
            if (!open) setIdsToPurge([])
          }
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t(idsToPurge.length > 1
                ? "local.trash.permanently_delete_batch_confirm_title"
                : "local.trash.permanently_delete_confirm_title")}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {idsToPurge.length > 1
                ? t("local.trash.permanently_delete_batch_confirm_description").replace(
                    "{count}",
                    String(idsToPurge.length)
                  )
                : t("local.trash.permanently_delete_confirm_description").replace(
                    "{title}",
                    singlePurgeItem?.title ?? ""
                  )}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose
              disabled={purgeMutation.isPending}
              render={<Button variant="outline" />}
            >
              {t("local.common.cancel")}
            </AlertDialogClose>
            <Button
              variant="destructive"
              disabled={purgeMutation.isPending}
              aria-busy={purgeMutation.isPending}
              onClick={confirmPurge}
            >
              {purgeMutation.isPending && (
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
  "flex w-full min-w-0 items-center gap-2.5 overflow-hidden rounded-xl border p-2.5 sm:gap-4 sm:p-3"

function ArchivedBookListItem({
  item,
  selected,
  onSelectChange,
  onRestore,
  onPurge,
  disabled,
}: {
  item: ArchivedBook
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
        "bg-card transition-colors hover:bg-accent/50 data-selected:bg-accent"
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
        className="h-14 w-[42px] shrink-0 rounded-md"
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

      <div className="flex shrink-0 items-center gap-1.5">
        <Button
          type="button"
          variant="outline"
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
    </li>
  )
}
