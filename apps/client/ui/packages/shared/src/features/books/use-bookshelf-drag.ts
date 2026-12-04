import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"

const DRAG_THRESHOLD_PX = 6

export type BookshelfDragPayload =
  | {
      readonly kind: "books"
      readonly bookIds: readonly string[]
      readonly sourceGroupIds: ReadonlySet<string | null>
      readonly label: string
    }
  | {
      readonly kind: "group"
      readonly groupId: string
      readonly currentParentId: string | null
      readonly descendantIds: ReadonlySet<string>
      readonly label: string
    }

function findScrollContainer(start: HTMLElement): HTMLElement | null {
  let current: HTMLElement | null = start.parentElement
  while (current) {
    const style = window.getComputedStyle(current)
    if (style.overflowY === "auto" || style.overflowY === "scroll") {
      return current
    }
    current = current.parentElement
  }
  return null
}

function canDropPayload(
  payload: BookshelfDragPayload,
  targetGroupId: string | null
): boolean {
  if (payload.kind === "books") {
    return (
      payload.sourceGroupIds.size > 1 ||
      !payload.sourceGroupIds.has(targetGroupId)
    )
  }
  if (targetGroupId === payload.currentParentId) return false
  if (targetGroupId !== null && payload.descendantIds.has(targetGroupId)) {
    return false
  }
  return true
}

function resolveDropTarget(
  payload: BookshelfDragPayload,
  clientX: number,
  clientY: number
): { element: HTMLElement; targetGroupId: string | null } | null {
  if (typeof document.elementFromPoint !== "function") return null
  const hit = document.elementFromPoint(clientX, clientY)
  const target = hit?.closest<HTMLElement>("[data-drop-group-target]")
  if (!target) return null
  const rawId = target.dataset["dropGroupId"]
  if (rawId === undefined) return null
  const targetGroupId = rawId === "" ? null : rawId
  if (!canDropPayload(payload, targetGroupId)) return null
  return { element: target, targetGroupId }
}

function createDragPreview(
  label: string,
  clientX: number,
  clientY: number
): HTMLDivElement {
  const preview = document.createElement("div")
  const text = document.createElement("span")
  text.textContent = label
  text.className = "min-w-0 truncate text-sm font-medium"
  preview.append(text)
  Object.assign(preview.style, {
    position: "fixed",
    left: `${clientX}px`,
    top: `${clientY}px`,
    display: "flex",
    alignItems: "center",
    gap: "0.5rem",
    width: "max-content",
    maxWidth: "min(16rem, calc(100vw - 2rem))",
    minHeight: "2.25rem",
    padding: "0.375rem 0.75rem",
    transform: "translate(-50%, -50%) scale(0.92)",
    transformOrigin: "center",
    opacity: "0.85",
    pointerEvents: "none",
    zIndex: "100",
    backgroundColor: "var(--popover)",
    color: "var(--popover-foreground)",
    border: "1px solid var(--border)",
    borderRadius: "0.5rem",
    boxShadow: "0 10px 28px rgb(0 0 0 / 0.16)",
  })
  preview.setAttribute("aria-hidden", "true")
  preview.inert = true
  document.body.append(preview)
  return preview
}

