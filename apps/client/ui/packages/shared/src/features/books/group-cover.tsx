import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { cn } from "cn"

export interface GroupCoverPreviewBook {
  readonly id: string
  readonly has_local_file: boolean
}

export function GroupCover({
  previewBooks,
  className,
  gridClassName,
  coverClassName,
  iconClassName,
}: {
  previewBooks: readonly GroupCoverPreviewBook[]
  className?: string | undefined
  gridClassName?: string | undefined
  coverClassName?: string | undefined
  iconClassName?: string | undefined
}) {
  return (
    <div
      data-slot="group-cover"
      className={cn(
        "relative overflow-hidden rounded-xl border bg-muted/55 p-2",
        className
      )}
    >
      <div
        className={cn(
          "grid size-full grid-cols-2 grid-rows-2 gap-1.5",
          gridClassName
        )}
      >
        {previewBooks.slice(0, 4).map((book) => (
          <BookCover
            key={book.id}
            bookId={book.id}
            hasLocalFile={book.has_local_file}
            className={cn(
              "size-full rounded-md border-border/60",
              coverClassName
            )}
            iconClassName={cn("size-4", iconClassName)}
          />
        ))}
      </div>
    </div>
  )
}
