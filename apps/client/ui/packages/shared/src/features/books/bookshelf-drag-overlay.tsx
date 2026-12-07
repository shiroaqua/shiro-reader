import { useLayoutEffect, useRef, type RefObject } from "react"
import { createPortal } from "react-dom"
import { ArrowRight, Ban } from "lucide-react"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { GroupCover } from "@shiro/ui-shared/features/books/group-cover"
import type { BookshelfDragOverlayState } from "@shiro/ui-shared/features/books/use-bookshelf-drag"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"

const STACK_LAYER_CLASSES = [
  "z-30 rotate-0 scale-100 opacity-100",
  "z-20 -translate-x-2 -translate-y-1 -rotate-5 scale-[0.95] opacity-85",
  "z-10 translate-x-2.5 -translate-y-1.5 rotate-6 scale-[0.92] opacity-70",
] as const

export function BookshelfDragOverlay({
  state,
  overlayElRef,
  pointerPosRef,
}: {
  state: BookshelfDragOverlayState | null
  overlayElRef: RefObject<HTMLDivElement | null>
  pointerPosRef: RefObject<{ x: number; y: number }>
}) {
  const { t } = useTranslation()
  const innerElRef = useRef<HTMLDivElement | null>(null)

  useLayoutEffect(() => {
    const outerEl = overlayElRef.current
    const innerEl = innerElRef.current
    if (!state || !outerEl || !innerEl) return

    if (state.phase === "dragging") {
      outerEl.style.transform = `translate3d(${pointerPosRef.current.x}px, ${pointerPosRef.current.y}px, 0)`
      return
    }

    if (
      typeof outerEl.animate !== "function" ||
      typeof innerEl.animate !== "function"
    ) {
      return
    }

    const isDropping = state.phase === "dropping"
    const duration = isDropping ? 190 : 220
    const easing = "cubic-bezier(0.22, 1, 0.36, 1)"

    const outerAnim = outerEl.animate(
      [
        { transform: `translate3d(${state.fromX}px, ${state.fromY}px, 0)` },
        { transform: `translate3d(${state.toX}px, ${state.toY}px, 0)` },
      ],
      { duration, easing, fill: "forwards" }
    )
    const innerAnim = innerEl.animate(
      [
        { transform: "translate(-50%, -50%) scale(1)", opacity: 0.96 },
        {
          transform: isDropping
            ? "translate(-50%, -50%) scale(0.28)"
            : "translate(-50%, -50%) scale(0.92)",
          opacity: 0,
        },
      ],
      { duration, easing, fill: "forwards" }
    )

    return () => {
      outerAnim.cancel()
      innerAnim.cancel()
    }
  }, [state, overlayElRef, pointerPosRef])

  if (!state || typeof document === "undefined") return null

  const { payload } = state
  const previewItems = payload.items.slice(0, 3)
  const totalCount = payload.items.length
  const hoverStatus = state.phase === "dragging" ? state.hoverStatus : "none"
  const hoverTargetName =
    state.phase === "dragging" ? state.hoverTargetName : null

  return createPortal(
    <div
      ref={overlayElRef}
      aria-hidden="true"
      inert
      data-slot="bookshelf-drag-overlay"
      data-drag-phase={state.phase}
      data-drop-hover-status={hoverStatus}
      className="pointer-events-none fixed top-0 left-0 z-100 will-change-transform"
    >
      <div
        ref={innerElRef}
        className={cn(
          "flex -translate-x-1/2 -translate-y-1/2 flex-col items-center gap-2",
          state.phase === "dragging" &&
            "animate-[bookshelf-drag-enter_150ms_cubic-bezier(0.22,1,0.36,1)]"
        )}
      >
        <div className="relative h-[5.6rem] w-16">
          {previewItems
            .slice()
            .reverse()
            .map((item, reversedIndex) => {
              const stackIndex = previewItems.length - 1 - reversedIndex
              return (
                <div
                  key={`${item.kind}:${item.id}`}
                  className={cn(
                    "absolute inset-0 overflow-hidden rounded-lg bg-popover p-0.5 shadow-overlay ring-1 ring-border/80",
                    STACK_LAYER_CLASSES[stackIndex]
                  )}
                >
                  {item.kind === "book" ? (
                    <BookCover
                      bookId={item.id}
                      eager
                      className="size-full rounded-md"
                      iconClassName="size-5"
                    />
                  ) : (
                    <GroupCover
                      previewBookIds={item.coverBookIds}
                      eager
                      className="size-full rounded-md p-1"
                      gridClassName="gap-0.5"
                      coverClassName="rounded-xs"
                      iconClassName="size-2.5"
                    />
                  )}
                </div>
              )
            })}
          {totalCount > 1 && (
            <span
              data-slot="bookshelf-drag-count"
              className="absolute -top-2 -right-2 z-40 flex h-6 min-w-6 items-center justify-center rounded-full bg-primary px-1.5 text-xs font-semibold text-primary-foreground tabular-nums shadow-raised ring-2 ring-background"
            >
              {totalCount}
            </span>
          )}
        </div>
        {state.phase === "dragging" && (
          <div
            data-slot="bookshelf-drag-action"
            className={cn(
              "flex max-w-[min(16rem,calc(100vw-2rem))] items-center gap-1.5 rounded-lg bg-popover/95 px-2.5 py-1 text-xs font-medium text-popover-foreground shadow-raised backdrop-blur-xs",
              hoverStatus === "valid" && "ring-1 ring-primary/40",
              hoverStatus === "self_or_descendant" &&
                "ring-1 ring-destructive/45",
              hoverStatus === "same_location" && "text-muted-foreground"
            )}
          >
            {hoverStatus === "valid" && hoverTargetName !== null ? (
              <>
                <ArrowRight
                  aria-hidden="true"
                  className="size-3.5 shrink-0 text-accent-foreground"
                />
                <span className="truncate">
                  {t("local.group.drag_move_to").replace(
                    "{name}",
                    hoverTargetName
                  )}
                </span>
              </>
            ) : hoverStatus === "self_or_descendant" ? (
              <>
                <Ban
                  aria-hidden="true"
                  className="size-3.5 shrink-0 text-destructive"
                />
                <span className="truncate">
                  {t("local.group.drag_invalid_self")}
                </span>
              </>
            ) : hoverStatus === "same_location" ? (
              <span className="truncate">
                {t("local.group.drag_already_here")}
              </span>
            ) : (
              <span className="truncate">{payload.summaryLabel}</span>
            )}
          </div>
        )}
      </div>
    </div>,
    document.body
  )
}
