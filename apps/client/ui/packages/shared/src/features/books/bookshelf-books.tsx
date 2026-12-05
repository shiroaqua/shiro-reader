import { useCallback, useEffect, useMemo, useState } from "react"
import { createPortal } from "react-dom"
import {
  CheckCheck,
  FolderInput,
  FolderPlus,
  LibraryBig,
  LoaderCircle,
  SearchX,
  Tag,
  Trash2,
  X,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { EmptyState } from "@shiro/ui-shared/components/empty-state"
import { PageSection, PageToolbar } from "@shiro/ui-shared/components/page-layout"
import { SortMenu } from "@shiro/ui-shared/components/sort-menu"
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
import { Skeleton } from "@shiro/ui-shared/components/ui/skeleton"
import { BookCard } from "@shiro/ui-shared/features/books/book-card"
import { ActiveSearchFilters } from "@shiro/ui-shared/features/books/book-search"
import { GroupCard } from "@shiro/ui-shared/features/books/group-card"
import {
  ArchiveGroupDialog,
  CreateGroupDialog,
  DissolveGroupDialog,
  MoveBooksToGroupDialog,
  MoveGroupDialog,
} from "@shiro/ui-shared/features/books/group-dialogs"
import { ImportBookButton } from "@shiro/ui-shared/features/books/import-book-button"
import { useBookTagIndex } from "@shiro/ui-shared/features/books/use-book-tag-index"
import { useBookshelfDrag } from "@shiro/ui-shared/features/books/use-bookshelf-drag"
import { BatchBookTagDialog } from "@shiro/ui-shared/features/tags/book-tag-dialog"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import { BACK_PRIORITY } from "@shiro/ui-shared/lib/back-navigation"
import {
  matchesBookSearch,
  parseBookSearch,
  removeSegment,
  removeTagSegments,
  tokenizeBookSearch,
  type TagSegment,
} from "@shiro/ui-shared/lib/book-search"
import {
  loadBookSort,
  saveBookSort,
  sortBooks,
  type BookSort,
} from "@shiro/ui-shared/lib/book-sort"
import {
  buildGroupSummaries,
  collectGroupSubtreeIds,
  collectScopeGroupIds,
  getDirectChildGroups,
  getGroupPath,
  sortGroups,
  type GroupSummary,
} from "@shiro/ui-shared/lib/group-tree"
import { formatCountMessage, useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book, GroupTreeNode } from "@shiro/ui-shared/lib/types"
import { useLibraryRegion } from "@shiro/ui-shared/region"

type SelectionAnchor = {
  id: string
  action: "select" | "deselect"
}

type MoveBooksTarget = {
  readonly books: readonly Book[]
  readonly clearSelectionOnSuccess: boolean
}

const EMPTY_GROUPS: GroupTreeNode[] = []

const EMPTY_GROUP_SUMMARY: GroupSummary = {
  directBookCount: 0,
  totalBookCount: 0,
  childGroupCount: 0,
  totalSubgroupCount: 0,
  previewBookIds: [],
}

export function BookshelfBooks({
  headerOverlay = null,
  search = "",
  onSearchChange,
  onSearchTag,
  currentGroupId,
  onCurrentGroupIdChange,
  onOpenBook,
  onOpenBookInNewWindow,
  onBooksArchived,
}: {
  headerOverlay?: HTMLElement | null
  search?: string
  onSearchChange?: (search: string) => void
  onSearchTag?: ((query: string) => void) | undefined
  currentGroupId?: string | null | undefined
  onCurrentGroupIdChange?: ((groupId: string | null) => void) | undefined
  onOpenBook?: ((book: Book) => void) | undefined
  onOpenBookInNewWindow?: ((book: Book) => void) | undefined
  onBooksArchived?: ((bookIds: readonly string[]) => void) | undefined
}) {
  const { t, locale } = useTranslation()
  const bookshelfRegion = useLibraryRegion({ kind: "bookshelf" })
  const groupTreeRegion = useLibraryRegion({ kind: "group_tree" })
  useLibraryRegion({ kind: "tag_tree" })

  const [internalGroupId, setInternalGroupId] = useState<string | null>(null)
  const rawGroupId =
    currentGroupId !== undefined ? currentGroupId : internalGroupId
  const setActiveGroupId = useCallback(
    (next: string | null) => {
      if (onCurrentGroupIdChange) onCurrentGroupIdChange(next)
      else setInternalGroupId(next)
    },
    [onCurrentGroupIdChange]
  )

  const books = bookshelfRegion.data
  const groupTree = groupTreeRegion.data ?? EMPTY_GROUPS
  const isPending = bookshelfRegion.isLoading || groupTreeRegion.isLoading
  const [sort, setSort] = useState<BookSort>(loadBookSort)
  const sortedBooks = useMemo(
    () => (books ? sortBooks(books, sort, locale) : []),
    [books, sort, locale]
  )

  const rawPath = useMemo(
    () => (rawGroupId ? getGroupPath(groupTree, rawGroupId) : []),
    [groupTree, rawGroupId]
  )
  const isGroupMissing =
    groupTreeRegion.isReady && rawGroupId !== null && rawPath.length === 0
  const activeGroupId = isGroupMissing ? null : rawGroupId
  const currentPath = isGroupMissing ? EMPTY_GROUPS : rawPath
  const currentGroup = currentPath[currentPath.length - 1] ?? null

  if (currentGroupId === undefined && isGroupMissing) {
    setInternalGroupId(null)
  }

  useEffect(() => {
    if (currentGroupId !== undefined && isGroupMissing) {
      onCurrentGroupIdChange?.(null)
    }
  }, [currentGroupId, isGroupMissing, onCurrentGroupIdChange])

  const groupSummaries = useMemo(
    () => buildGroupSummaries(groupTree, sortedBooks),
    [groupTree, sortedBooks]
  )
  const scopeGroupIds = useMemo(
    () => collectScopeGroupIds(groupTree, activeGroupId),
    [groupTree, activeGroupId]
  )
  const scopedBooks = useMemo(
    () =>
      activeGroupId === null
        ? sortedBooks
        : sortedBooks.filter(
            (book) =>
              book.group_id !== null &&
              scopeGroupIds !== null &&
              scopeGroupIds.has(book.group_id)
          ),
    [sortedBooks, activeGroupId, scopeGroupIds]
  )
  const directChildGroups = useMemo(
    () =>
      sortGroups(getDirectChildGroups(groupTree, activeGroupId), sort, locale),
    [groupTree, activeGroupId, sort, locale]
  )
  const directBooks = useMemo(
    () => sortedBooks.filter((book) => book.group_id === activeGroupId),
    [sortedBooks, activeGroupId]
  )

  const parsedSearch = useMemo(() => parseBookSearch(search), [search])
  const isSearching = !parsedSearch.isEmpty
  const {
    index: tagIndex,
    isLoading: isTagIndexLoading,
  } = useBookTagIndex(parsedSearch.tagFilters.length > 0, activeGroupId)
  const visibleBooks = useMemo(
    () =>
      isSearching
        ? scopedBooks.filter((book) =>
            matchesBookSearch(book, parsedSearch, tagIndex)
          )
        : directBooks,
    [isSearching, scopedBooks, directBooks, parsedSearch, tagIndex]
  )
  const activeTagSegments = useMemo(
    () =>
      tokenizeBookSearch(search).filter(
        (segment): segment is TagSegment =>
          segment.kind === "tag" && segment.complete
      ),
    [search]
  )

  const [selectionState, setSelectionState] = useState<{
    search: string
    groupId: string | null
    ids: ReadonlySet<string>
  }>(() => ({ search, groupId: activeGroupId, ids: EMPTY_ID_SET }))
  const selectedDraft =
    selectionState.search === search && selectionState.groupId === activeGroupId
      ? selectionState.ids
      : EMPTY_ID_SET
  const setSelectedDraft = (ids: ReadonlySet<string>) =>
    setSelectionState({ search, groupId: activeGroupId, ids })

  const [anchor, setAnchor] = useState<SelectionAnchor | null>(null)
  const [hoveredBookId, setHoveredBookId] = useState<string | null>(null)
  const [shiftPressed, setShiftPressed] = useState(false)
  const [batchTagOpen, setBatchTagOpen] = useState(false)
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  const [createGroupOpen, setCreateGroupOpen] = useState(false)
  const [moveGroupTarget, setMoveGroupTarget] = useState<GroupTreeNode | null>(
    null
  )
  const [dissolveGroupTarget, setDissolveGroupTarget] =
    useState<GroupTreeNode | null>(null)
  const [archiveGroupTarget, setArchiveGroupTarget] =
    useState<GroupTreeNode | null>(null)
  const [moveBooksTarget, setMoveBooksTarget] =
    useState<MoveBooksTarget | null>(null)

  const validBookIds = useMemo(
    () => new Set(visibleBooks.map((book) => book.id)),
    [visibleBooks]
  )
  const selectedIds = useMemo(
    () => new Set([...selectedDraft].filter((id) => validBookIds.has(id))),
    [selectedDraft, validBookIds]
  )
  const selectedBooks = useMemo(
    () => visibleBooks.filter((book) => selectedIds.has(book.id)),
    [visibleBooks, selectedIds]
  )
  const selectedBookIds = useMemo(
    () => selectedBooks.map((book) => book.id),
    [selectedBooks]
  )
  const isSelectionMode = selectedIds.size > 0
  const isAllSelected =
    visibleBooks.length > 0 && selectedIds.size === visibleBooks.length

  const clearSelection = () => {
    setSelectedDraft(new Set())
    setAnchor(null)
    setHoveredBookId(null)
    setShiftPressed(false)
  }
  useBackHandler(isSelectionMode, BACK_PRIORITY.selection, clearSelection)
  useBackHandler(
    activeGroupId !== null,
    BACK_PRIORITY.groupNavigation,
    () => {
      setActiveGroupId(currentGroup?.parent_id ?? null)
    }
  )

  const toggleSelectAll = () => {
    if (isAllSelected) {
      clearSelection()
    } else {
      setSelectedDraft(new Set(visibleBooks.map((book) => book.id)))
      setAnchor(null)
    }
  }

  const toggleSelectBook = (bookId: string, shiftKey: boolean) => {
    if (shiftKey && isSelectionMode && anchor) {
      const anchorIndex = visibleBooks.findIndex((book) => book.id === anchor.id)
      const targetIndex = visibleBooks.findIndex((book) => book.id === bookId)
      if (anchorIndex !== -1 && targetIndex !== -1) {
        const start = Math.min(anchorIndex, targetIndex)
        const end = Math.max(anchorIndex, targetIndex)
        const next = new Set(selectedIds)
        for (let index = start; index <= end; index += 1) {
          const id = visibleBooks[index]!.id
          if (anchor.action === "select") next.add(id)
          else next.delete(id)
        }
        setSelectedDraft(next)
        setAnchor(
          next.size > 0 ? { id: bookId, action: anchor.action } : null
        )
        if (next.size === 0) {
          setHoveredBookId(null)
          setShiftPressed(false)
        }
        return
      }
    }

    const willSelect = !selectedIds.has(bookId)
    const next = new Set(selectedIds)
    if (willSelect) next.add(bookId)
    else next.delete(bookId)
    setSelectedDraft(next)
    setAnchor(
      next.size > 0
        ? { id: bookId, action: willSelect ? "select" : "deselect" }
        : null
    )
    if (next.size === 0) {
      setHoveredBookId(null)
      setShiftPressed(false)
    }
  }

  const previewRange = useMemo(() => {
    if (!isSelectionMode || !shiftPressed || !anchor || !hoveredBookId) {
      return null
    }
    const anchorIndex = visibleBooks.findIndex((book) => book.id === anchor.id)
    const hoverIndex = visibleBooks.findIndex(
      (book) => book.id === hoveredBookId
    )
    if (anchorIndex === -1 || hoverIndex === -1) return null
    const start = Math.min(anchorIndex, hoverIndex)
    const end = Math.max(anchorIndex, hoverIndex)
    const ids = new Set<string>()
    for (let index = start; index <= end; index += 1) {
      ids.add(visibleBooks[index]!.id)
    }
    return { ids, action: anchor.action }
  }, [isSelectionMode, shiftPressed, anchor, hoveredBookId, visibleBooks])

  useEffect(() => {
    if (!isSelectionMode) return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Shift") setShiftPressed(true)
      if (
        batchTagOpen ||
        batchDeleteOpen ||
        moveBooksTarget !== null ||
        event.defaultPrevented
      ) {
        return
      }
      if (isEditableTarget(event.target) || hasOpenOverlay()) return
      if (event.key === "Escape") {
        event.preventDefault()
        setSelectionState({
          search,
          groupId: activeGroupId,
          ids: EMPTY_ID_SET,
        })
        setAnchor(null)
        setHoveredBookId(null)
        setShiftPressed(false)
      } else if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "a"
      ) {
        event.preventDefault()
        setSelectionState({
          search,
          groupId: activeGroupId,
          ids: new Set(visibleBooks.map((book) => book.id)),
        })
        setAnchor(null)
      }
    }
    const handleKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Shift") setShiftPressed(false)
    }
    const handleBlur = () => setShiftPressed(false)
    window.addEventListener("keydown", handleKeyDown)
    window.addEventListener("keyup", handleKeyUp)
    window.addEventListener("blur", handleBlur)
    return () => {
      window.removeEventListener("keydown", handleKeyDown)
      window.removeEventListener("keyup", handleKeyUp)
      window.removeEventListener("blur", handleBlur)
    }
  }, [
    isSelectionMode,
    batchTagOpen,
    batchDeleteOpen,
    moveBooksTarget,
    visibleBooks,
    search,
    activeGroupId,
  ])

  const [isBatchDeleting, setIsBatchDeleting] = useState(false)
  const [isDragMoving, setIsDragMoving] = useState(false)

  const handleBatchDelete = async (ids: string[]) => {
    if (ids.length === 0 || isBatchDeleting) return
    setIsBatchDeleting(true)
    try {
      await library.bookshelf.book.archiveBatch(ids)
      clearSelection()
      setBatchDeleteOpen(false)
      onBooksArchived?.(ids)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsBatchDeleting(false)
    }
  }

  const handleDropBooks = async (
    bookIds: readonly string[],
    targetGroupId: string | null
  ) => {
    if (bookIds.length === 0 || isDragMoving) return
    setIsDragMoving(true)
    try {
      await library.bookshelf.book.moveBatchToGroup([...bookIds], targetGroupId)
      if (bookIds.some((id) => selectedIds.has(id))) {
        clearSelection()
      }
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsDragMoving(false)
    }
  }

  const handleDropGroup = async (
    groupId: string,
    targetParentId: string | null
  ) => {
    if (isDragMoving) return
    setIsDragMoving(true)
    try {
      await library.group.move(groupId, targetParentId)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsDragMoving(false)
    }
  }

  const { activeDrag, startDrag, consumeDragClick } = useBookshelfDrag({
    disabled: isBatchDeleting || isDragMoving,
    onDropBooks: (bookIds, targetGroupId) => {
      void handleDropBooks(bookIds, targetGroupId)
    },
    onDropGroup: (groupId, targetParentId) => {
      void handleDropGroup(groupId, targetParentId)
    },
  })

  const archiveSubtreeBookIds = useMemo(() => {
    if (!archiveGroupTarget || !books) return []
    const subtreeIds = new Set(collectGroupSubtreeIds(archiveGroupTarget))
    return books
      .filter(
        (book) => book.group_id !== null && subtreeIds.has(book.group_id)
      )
      .map((book) => book.id)
  }, [archiveGroupTarget, books])

  const changeSort = (next: BookSort) => {
    setSort(next)
    saveBookSort(next)
  }

  const hasCurrentContent =
    directChildGroups.length > 0 || directBooks.length > 0

  const searchSummaryNode = isSearching ? (
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <span className="flex items-center gap-1.5 tabular-nums">
        {isTagIndexLoading && (
          <LoaderCircle aria-hidden="true" className="size-3.5 animate-spin" />
        )}
        {t("local.search.result_count")
          .replace("{count}", String(visibleBooks.length))
          .replace("{total}", String(scopedBooks.length))}
      </span>
      <ActiveSearchFilters
        segments={activeTagSegments}
        index={tagIndex}
        onRemove={(segment) => onSearchChange?.(removeSegment(search, segment))}
        onClear={() => onSearchChange?.(removeTagSegments(search))}
      />
    </div>
  ) : null

  const toolbarStart = isSearching
    ? activeGroupId !== null || (books && books.length > 0)
      ? searchSummaryNode
      : null
    : activeGroupId === null &&
        directChildGroups.length === 0 &&
        directBooks.length > 0
      ? (
          <span className="tabular-nums">
            {formatCountMessage(
              directBooks.length,
              "local.book.count_one",
              "local.book.count",
              t
            )}
          </span>
        )
      : null

  return (
    <PageSection aria-label={t("local.dashboard.bookshelf")}>
      {isSelectionMode &&
        headerOverlay &&
        createPortal(
          <BookshelfSelectionBar
            selectedCount={selectedIds.size}
            isAllSelected={isAllSelected}
            disabled={isBatchDeleting}
            onClear={clearSelection}
            onToggleSelectAll={toggleSelectAll}
            onTag={() => setBatchTagOpen(true)}
            onMoveToGroup={() =>
              setMoveBooksTarget({
                books: selectedBooks,
                clearSelectionOnSuccess: true,
              })
            }
            onDelete={() => {
              if (selectedBookIds.length === 1) {
                void handleBatchDelete(selectedBookIds)
              } else {
                setBatchDeleteOpen(true)
              }
            }}
          />,
          headerOverlay
        )}
      <PageToolbar
        start={toolbarStart}
        end={
          <>
            <Button
              type="button"
              variant="outline"
              size="icon-sm"
              aria-label={t("local.group.new")}
              title={t("local.group.new")}
              onClick={() => setCreateGroupOpen(true)}
            >
              <FolderPlus aria-hidden="true" />
            </Button>
            <SortMenu
              fields={[
                { value: "title", label: t("local.book.sort.title") },
                { value: "created_at", label: t("local.book.sort.created_at") },
                { value: "updated_at", label: t("local.book.sort.updated_at") },
              ]}
              sort={sort}
              onChange={changeSort}
            />
            <ImportBookButton iconOnly />
          </>
        }
      />
      {isPending ? (
        <div
          aria-busy="true"
          aria-label={t("local.book.loading")}
          className={GRID_CLASS_NAME}
        >
          {Array.from({ length: 8 }, (_, index) => (
            <div key={index} className="flex flex-col items-center gap-2">
              <Skeleton className="aspect-[5/7] w-full rounded-xl" />
              <Skeleton className="mt-1 h-4 w-3/4" />
            </div>
          ))}
        </div>
      ) : !isSearching && !hasCurrentContent ? (
        activeGroupId !== null ? (
          <EmptyState
            icon={<LibraryBig aria-hidden="true" />}
            title={t("local.group.empty")}
            description={t("local.group.empty_hint")}
            action={
              <Button
                type="button"
                size="sm"
                onClick={() => setCreateGroupOpen(true)}
              >
                <FolderPlus aria-hidden="true" />
                {t("local.group.new")}
              </Button>
            }
          />
        ) : (
          <EmptyState
            icon={<LibraryBig aria-hidden="true" />}
            title={t("local.book.empty")}
            description={t("local.book.empty_hint")}
            action={<ImportBookButton />}
          />
        )
      ) : isSearching && visibleBooks.length === 0 ? (
        <EmptyState
          icon={
            isTagIndexLoading ? (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            ) : (
              <SearchX aria-hidden="true" />
            )
          }
          title={
            isTagIndexLoading
              ? t("local.common.loading")
              : t("local.search.no_result")
          }
          description={
            isTagIndexLoading ? undefined : t("local.search.no_result_hint")
          }
          action={
            !isTagIndexLoading && (
              <div className="flex flex-wrap items-center justify-center gap-2">
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => onSearchChange?.("")}
                >
                  <X aria-hidden="true" />
                  {t("local.search.clear")}
                </Button>
                {activeGroupId !== null && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={() => setActiveGroupId(null)}
                  >
                    <LibraryBig aria-hidden="true" />
                    {t("local.group.back_to_root_search")}
                  </Button>
                )}
              </div>
            )
          }
        />
      ) : (
        <ul aria-label={t("local.book.list")} className={GRID_CLASS_NAME}>
          {!isSearching &&
            directChildGroups.map((group) => (
              <GroupCard
                key={`group:${group.id}`}
                group={group}
                summary={groupSummaries.get(group.id) ?? EMPTY_GROUP_SUMMARY}
                isSelectionMode={isSelectionMode}
                isDragged={
                  activeDrag?.kind === "group" &&
                  activeDrag.groupId === group.id
                }
                onOpenGroup={(id) => setActiveGroupId(id)}
                onRequestMove={setMoveGroupTarget}
                onRequestDissolve={setDissolveGroupTarget}
                onRequestArchive={setArchiveGroupTarget}
                consumeDragClick={consumeDragClick}
                onDragPointerDown={(event) => {
                  if (isSelectionMode) return
                  startDrag(
                    {
                      kind: "group",
                      groupId: group.id,
                      currentParentId: group.parent_id,
                      descendantIds: new Set(collectGroupSubtreeIds(group)),
                      label: group.name,
                    },
                    event
                  )
                }}
              />
            ))}
          {visibleBooks.map((book) => (
            <BookCard
              key={book.id}
              book={book}
              selected={selectedIds.has(book.id)}
              isSelectionMode={isSelectionMode}
              selectionPreview={
                previewRange?.ids.has(book.id) ? previewRange.action : null
              }
              isDragged={
                activeDrag?.kind === "books" &&
                activeDrag.bookIds.includes(book.id)
              }
              onToggleSelect={(shiftKey) => toggleSelectBook(book.id, shiftKey)}
              onHoverChange={
                isSelectionMode
                  ? (hovering) => {
                      if (hovering) setHoveredBookId(book.id)
                      else
                        setHoveredBookId((current) =>
                          current === book.id ? null : current
                        )
                    }
                  : undefined
              }
              onOpenBook={onOpenBook}
              onOpenBookInNewWindow={onOpenBookInNewWindow}
              onBooksArchived={onBooksArchived}
              onSearchTag={onSearchTag ?? onSearchChange}
              onMoveToGroup={(targetBook) =>
                setMoveBooksTarget({
                  books: [targetBook],
                  clearSelectionOnSuccess: false,
                })
              }
              onNavigateGroup={(groupId) => setActiveGroupId(groupId)}
              consumeDragClick={consumeDragClick}
              onDragPointerDown={(event) => {
                const draggedBooks = selectedIds.has(book.id)
                  ? selectedBooks
                  : [book]
                const label =
                  draggedBooks.length > 1
                    ? t("local.group.drag_books_count").replace(
                        "{count}",
                        String(draggedBooks.length)
                      )
                    : book.title
                startDrag(
                  {
                    kind: "books",
                    bookIds: draggedBooks.map((item) => item.id),
                    sourceGroupIds: new Set(
                      draggedBooks.map((item) => item.group_id)
                    ),
                    label,
                  },
                  event
                )
              }}
            />
          ))}
        </ul>
      )}

      <CreateGroupDialog
        open={createGroupOpen}
        onOpenChange={setCreateGroupOpen}
        parentId={activeGroupId}
        parentPath={currentPath}
        groupTree={groupTree}
      />

      <MoveGroupDialog
        group={moveGroupTarget}
        groupTree={groupTree}
        onClose={() => setMoveGroupTarget(null)}
      />

      <MoveBooksToGroupDialog
        books={moveBooksTarget?.books ?? []}
        open={moveBooksTarget !== null}
        onOpenChange={(open) => {
          if (!open) setMoveBooksTarget(null)
        }}
        groupTree={groupTree}
        onSuccess={() => {
          if (moveBooksTarget?.clearSelectionOnSuccess) {
            clearSelection()
          }
        }}
      />

      <DissolveGroupDialog
        group={dissolveGroupTarget}
        onClose={() => setDissolveGroupTarget(null)}
        onDissolved={(group) => {
          if (group.id === activeGroupId) {
            setActiveGroupId(group.parent_id)
          }
        }}
      />

      <ArchiveGroupDialog
        group={archiveGroupTarget}
        summary={
          archiveGroupTarget
            ? groupSummaries.get(archiveGroupTarget.id)
            : undefined
        }
        subtreeBookIds={archiveSubtreeBookIds}
        onClose={() => setArchiveGroupTarget(null)}
        onArchived={(group, archivedBookIds) => {
          if (archivedBookIds.length > 0) {
            onBooksArchived?.(archivedBookIds)
          }
          if (group.id === activeGroupId) {
            setActiveGroupId(group.parent_id)
          }
        }}
      />

      <BatchBookTagDialog
        bookIds={selectedBookIds}
        open={batchTagOpen && selectedBookIds.length > 0}
        onOpenChange={setBatchTagOpen}
        onSuccess={clearSelection}
      />

      <AlertDialog
        open={batchDeleteOpen && selectedBookIds.length > 1}
        onOpenChange={(open) => {
          if (!isBatchDeleting) setBatchDeleteOpen(open)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t("local.book.delete_batch_confirm_title")}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t("local.book.delete_batch_confirm_description").replace(
                "{count}",
                String(selectedBooks.length)
              )}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose
              disabled={isBatchDeleting}
              render={<Button variant="outline" />}
            >
              {t("local.common.cancel")}
            </AlertDialogClose>
            <Button
              variant="destructive"
              disabled={isBatchDeleting || selectedBookIds.length === 0}
              aria-busy={isBatchDeleting}
              onClick={() => {
                void handleBatchDelete(selectedBookIds)
              }}
            >
              {isBatchDeleting && (
                <LoaderCircle aria-hidden="true" className="animate-spin" />
              )}
              {t("local.book.delete")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </PageSection>
  )
}

