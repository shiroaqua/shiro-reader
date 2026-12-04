import { useMemo } from "react"
import {
  buildBookTagIndex,
  type BookTagIndex,
} from "@shiro/ui-shared/lib/book-search"
import { collectScopeGroupIds } from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book, BookTag, GroupTreeNode } from "@shiro/ui-shared/lib/types"
import { useLibraryRegion } from "@shiro/ui-shared/region"

const EMPTY_BOOKS: Book[] = []
const EMPTY_GROUPS: GroupTreeNode[] = []

/**
 * Subscribes to the bookshelf, tag tree, and bookshelf tag index regions
 * when `enabled` turns true, building an in-memory search index without N+1 requests.
 * When `groupId` is non-null, results and tag counts are scoped to that group
 * and its descendant subgroups.
 */
export function useBookTagIndex(
  enabled: boolean,
  groupId: string | null = null
): {
  books: Book[]
  index: BookTagIndex | null
  loaded: number
  total: number
  isLoading: boolean
} {
  const { locale } = useTranslation()
  const bookshelfRegion = useLibraryRegion({ kind: "bookshelf" })
  const groupTreeRegion = useLibraryRegion(
    groupId !== null ? { kind: "group_tree" } : null
  )
  const tagTreeRegion = useLibraryRegion(enabled ? { kind: "tag_tree" } : null)
  const tagIndexRegion = useLibraryRegion(
    enabled ? { kind: "bookshelf_tag_index" } : null
  )

  const books = useMemo(() => {
    const allBooks = bookshelfRegion.data ?? EMPTY_BOOKS
    if (groupId === null) return allBooks
    if (!groupTreeRegion.isReady) return EMPTY_BOOKS
    const scopeIds = collectScopeGroupIds(
      groupTreeRegion.data ?? EMPTY_GROUPS,
      groupId
    )
    return allBooks.filter(
      (book) =>
        book.group_id !== null &&
        scopeIds !== null &&
        scopeIds.has(book.group_id)
    )
  }, [
    bookshelfRegion.data,
    groupId,
    groupTreeRegion.isReady,
    groupTreeRegion.data,
  ])

  const index = useMemo(() => {
    if (!tagTreeRegion.isReady || !tagIndexRegion.isReady) return null
    if (groupId !== null && !groupTreeRegion.isReady) return null
    const scopedIds =
      groupId !== null ? new Set(books.map((book) => book.id)) : null
    const map = new Map<string, BookTag[]>()
    for (const entry of tagIndexRegion.data) {
      if (scopedIds === null || scopedIds.has(entry.book_id)) {
        map.set(entry.book_id, entry.tags)
      }
    }
    return buildBookTagIndex(tagTreeRegion.data, map, locale)
  }, [
    tagTreeRegion.isReady,
    tagTreeRegion.data,
    tagIndexRegion.isReady,
    tagIndexRegion.data,
    groupId,
    groupTreeRegion.isReady,
    books,
    locale,
  ])

  const isLoading =
    enabled &&
    (bookshelfRegion.isLoading ||
      (groupId !== null && groupTreeRegion.isLoading) ||
      tagTreeRegion.isLoading ||
      tagIndexRegion.isLoading)

  return {
    books,
    index,
    loaded: tagIndexRegion.isReady ? books.length : 0,
    total: books.length,
    isLoading,
  }
}
