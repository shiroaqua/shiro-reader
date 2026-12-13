import { useCallback, useEffect, useMemo, useRef, useState } from "react"
import { createPortal } from "react-dom"
import {
  AlertTriangle,
  Check,
  CheckCheck,
  FolderInput,
  FolderPlus,
  GitMerge,
  LibraryBig,
  LoaderCircle,
  SearchX,
  Tag,
  Trash2,
  X,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import type { ManualMergeBooksInput } from "@shiro/ui-shared/api/tauri-bridge"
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
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { ActiveSearchFilters } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfDragOverlay } from "@shiro/ui-shared/features/books/bookshelf-drag-overlay"
import { GroupCard } from "@shiro/ui-shared/features/books/group-card"
import {
  ArchiveGroupDialog,
  CreateGroupDialog,
  DissolveGroupDialog,
  MoveBooksToGroupDialog,
  MoveGroupDialog,
  moveShelfItemsToGroup,
} from "@shiro/ui-shared/features/books/group-dialogs"
import { ImportBookButton } from "@shiro/ui-shared/features/books/import-book-button"
import { useBookTagIndex } from "@shiro/ui-shared/features/books/use-book-tag-index"
import {
  useBookshelfDrag,
  type BookshelfDragPayload,
  type DragPreviewItem,
} from "@shiro/ui-shared/features/books/use-bookshelf-drag"
import { useBookshelfGridFlip } from "@shiro/ui-shared/features/books/use-bookshelf-grid-flip"
import { BatchBookTagDialog } from "@shiro/ui-shared/features/tags/book-tag-dialog"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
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
  findGroup,
  getDirectChildGroups,
  getGroupPath,
  sortGroups,
  type GroupSummary,
} from "@shiro/ui-shared/lib/group-tree"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { formatCountMessage, useTranslation } from "@shiro/ui-shared/lib/i18n"
import type {
  Book,
  ConflictInboxItem,
  GroupTreeNode,
  SyncStatusSnapshot,
  UUID,
} from "@shiro/ui-shared/lib/types"
import {
  useConflictInbox,
  useLibraryRegion,
  useSyncStatus,
} from "@shiro/ui-shared/region"
import { cn } from "cn"

type BookshelfSelectionKey = `group:${string}` | `book:${string}`

type SelectableShelfItem =
  | {
      readonly kind: "group"
      readonly key: BookshelfSelectionKey
      readonly group: GroupTreeNode
    }
  | {
      readonly kind: "book"
      readonly key: BookshelfSelectionKey
      readonly book: Book
    }

type SelectionAnchor = {
  key: BookshelfSelectionKey
  action: "select" | "deselect"
}

type MoveItemsTarget = {
  readonly books: readonly Book[]
  readonly groups: readonly GroupTreeNode[]
  readonly clearSelectionOnSuccess: boolean
}

type MergeBooksTarget =
  | { readonly mode: "batch"; readonly books: readonly Book[]; readonly initialKeepBookId?: UUID }
  | { readonly mode: "single"; readonly sourceBook: Book }

