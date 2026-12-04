import { useMemo } from "react"
import {
  buildBookTagIndex,
  type BookTagIndex,
} from "@shiro/ui-shared/lib/book-search"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book, BookTag } from "@shiro/ui-shared/lib/types"
import { useLibraryRegion } from "@shiro/ui-shared/region"

const EMPTY_BOOKS: Book[] = []

/**
 * Subscribes to the bookshelf, tag tree, and bookshelf tag index regions
 * when `enabled` turns true, building an in-memory search index without N+1 requests.
 */
export function useBookTagIndex(enabled: boolean): {
  books: Book[]
  index: BookTagIndex | null
  loaded: number
  total: number
  isLoading: boolean
} {
  const { locale } = useTranslation()
  const bookshelfRegion = useLibraryRegion({ kind: "bookshelf" })
  const tagTreeRegion = useLibraryRegion(enabled ? { kind: "tag_tree" } : null)
  const tagIndexRegion = useLibraryRegion(
    enabled ? { kind: "bookshelf_tag_index" } : null
  )

  const books = bookshelfRegion.data ?? EMPTY_BOOKS

  const index = useMemo(() => {
    if (!tagTreeRegion.isReady || !tagIndexRegion.isReady) return null
    const map = new Map<string, BookTag[]>()
    for (const entry of tagIndexRegion.data) {
      map.set(entry.book_id, entry.tags)
    }
    return buildBookTagIndex(tagTreeRegion.data, map, locale)
  }, [
    tagTreeRegion.isReady,
    tagTreeRegion.data,
    tagIndexRegion.isReady,
    tagIndexRegion.data,
    locale,
  ])

  const isLoading =
    enabled &&
    (bookshelfRegion.isLoading ||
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
