import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { cn } from "cn"

export function GroupCover({
  previewBookIds,
  className,
  gridClassName,
  coverClassName,
  iconClassName,
}: {
  previewBookIds: readonly string[]
  className?: string | undefined
  gridClassName?: string | undefined
  coverClassName?: string | undefined
  iconClassName?: string | undefined
}) {
  return (
    <div
      data-slot="group-cover"
      className={cn(
        "relative overflow-hidden rounded-xl bg-secondary p-2",
        className
      )}
    >
      <div
        className={cn(
          "grid size-full grid-cols-2 grid-rows-2 gap-1.5",
          gridClassName
        )}
      >
        {previewBookIds.slice(0, 4).map((bookId) => (
          <BookCover
            key={bookId}
            bookId={bookId}
            className={cn(
              "size-full rounded-md",
              coverClassName
            )}
            iconClassName={cn("size-4", iconClassName)}
          />
        ))}
      </div>
    </div>
  )
}
