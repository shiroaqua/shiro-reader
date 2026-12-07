import { useEffect, useRef, useState } from "react"
import { BookOpen } from "lucide-react"
import { getBookCoverProtocolUrl } from "@shiro/ui-shared/api/tauri-bridge"
import { cn } from "cn"

export function BookCover({
  bookId,
  eager = false,
  className,
  iconClassName,
  imageClassName,
}: {
  bookId: string
  eager?: boolean | undefined
  className?: string | undefined
  iconClassName?: string | undefined
  imageClassName?: string | undefined
}) {
  const containerRef = useRef<HTMLDivElement>(null)
  const [visible, setVisible] = useState(
    () => eager || typeof IntersectionObserver === "undefined"
  )
  const [failedUrl, setFailedUrl] = useState<string>()
  const effectiveVisible = eager || visible

  useEffect(() => {
    if (effectiveVisible || !containerRef.current) return
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          setVisible(true)
          observer.disconnect()
        }
      },
      { rootMargin: "200px" }
    )
    observer.observe(containerRef.current)
    return () => observer.disconnect()
  }, [effectiveVisible])

  const coverUrl = effectiveVisible ? getBookCoverProtocolUrl(bookId) : undefined

  return (
    <div
      ref={containerRef}
      data-slot="book-cover"
      className={cn(
        "relative overflow-hidden rounded-lg bg-muted select-none",
        className
      )}
    >
      {coverUrl && failedUrl !== coverUrl ? (
        <img
          src={coverUrl}
          alt=""
          draggable={false}
          loading={eager ? "eager" : "lazy"}
          decoding="async"
          className={cn("size-full object-cover", imageClassName)}
          onError={() => setFailedUrl(coverUrl)}
        />
      ) : (
        <div className="flex size-full items-center justify-center bg-muted text-muted-foreground">
          <BookOpen aria-hidden="true" className={cn("size-8 opacity-40", iconClassName)} />
        </div>
      )}
    </div>
  )
}