const EMPTY_BOOKS: readonly Book[] = []
const EMPTY_GROUPS: GroupTreeNode[] = []
const EMPTY_KEY_SET: ReadonlySet<BookshelfSelectionKey> = new Set()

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
  enableDrag = false,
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
  enableDrag?: boolean | undefined
  onSearchChange?: (search: string) => void
  onSearchTag?: ((query: string) => void) | undefined
  currentGroupId?: string | null | undefined
  onCurrentGroupIdChange?: ((groupId: string | null) => void) | undefined
  onOpenBook?: ((book: Book) => void) | undefined
  onOpenBookInNewWindow?: ((book: Book) => void) | undefined
  onBooksArchived?: ((bookIds: readonly string[]) => void) | undefined
}) {
  const { t, locale } = useTranslation()
  const isDragEnabled = enableDrag && !isMobilePlatform()
  const bookshelfRegion = useLibraryRegion({ kind: "bookshelf" })
  const groupTreeRegion = useLibraryRegion({ kind: "group_tree" })
  useLibraryRegion({ kind: "tag_tree" })
  const syncStatus = useSyncStatus()
  const conflictInbox = useConflictInbox()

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

  const visibleSelectableItems = useMemo<SelectableShelfItem[]>(() => {
    const items: SelectableShelfItem[] = []
    if (!isSearching) {
      for (const group of directChildGroups) {
        items.push({ kind: "group", key: `group:${group.id}`, group })
      }
    }
    for (const book of visibleBooks) {
      items.push({ kind: "book", key: `book:${book.id}`, book })
    }
    return items
  }, [isSearching, directChildGroups, visibleBooks])

  const [selectionState, setSelectionState] = useState<{
    search: string
    groupId: string | null
    keys: ReadonlySet<BookshelfSelectionKey>
  }>(() => ({ search, groupId: activeGroupId, keys: EMPTY_KEY_SET }))
  const selectedDraft =
    selectionState.search === search && selectionState.groupId === activeGroupId
      ? selectionState.keys
      : EMPTY_KEY_SET
  const setSelectedDraft = useCallback(
    (keys: ReadonlySet<BookshelfSelectionKey>) =>
      setSelectionState({ search, groupId: activeGroupId, keys }),
    [search, activeGroupId]
  )

  const [anchor, setAnchor] = useState<SelectionAnchor | null>(null)
  const [hoveredItemKey, setHoveredItemKey] =
    useState<BookshelfSelectionKey | null>(null)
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
  const [moveItemsTarget, setMoveItemsTarget] =
    useState<MoveItemsTarget | null>(null)
  const [mergeBooksTarget, setMergeBooksTarget] =
    useState<MergeBooksTarget | null>(null)

  const validSelectionKeys = useMemo(
    () => new Set(visibleSelectableItems.map((item) => item.key)),
    [visibleSelectableItems]
  )
  const selectedKeys = useMemo(
    () => new Set([...selectedDraft].filter((key) => validSelectionKeys.has(key))),
    [selectedDraft, validSelectionKeys]
  )
  const selectedGroups = useMemo(
    () =>
      visibleSelectableItems
        .filter(
          (item): item is Extract<SelectableShelfItem, { kind: "group" }> =>
            item.kind === "group" && selectedKeys.has(item.key)
        )
        .map((item) => item.group),
    [visibleSelectableItems, selectedKeys]
  )
  const selectedBooks = useMemo(
    () =>
      visibleSelectableItems
        .filter(
          (item): item is Extract<SelectableShelfItem, { kind: "book" }> =>
            item.kind === "book" && selectedKeys.has(item.key)
        )
        .map((item) => item.book),
    [visibleSelectableItems, selectedKeys]
  )
  const selectedBookIds = useMemo(
    () => selectedBooks.map((book) => book.id),
    [selectedBooks]
  )
  const selectedCount = selectedKeys.size
  const hasSelectedGroups = selectedGroups.length > 0
  const isSelectionMode = selectedCount > 0
  const isAllSelected =
    visibleSelectableItems.length > 0 &&
    selectedCount === visibleSelectableItems.length

  const clearSelection = useCallback(() => {
    setSelectedDraft(EMPTY_KEY_SET)
    setAnchor(null)
    setHoveredItemKey(null)
    setShiftPressed(false)
  }, [setSelectedDraft])

  const removeFromSelection = useCallback(
    (keysToRemove: ReadonlySet<BookshelfSelectionKey>) => {
      if (keysToRemove.size === 0) return
      const next = new Set(
        [...selectedKeys].filter((key) => !keysToRemove.has(key))
      )
      setSelectedDraft(next)
      if (next.size === 0) {
        setAnchor(null)
        setHoveredItemKey(null)
        setShiftPressed(false)
      }
    },
    [selectedKeys, setSelectedDraft]
  )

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
      setSelectedDraft(new Set(visibleSelectableItems.map((item) => item.key)))
      setAnchor(null)
    }
  }

  const toggleSelectItem = (
    itemKey: BookshelfSelectionKey,
    shiftKey: boolean
  ) => {
    if (shiftKey && isSelectionMode && anchor) {
      const anchorIndex = visibleSelectableItems.findIndex(
        (item) => item.key === anchor.key
      )
      const targetIndex = visibleSelectableItems.findIndex(
        (item) => item.key === itemKey
      )
      if (anchorIndex !== -1 && targetIndex !== -1) {
        const start = Math.min(anchorIndex, targetIndex)
        const end = Math.max(anchorIndex, targetIndex)
        const next = new Set(selectedKeys)
        for (let index = start; index <= end; index += 1) {
          const key = visibleSelectableItems[index]!.key
          if (anchor.action === "select") next.add(key)
          else next.delete(key)
        }
        setSelectedDraft(next)
        setAnchor(
          next.size > 0 ? { key: itemKey, action: anchor.action } : null
        )
        if (next.size === 0) {
          setHoveredItemKey(null)
          setShiftPressed(false)
        }
        return
      }
    }

    const willSelect = !selectedKeys.has(itemKey)
    const next = new Set(selectedKeys)
    if (willSelect) next.add(itemKey)
    else next.delete(itemKey)
    setSelectedDraft(next)
    setAnchor(
      next.size > 0
        ? { key: itemKey, action: willSelect ? "select" : "deselect" }
        : null
    )
    if (next.size === 0) {
      setHoveredItemKey(null)
      setShiftPressed(false)
    }
  }

  const previewRange = useMemo(() => {
    if (!isSelectionMode || !shiftPressed || !anchor || !hoveredItemKey) {
      return null
    }
    const anchorIndex = visibleSelectableItems.findIndex(
      (item) => item.key === anchor.key
    )
    const hoverIndex = visibleSelectableItems.findIndex(
      (item) => item.key === hoveredItemKey
    )
    if (anchorIndex === -1 || hoverIndex === -1) return null
    const start = Math.min(anchorIndex, hoverIndex)
    const end = Math.max(anchorIndex, hoverIndex)
    const keys = new Set<BookshelfSelectionKey>()
    for (let index = start; index <= end; index += 1) {
      keys.add(visibleSelectableItems[index]!.key)
    }
    return { keys, action: anchor.action }
  }, [
    isSelectionMode,
    shiftPressed,
    anchor,
    hoveredItemKey,
    visibleSelectableItems,
  ])

  useEffect(() => {
    if (!isSelectionMode) return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Shift") setShiftPressed(true)
      if (
        batchTagOpen ||
        batchDeleteOpen ||
        moveItemsTarget !== null ||
        archiveGroupTarget !== null ||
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
          keys: EMPTY_KEY_SET,
        })
        setAnchor(null)
        setHoveredItemKey(null)
        setShiftPressed(false)
      } else if (
        (event.ctrlKey || event.metaKey) &&
        event.key.toLowerCase() === "a"
      ) {
        event.preventDefault()
        setSelectionState({
          search,
          groupId: activeGroupId,
          keys: new Set(visibleSelectableItems.map((item) => item.key)),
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
    moveItemsTarget,
    archiveGroupTarget,
    visibleSelectableItems,
    search,
    activeGroupId,
  ])

  const [isBatchDeleting, setIsBatchDeleting] = useState(false)
  const [isDragMoving, setIsDragMoving] = useState(false)

  const handleBatchDeleteBooks = async (ids: string[]) => {
    if (ids.length === 0 || isBatchDeleting) return
    setIsBatchDeleting(true)
    try {
      await library.bookshelf.book.archiveBatch(ids, createCommandId())
      clearSelection()
      setBatchDeleteOpen(false)
      onBooksArchived?.(ids)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsBatchDeleting(false)
    }
  }

  const handleBatchDeleteSelection = async () => {
    if (selectedCount === 0 || isBatchDeleting) return
    if (selectedGroups.length === 0) {
      await handleBatchDeleteBooks(selectedBookIds)
      return
    }
    setIsBatchDeleting(true)
    try {
      const removedKeys = new Set<BookshelfSelectionKey>()
      const archivedBookIds: string[] = []
      let hasError = false

      if (selectedBookIds.length > 0) {
        try {
          await library.bookshelf.book.archiveBatch(
            selectedBookIds,
            createCommandId()
          )
          for (const id of selectedBookIds) {
            removedKeys.add(`book:${id}`)
            archivedBookIds.push(id)
          }
        } catch {
          hasError = true
        }
      }

      for (const group of selectedGroups) {
        const subtreeIds = new Set(collectGroupSubtreeIds(group))
        const groupBookIds = (books ?? [])
          .filter(
            (book) => book.group_id !== null && subtreeIds.has(book.group_id)
          )
          .map((book) => book.id)
        try {
          await library.group.archive(group.id, createCommandId())
          removedKeys.add(`group:${group.id}`)
          archivedBookIds.push(...groupBookIds)
        } catch {
          hasError = true
        }
      }

      if (archivedBookIds.length > 0) {
        onBooksArchived?.(archivedBookIds)
      }
      if (removedKeys.size > 0) {
        removeFromSelection(removedKeys)
      }
      if (!hasError || removedKeys.size > 0) {
        setBatchDeleteOpen(false)
      }
    } finally {
      setIsBatchDeleting(false)
    }
  }

  const handleDropItems = async (
    payload: BookshelfDragPayload,
    targetGroupId: string | null
  ) => {
    if (payload.items.length === 0 || isDragMoving) return
    const groupsToMove = payload.groupIds
      .map((id) => findGroup(groupTree, id))
      .filter((group): group is GroupTreeNode => group !== undefined)
    const booksById = new Map((books ?? []).map((item) => [item.id, item]))
    const booksToMove = payload.bookIds
      .map((id) => booksById.get(id))
      .filter((book): book is Book => book !== undefined)

    setIsDragMoving(true)
    try {
      const result = await moveShelfItemsToGroup({
        books: booksToMove,
        groups: groupsToMove,
        targetGroupId,
      })
      const movedKeys = new Set<BookshelfSelectionKey>([
        ...result.movedGroupIds.map((id) => `group:${id}` as const),
        ...result.movedBookIds.map((id) => `book:${id}` as const),
      ])
      if (movedKeys.size > 0) {
        removeFromSelection(movedKeys)
      }
    } finally {
      setIsDragMoving(false)
    }
  }

  const {
    activeDrag,
    isDragging,
    overlayState,
    overlayElRef,
    pointerPosRef,
    startDrag,
    consumeDragClick,
  } = useBookshelfDrag({
    disabled: !isDragEnabled || isBatchDeleting || isDragMoving,
    onDropItems: (payload, targetGroupId) => {
      void handleDropItems(payload, targetGroupId)
    },
  })

  const buildDragPayload = useCallback(
    (leadKey: BookshelfSelectionKey): BookshelfDragPayload | null => {
      const useSelection = selectedKeys.has(leadKey)
      const rawGroups = useSelection
        ? selectedGroups
        : leadKey.startsWith("group:")
          ? directChildGroups.filter((group) => `group:${group.id}` === leadKey)
          : EMPTY_GROUPS
      const rawBooks = useSelection
        ? selectedBooks
        : leadKey.startsWith("book:")
          ? visibleBooks.filter((book) => `book:${book.id}` === leadKey)
          : EMPTY_BOOKS

      const allItems: DragPreviewItem[] = [
        ...rawGroups.map((group) => ({
          kind: "group" as const,
          id: group.id,
          title: group.name,
          coverBookIds:
            groupSummaries.get(group.id)?.previewBookIds ?? EMPTY_BOOK_IDS,
        })),
        ...rawBooks.map((book) => ({
          kind: "book" as const,
          id: book.id,
          title: book.title,
          coverBookIds: [book.id],
        })),
      ]
      if (allItems.length === 0) return null

      const leadIndex = allItems.findIndex(
        (item) => `${item.kind}:${item.id}` === leadKey
      )
      const items =
        leadIndex > 0
          ? [
              allItems[leadIndex]!,
              ...allItems.slice(0, leadIndex),
              ...allItems.slice(leadIndex + 1),
            ]
          : allItems

      const summaryLabel =
        items.length === 1
          ? items[0]!.title
          : rawGroups.length === 0
            ? t("local.group.drag_books_count").replace(
                "{count}",
                String(rawBooks.length)
              )
            : rawBooks.length === 0
              ? t("local.group.drag_groups_count").replace(
                  "{count}",
                  String(rawGroups.length)
                )
              : t("local.group.drag_items_count").replace(
                  "{count}",
                  String(items.length)
                )

      return {
        items,
        bookIds: rawBooks.map((book) => book.id),
        groupIds: rawGroups.map((group) => group.id),
        bookSourceGroupIds: new Map(
          rawBooks.map((book) => [book.id, book.group_id])
        ),
        groupCurrentParentIds: new Map(
          rawGroups.map((group) => [group.id, group.parent_id])
        ),
        groupDescendantIds: new Set(
          rawGroups.flatMap((group) => collectGroupSubtreeIds(group))
        ),
        summaryLabel,
      }
    },
    [
      selectedKeys,
      selectedGroups,
      selectedBooks,
      directChildGroups,
      visibleBooks,
      groupSummaries,
      t,
    ]
  )

  const gridRef = useRef<HTMLUListElement | null>(null)
  const layoutSignature = useMemo(
    () => visibleSelectableItems.map((item) => item.key).join("|"),
    [visibleSelectableItems]
  )
  useBookshelfGridFlip(
    gridRef,
    `${activeGroupId ?? ""}:${search}`,
    layoutSignature,
    isDragEnabled
  )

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

  const showSelectionBar =
    isSelectionMode && !(isDragging && activeGroupId !== null)

  const draggedGroupIds = useMemo(
    () => new Set(activeDrag?.groupIds ?? EMPTY_STRING_LIST),
    [activeDrag]
  )
  const draggedBookIds = useMemo(
    () => new Set(activeDrag?.bookIds ?? EMPTY_STRING_LIST),
    [activeDrag]
  )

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

  const canMergeSelectedBooks = !hasSelectedGroups && selectedBooks.length >= 2

  const openMergeForBook = useCallback(
    (book: Book) => {
      if (canMergeSelectedBooks && selectedKeys.has(`book:${book.id}`)) {
        setMergeBooksTarget({ mode: "batch", books: selectedBooks, initialKeepBookId: book.id })
        return
      }
      setMergeBooksTarget({ mode: "single", sourceBook: book })
    },
    [canMergeSelectedBooks, selectedBooks, selectedKeys]
  )

  return (
    <PageSection aria-label={t("local.dashboard.bookshelf")}>
      {showSelectionBar &&
        headerOverlay &&
        createPortal(
          <BookshelfSelectionBar
            selectedCount={selectedCount}
            hasSelectedGroups={hasSelectedGroups}
            canMergeBooks={canMergeSelectedBooks}
            isAllSelected={isAllSelected}
            disabled={isBatchDeleting}
            onClear={clearSelection}
            onToggleSelectAll={toggleSelectAll}
            onTag={() => setBatchTagOpen(true)}
            onMergeBooks={() => {
              if (canMergeSelectedBooks) {
                setMergeBooksTarget({ mode: "batch", books: selectedBooks })
              }
            }}
            onMoveToGroup={() =>
              setMoveItemsTarget({
                books: selectedBooks,
                groups: selectedGroups,
                clearSelectionOnSuccess: true,
              })
            }
            onDelete={() => {
              if (selectedGroups.length === 0 && selectedBookIds.length === 1) {
                void handleBatchDeleteBooks(selectedBookIds)
              } else if (
                selectedBooks.length === 0 &&
                selectedGroups.length === 1
              ) {
                setArchiveGroupTarget(selectedGroups[0]!)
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
              variant="soft"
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
      <BookshelfStatusBanner
        syncStatus={syncStatus}
        conflictInbox={conflictInbox}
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
                  variant="soft"
                  size="sm"
                  onClick={() => onSearchChange?.("")}
                >
                  <X aria-hidden="true" />
                  {t("local.search.clear")}
                </Button>
                {activeGroupId !== null && (
                  <Button
                    type="button"
                    variant="soft"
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
        <ul
          ref={gridRef}
          aria-label={t("local.book.list")}
          className={GRID_CLASS_NAME}
        >
          {!isSearching &&
            directChildGroups.map((group) => {
              const groupKey: BookshelfSelectionKey = `group:${group.id}`
              return (
                <GroupCard
                  key={groupKey}
                  group={group}
                  summary={groupSummaries.get(group.id) ?? EMPTY_GROUP_SUMMARY}
                  selected={selectedKeys.has(groupKey)}
                  isSelectionMode={isSelectionMode}
                  selectionPreview={
                    previewRange?.keys.has(groupKey)
                      ? previewRange.action
                      : null
                  }
                  isDragged={draggedGroupIds.has(group.id)}
                  enableDropTarget={isDragEnabled}
                  onToggleSelect={(shiftKey) =>
                    toggleSelectItem(groupKey, shiftKey)
                  }
                  onHoverChange={
                    isSelectionMode
                      ? (hovering) => {
                          if (hovering) setHoveredItemKey(groupKey)
                          else
                            setHoveredItemKey((current) =>
                              current === groupKey ? null : current
                            )
                        }
                      : undefined
                  }
                  onOpenGroup={(id) => setActiveGroupId(id)}
                  onRequestMove={setMoveGroupTarget}
                  onRequestDissolve={setDissolveGroupTarget}
                  onRequestArchive={setArchiveGroupTarget}
                  consumeDragClick={isDragEnabled ? consumeDragClick : undefined}
                  onDragPointerDown={
                    isDragEnabled
                      ? (event) => {
                          const payload = buildDragPayload(groupKey)
                          if (payload) startDrag(payload, event)
                        }
                      : undefined
                  }
                />
              )
            })}
          {visibleBooks.map((book) => {
            const bookKey: BookshelfSelectionKey = `book:${book.id}`
            return (
              <BookCard
                key={book.id}
                book={book}
                selected={selectedKeys.has(bookKey)}
                isSelectionMode={isSelectionMode}
                selectionPreview={
                  previewRange?.keys.has(bookKey) ? previewRange.action : null
                }
                isDragged={draggedBookIds.has(book.id)}
                onToggleSelect={(shiftKey) =>
                  toggleSelectItem(bookKey, shiftKey)
                }
                onHoverChange={
                  isSelectionMode
                    ? (hovering) => {
                        if (hovering) setHoveredItemKey(bookKey)
                        else
                          setHoveredItemKey((current) =>
                            current === bookKey ? null : current
                          )
                      }
                    : undefined
                }
                onOpenBook={onOpenBook}
                onOpenBookInNewWindow={onOpenBookInNewWindow}
                onBooksArchived={onBooksArchived}
                onSearchTag={onSearchTag ?? onSearchChange}
                onMoveToGroup={(targetBook) =>
                  setMoveItemsTarget({
                    books: [targetBook],
                    groups: EMPTY_GROUPS,
                    clearSelectionOnSuccess: false,
                  })
                }
                onRequestMerge={
                  sortedBooks.length >= 2 ? openMergeForBook : undefined
                }
                onNavigateGroup={(groupId) => setActiveGroupId(groupId)}
                consumeDragClick={isDragEnabled ? consumeDragClick : undefined}
                onDragPointerDown={
                  isDragEnabled
                    ? (event) => {
                        const payload = buildDragPayload(bookKey)
                        if (payload) startDrag(payload, event)
                      }
                    : undefined
                }
              />
            )
          })}
        </ul>
      )}

      {isDragEnabled && (
        <BookshelfDragOverlay
          state={overlayState}
          overlayElRef={overlayElRef}
          pointerPosRef={pointerPosRef}
        />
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
        books={moveItemsTarget?.books ?? EMPTY_BOOKS}
        groups={moveItemsTarget?.groups ?? EMPTY_GROUPS}
        open={moveItemsTarget !== null}
        onOpenChange={(open) => {
          if (!open) setMoveItemsTarget(null)
        }}
        groupTree={groupTree}
        onItemsMoved={(movedBookIds, movedGroupIds) => {
          if (!moveItemsTarget?.clearSelectionOnSuccess) return
          const movedKeys = new Set<BookshelfSelectionKey>([
            ...movedBookIds.map((id) => `book:${id}` as const),
            ...movedGroupIds.map((id) => `group:${id}` as const),
          ])
          removeFromSelection(movedKeys)
        }}
      />

      <DissolveGroupDialog
        group={dissolveGroupTarget}
        onClose={() => setDissolveGroupTarget(null)}
        onDissolved={(group) => {
          removeFromSelection(new Set<BookshelfSelectionKey>([`group:${group.id}`]))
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
          removeFromSelection(new Set<BookshelfSelectionKey>([`group:${group.id}`]))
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
        open={
          batchTagOpen &&
          !hasSelectedGroups &&
          selectedBookIds.length > 0
        }
        onOpenChange={setBatchTagOpen}
        onSuccess={clearSelection}
      />

      <AlertDialog
        open={batchDeleteOpen && selectedCount > 1}
        onOpenChange={(open) => {
          if (!isBatchDeleting) setBatchDeleteOpen(open)
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t(
                hasSelectedGroups
                  ? "local.group.delete_batch_confirm_title"
                  : "local.book.delete_batch_confirm_title"
              )}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {t(
                hasSelectedGroups
                  ? "local.group.delete_batch_confirm_description"
                  : "local.book.delete_batch_confirm_description"
              ).replace("{count}", String(selectedCount))}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogClose
              disabled={isBatchDeleting}
              render={<Button variant="soft" />}
            >
              {t("local.common.cancel")}
            </AlertDialogClose>
            <Button
              variant="destructive"
              disabled={isBatchDeleting || selectedCount === 0}
              aria-busy={isBatchDeleting}
              onClick={() => {
                void handleBatchDeleteSelection()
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

      <ManualMergeBooksDialog
        target={mergeBooksTarget}
        allBooks={sortedBooks}
        onClose={() => setMergeBooksTarget(null)}
        onMerged={(mergedBookIds) => {
          if (mergeBooksTarget?.mode === "batch") clearSelection()
          else {
            removeFromSelection(
              new Set<BookshelfSelectionKey>(
                mergedBookIds.map((id) => `book:${id}` as const)
              )
            )
          }
          setMergeBooksTarget(null)
        }}
      />
    </PageSection>
  )
}

function ManualMergeBooksDialog({
  target,
  allBooks,
  onClose,
  onMerged,
}: {
  target: MergeBooksTarget | null
  allBooks: readonly Book[]
  onClose: () => void
  onMerged: (mergedBookIds: readonly UUID[]) => void
}) {
  const { t } = useTranslation()
  const [selectionDraft, setSelectionDraft] = useState<{
    target: MergeBooksTarget
    keepBookId: UUID
  } | null>(null)
  const [isSubmitting, setIsSubmitting] = useState(false)

  const candidates = useMemo<readonly Book[]>(() => {
    if (!target) return EMPTY_BOOKS
    if (target.mode === "batch") {
      const liveIds = new Set(allBooks.map((book) => book.id))
      return target.books.filter((book) => liveIds.has(book.id))
    }
    const { sourceBook } = target
    return [
      ...allBooks.filter((b) => b.id !== sourceBook.id && b.group_id === sourceBook.group_id),
      ...allBooks.filter((b) => b.id !== sourceBook.id && b.group_id !== sourceBook.group_id),
    ]
  }, [target, allBooks])

  const defaultKeepBookId =
    target?.mode === "batch" &&
    target.initialKeepBookId &&
    candidates.some((b) => b.id === target.initialKeepBookId)
      ? target.initialKeepBookId
      : (candidates[0]?.id ?? null)

  const keepBookId: UUID | null =
    target &&
    selectionDraft?.target === target &&
    candidates.some((b) => b.id === selectionDraft.keepBookId)
      ? selectionDraft.keepBookId
      : defaultKeepBookId

  const keepBook = keepBookId ? (candidates.find((b) => b.id === keepBookId) ?? null) : null
  const mergeBookIds: readonly UUID[] =
    !target || !keepBookId
      ? EMPTY_STRING_LIST
      : target.mode === "batch"
        ? candidates.filter((b) => b.id !== keepBookId).map((b) => b.id)
        : keepBookId !== target.sourceBook.id
          ? [target.sourceBook.id]
          : EMPTY_STRING_LIST

  const handleConfirm = async () => {
    if (!target || isSubmitting || !keepBookId || mergeBookIds.length === 0) return
    if (mergeBookIds.includes(keepBookId)) return
    const payload: ManualMergeBooksInput = { keepBookId, mergeBookIds }
    setIsSubmitting(true)
    try {
      await library.bookshelf.book.merge(payload, createCommandId())
      onMerged(mergeBookIds)
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsSubmitting(false)
    }
  }

  return (
    <AlertDialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open && !isSubmitting) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("local.bookshelf.merge.title")}</AlertDialogTitle>
          <AlertDialogDescription>{t("local.bookshelf.merge.description")}</AlertDialogDescription>
        </AlertDialogHeader>
        <div className="flex flex-col gap-2">
          <p className="text-xs font-medium text-muted-foreground">
            {t("local.bookshelf.merge.select_target")}
          </p>
          <div
            role="radiogroup"
            aria-label={t("local.bookshelf.merge.select_target")}
            className="flex max-h-64 flex-col gap-1.5 overflow-y-auto pr-1"
          >
            {candidates.map((candidate) => {
              const isSelected = candidate.id === keepBookId
              return (
                <Button
                  key={candidate.id}
                  type="button"
                  variant="ghost"
                  role="radio"
                  aria-checked={isSelected}
                  disabled={isSubmitting}
                  onClick={() => {
                    if (target) setSelectionDraft({ target, keepBookId: candidate.id })
                  }}
                  className={cn(
                    "h-auto w-full justify-start gap-2.5 rounded-lg border px-2.5 py-2 text-left transition-colors",
                    isSelected
                      ? "border-primary bg-accent text-foreground"
                      : "border-border/60 bg-card text-foreground hover:bg-accent/50"
                  )}
                >
                  <BookCover
                    bookId={candidate.id}
                    className="h-10 w-7.5 shrink-0 rounded-sm"
                    iconClassName="size-3.5"
                  />
                  <span className="min-w-0 flex-1 truncate text-sm font-medium">
                    {candidate.title}
                  </span>
                  {isSelected && (
                    <Check aria-hidden="true" className="size-4 shrink-0 text-accent-foreground" />
                  )}
                </Button>
              )
            })}
          </div>
        </div>
        <AlertDialogFooter>
          <AlertDialogClose disabled={isSubmitting} render={<Button variant="soft" />}>
            {t("local.common.cancel")}
          </AlertDialogClose>
          <Button
            type="button"
            disabled={isSubmitting || keepBook === null || mergeBookIds.length === 0}
            aria-busy={isSubmitting}
            onClick={() => void handleConfirm()}
          >
            {isSubmitting ? (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            ) : (
              <GitMerge aria-hidden="true" />
            )}
            <span className="max-w-52 truncate">
              {keepBook
                ? t("local.bookshelf.merge.confirm").replace("{target}", keepBook.title)
                : t("local.bookshelf.merge.action")}
            </span>
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

function BookshelfStatusBanner({
  syncStatus,
  conflictInbox,
}: {
  syncStatus: SyncStatusSnapshot
  conflictInbox: readonly ConflictInboxItem[]
}) {
  const { t } = useTranslation()
  const { connection } = syncStatus
  const isClockDriftPaused =
    connection.state === "online_full_duplex" && connection.clock_drift_paused
  const syncReplayLabel =
    connection.state === "catching_up"
      ? t("local.sync.status.catching_up")
      : connection.state === "local_rebasing"
        ? t("local.sync.status.local_rebasing")
        : null
  const warnings: { key: string; title: string; detail: string }[] = []
  if (isClockDriftPaused) {
    warnings.push({
      key: "clock-drift",
      title: t("local.sync.clock_drift_paused"),
      detail: t("local.sync.clock_drift_hint"),
    })
  }
  if (conflictInbox.length > 0) {
    warnings.push({
      key: "conflict-inbox",
      title: t("local.conflict_inbox.count").replace("{count}", String(conflictInbox.length)),
      detail: t("local.conflict_inbox.description"),
    })
  }
  if (warnings.length === 0 && syncReplayLabel === null) return null

  return (
    <div role="status" aria-live="polite" className="flex flex-col gap-2">
      {!isClockDriftPaused && syncReplayLabel !== null && (
        <div className="flex items-center gap-2 rounded-xl border border-border/60 bg-muted/50 px-3 py-2 text-xs text-muted-foreground">
          <LoaderCircle aria-hidden="true" className="size-3.5 shrink-0 animate-spin" />
          <span>{syncReplayLabel}</span>
        </div>
      )}
      {warnings.map((warning) => (
        <div
          key={warning.key}
          className="flex items-start gap-2 rounded-xl border border-warning/30 bg-warning/10 px-3 py-2 text-xs text-foreground"
        >
          <AlertTriangle
            aria-hidden="true"
            className="mt-0.5 size-3.5 shrink-0 text-warning"
          />
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className="font-medium">{warning.title}</p>
            <p className="text-muted-foreground">{warning.detail}</p>
          </div>
        </div>
      ))}
    </div>
  )
}

function BookshelfSelectionBar({
  selectedCount,
  hasSelectedGroups,
  canMergeBooks,
  isAllSelected,
  disabled,
  onClear,
  onToggleSelectAll,
  onTag,
  onMergeBooks,
  onMoveToGroup,
  onDelete,
}: {
  selectedCount: number
  hasSelectedGroups: boolean
  canMergeBooks: boolean
  isAllSelected: boolean
  disabled: boolean
  onClear: () => void
  onToggleSelectAll: () => void
  onTag: () => void
  onMergeBooks: () => void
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
          {t(
            hasSelectedGroups
              ? "local.group.selected_items_count"
              : "local.book.selected_count"
          ).replace("{count}", String(selectedCount))}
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
        {!hasSelectedGroups && (
          <Button
            type="button"
            variant="soft"
            size="sm"
            disabled={disabled}
            aria-label={t("local.book.tags")}
            title={t("local.book.tags")}
            onClick={onTag}
          >
            <Tag aria-hidden="true" />
            <span className="hidden sm:inline">{t("local.book.tags")}</span>
          </Button>
        )}
        {canMergeBooks && (
          <Button
            type="button"
            variant="soft"
            size="sm"
            disabled={disabled}
            aria-label={t("local.bookshelf.merge.action")}
            title={t("local.bookshelf.merge.action")}
            onClick={onMergeBooks}
          >
            <GitMerge aria-hidden="true" />
            <span className="hidden sm:inline">
              {t("local.bookshelf.merge.action")}
            </span>
          </Button>
        )}
        <Button
          type="button"
          variant="soft"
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

const EMPTY_BOOK_IDS: readonly string[] = []
const EMPTY_STRING_LIST: readonly string[] = []

const GRID_CLASS_NAME =
  "grid grid-cols-2 gap-x-4 gap-y-6 min-[30rem]:grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] min-[30rem]:gap-x-5 min-[30rem]:gap-y-8 sm:grid-cols-[repeat(auto-fill,minmax(11rem,1fr))]"
