import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { cn } from "cn"

export function GroupCover({
  previewBookIds,
  eager = false,
  className,
  gridClassName,
  coverClassName,
  iconClassName,
}: {
  previewBookIds: readonly string[]
  eager?: boolean | undefined
  className?: string | undefined
  gridClassName?: string | undefined
  coverClassName?: string | undefined
  iconClassName?: string | undefined
}) {
  return (
    <div
      data-slot="group-cover"
      className={cn(
        "relative overflow-hidden rounded-xl bg-secondary p-2 select-none",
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
            eager={eager}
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
