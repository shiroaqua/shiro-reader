import { notifyLocalError } from "@shiro/ui-shared/lib/error-notifications"
import type { Book } from "@shiro/ui-shared/lib/types"
import { normalizeBookFormat } from "../contracts/engine"

/** Return whether a book is cloud-synced without a downloaded local file. */
export function isUndownloadedCloudBook(
  book: Pick<Book, "sync_state" | "has_local_file">
): boolean {
  return book.sync_state === "cloud_synced" && !book.has_local_file
}

/** Return whether the given bookshelf item can currently be opened in the reader. */
export function isBookSupportedInReader(
  book: Pick<Book, "book_type"> &
    Partial<Pick<Book, "sync_state" | "has_local_file">>
): boolean {
  if (
    book.sync_state !== undefined &&
    book.has_local_file !== undefined &&
    isUndownloadedCloudBook({
      sync_state: book.sync_state,
      has_local_file: book.has_local_file,
    })
  ) {
    return false
  }
  return normalizeBookFormat(book.book_type) === "EPUB"
}

/** Validate reader launch eligibility before opening a tab or window, notifying on unsupported formats. */
export function assertBookSupportedInReader(
  book: Pick<Book, "book_type"> &
    Partial<Pick<Book, "sync_state" | "has_local_file">>
): boolean {
  if (
    book.sync_state !== undefined &&
    book.has_local_file !== undefined &&
    isUndownloadedCloudBook({
      sync_state: book.sync_state,
      has_local_file: book.has_local_file,
    })
  ) {
    return false
  }
  if (normalizeBookFormat(book.book_type) === "EPUB") {
    return true
  }
  notifyLocalError("local.reader.error.unsupported_format")
  return false
}