export function useBookshelfDrag({
  disabled = false,
  onDropBooks,
  onDropGroup,
}: {
  disabled?: boolean | undefined
  onDropBooks: (bookIds: readonly string[], targetGroupId: string | null) => void
  onDropGroup: (groupId: string, targetParentId: string | null) => void
}) {
  const [activeDrag, setActiveDrag] = useState<BookshelfDragPayload | null>(null)
  const dragCleanup = useRef<(() => void) | null>(null)
  const justDraggedRef = useRef(false)
  const clearClickTimerRef = useRef<number | undefined>(undefined)
  const dropBooksRef = useRef(onDropBooks)
  const dropGroupRef = useRef(onDropGroup)

  useEffect(() => {
    dropBooksRef.current = onDropBooks
    dropGroupRef.current = onDropGroup
  })

  useEffect(() => {
    return () => {
      dragCleanup.current?.()
      if (clearClickTimerRef.current !== undefined) {
        window.clearTimeout(clearClickTimerRef.current)
      }
    }
  }, [])

  const consumeDragClick = useCallback(() => {
    if (!justDraggedRef.current) return false
    justDraggedRef.current = false
    if (clearClickTimerRef.current !== undefined) {
      window.clearTimeout(clearClickTimerRef.current)
      clearClickTimerRef.current = undefined
    }
    return true
  }, [])

  const startDrag = useCallback(
    (payload: BookshelfDragPayload, event: ReactPointerEvent<HTMLElement>) => {
      if (
        disabled ||
        event.button !== 0 ||
        event.pointerType === "touch" ||
        isMobilePlatform() ||
        (event.target instanceof Element &&
          event.target.closest("button, input, a, [role='checkbox']"))
      ) {
        return
      }

      dragCleanup.current?.()
      const source = event.currentTarget
      const pointerId = event.pointerId
      const startX = event.clientX
      const startY = event.clientY
      let activated = false
      let preview: HTMLDivElement | null = null
      let highlighted: HTMLElement | null = null
      let scrollContainer: HTMLElement | null = null
      let scrollVelocity = 0
      let scrollFrame: number | undefined

      const setHighlight = (target: HTMLElement | null) => {
        if (target === highlighted) return
        highlighted?.removeAttribute("data-drop-active")
        target?.setAttribute("data-drop-active", "true")
        highlighted = target
      }

      const stepScroll = () => {
        if (!scrollContainer || scrollVelocity === 0) {
          scrollFrame = undefined
          return
        }
        scrollContainer.scrollTop += scrollVelocity
        scrollFrame = requestAnimationFrame(stepScroll)
      }

      const updateAutoScroll = (clientY: number) => {
        if (!scrollContainer) return
        const rect = scrollContainer.getBoundingClientRect()
        const edge = 48
        if (clientY < rect.top + edge) {
          scrollVelocity = -6
        } else if (clientY > rect.bottom - edge) {
          scrollVelocity = 6
        } else {
          scrollVelocity = 0
        }
        if (scrollVelocity !== 0 && scrollFrame === undefined) {
          scrollFrame = requestAnimationFrame(stepScroll)
        }
      }

      const markJustDragged = () => {
        justDraggedRef.current = true
        if (clearClickTimerRef.current !== undefined) {
          window.clearTimeout(clearClickTimerRef.current)
        }
        clearClickTimerRef.current = window.setTimeout(() => {
          justDraggedRef.current = false
          clearClickTimerRef.current = undefined
        }, 0)
      }

      const cleanup = () => {
        setHighlight(null)
        scrollVelocity = 0
        if (scrollFrame !== undefined) {
          cancelAnimationFrame(scrollFrame)
          scrollFrame = undefined
        }
        scrollContainer = null
        try {
          if (source.hasPointerCapture(pointerId)) {
            source.releasePointerCapture(pointerId)
          }
        } catch {
          // Element may already be detached.
        }
        preview?.remove()
        preview = null
        window.removeEventListener("pointermove", move)
        window.removeEventListener("pointerup", drop)
        window.removeEventListener("pointercancel", cancel)
        window.removeEventListener("blur", cancel)
        window.removeEventListener("keydown", onKeyDown, true)
        dragCleanup.current = null
        if (activated) {
          setActiveDrag(null)
          markJustDragged()
        }
      }

      const activate = (clientX: number, clientY: number) => {
        activated = true
        scrollContainer = findScrollContainer(source)
        try {
          source.setPointerCapture(pointerId)
        } catch {
          // Synthetic or detached pointer events may reject capture.
        }
        preview = createDragPreview(payload.label, clientX, clientY)
        setActiveDrag(payload)
      }

      const move = (pointer: PointerEvent) => {
        if (pointer.pointerId !== pointerId) return
        if (!activated) {
          if (
            Math.hypot(pointer.clientX - startX, pointer.clientY - startY) <
            DRAG_THRESHOLD_PX
          ) {
            return
          }
          activate(pointer.clientX, pointer.clientY)
        }
        if (preview) {
          preview.style.left = `${pointer.clientX}px`
          preview.style.top = `${pointer.clientY}px`
        }
        updateAutoScroll(pointer.clientY)
        const resolved = resolveDropTarget(
          payload,
          pointer.clientX,
          pointer.clientY
        )
        setHighlight(resolved?.element ?? null)
      }

      const drop = (pointer: PointerEvent) => {
        if (pointer.pointerId !== pointerId) return
        const resolved = activated
          ? resolveDropTarget(payload, pointer.clientX, pointer.clientY)
          : null
        cleanup()
        if (!resolved) return
        if (payload.kind === "books") {
          dropBooksRef.current(payload.bookIds, resolved.targetGroupId)
        } else {
          dropGroupRef.current(payload.groupId, resolved.targetGroupId)
        }
      }

      const cancel = () => {
        cleanup()
      }

      const onKeyDown = (key: KeyboardEvent) => {
        if (activated && key.key === "Escape") {
          key.preventDefault()
          key.stopPropagation()
          cleanup()
        }
      }

      dragCleanup.current = cleanup
      window.addEventListener("pointermove", move)
      window.addEventListener("pointerup", drop)
      window.addEventListener("pointercancel", cancel)
      window.addEventListener("blur", cancel)
      window.addEventListener("keydown", onKeyDown, true)
    },
    [disabled]
  )

  return {
    activeDrag,
    isDragging: activeDrag !== null,
    startDrag,
    consumeDragClick,
  }
}