function BookshelfSelectionBar({
  selectedCount,
  isAllSelected,
  disabled,
  onClear,
  onToggleSelectAll,
  onTag,
  onMoveToGroup,
  onDelete,
}: {
  selectedCount: number
  isAllSelected: boolean
  disabled: boolean
  onClear: () => void
  onToggleSelectAll: () => void
  onTag: () => void
  onMoveToGroup: () => void
  onDelete: () => void
}) {
  const { t } = useTranslation()
  const selectAllLabel = t(
    isAllSelected ? "local.book.deselect_all" : "local.book.select_all"
  )

  return (
    <div
      data-slot="selection-bar"
      role="toolbar"
      aria-label={t("local.book.selection_actions")}
      className="animate-in fade-in-0 slide-in-from-top-1 flex min-w-0 flex-1 items-center justify-between gap-2 duration-150"
    >
      <div className="flex min-w-0 items-center gap-2">
        <Button
          type="button"
          variant="ghost"
          size="icon-sm"
          disabled={disabled}
          aria-label={t("local.book.clear_selection")}
          title={t("local.book.clear_selection")}
          onClick={onClear}
        >
          <X aria-hidden="true" />
        </Button>
        <span className="truncate text-sm font-semibold tracking-tight tabular-nums sm:text-base">
          {t("local.book.selected_count").replace(
            "{count}",
            String(selectedCount)
          )}
        </span>
      </div>
      <div className="flex shrink-0 items-center gap-1.5 sm:gap-2">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          disabled={disabled}
          aria-label={selectAllLabel}
          title={selectAllLabel}
          onClick={onToggleSelectAll}
        >
          <CheckCheck aria-hidden="true" />
          <span className="hidden sm:inline">{selectAllLabel}</span>
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={disabled}
          aria-label={t("local.book.tags")}
          title={t("local.book.tags")}
          onClick={onTag}
        >
          <Tag aria-hidden="true" />
          <span className="hidden sm:inline">{t("local.book.tags")}</span>
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={disabled}
          aria-label={t("local.book.move_to_group")}
          title={t("local.book.move_to_group")}
          onClick={onMoveToGroup}
        >
          <FolderInput aria-hidden="true" />
          <span className="hidden sm:inline">
            {t("local.book.move_to_group_short")}
          </span>
        </Button>
        <Button
          type="button"
          variant="destructive"
          size="sm"
          disabled={disabled}
          aria-label={t("local.book.delete")}
          title={t("local.book.delete")}
          onClick={onDelete}
        >
          <Trash2 aria-hidden="true" />
          <span className="hidden sm:inline">{t("local.book.delete")}</span>
        </Button>
      </div>
    </div>
  )
}

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return (
    target.isContentEditable ||
    target.tagName === "INPUT" ||
    target.tagName === "TEXTAREA" ||
    target.tagName === "SELECT"
  )
}

function hasOpenOverlay(): boolean {
  return (
    document.querySelector(
      '[role="dialog"], [role="alertdialog"], [role="menu"]'
    ) !== null
  )
}

const EMPTY_ID_SET: ReadonlySet<string> = new Set()

const GRID_CLASS_NAME =
  "grid grid-cols-2 gap-x-4 gap-y-6 min-[30rem]:grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] min-[30rem]:gap-x-5 min-[30rem]:gap-y-8 sm:grid-cols-[repeat(auto-fill,minmax(11rem,1fr))]"
