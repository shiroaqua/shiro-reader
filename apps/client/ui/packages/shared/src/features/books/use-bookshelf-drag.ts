import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
} from "react"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"

const DRAG_THRESHOLD_PX = 6
const DROP_SETTLE_MS = 190
const CANCEL_SETTLE_MS = 220
const DROP_RECEIVED_MS = 340

export interface DragPreviewItem {
  readonly kind: "book" | "group"
  readonly id: string
  readonly title: string
  readonly coverBookIds: readonly string[]
}

export interface BookshelfDragPayload {
  readonly items: readonly DragPreviewItem[]
  readonly bookIds: readonly string[]
  readonly groupIds: readonly string[]
  readonly bookSourceGroupIds: ReadonlyMap<string, string | null>
  readonly groupCurrentParentIds: ReadonlyMap<string, string | null>
  readonly groupDescendantIds: ReadonlySet<string>
  readonly summaryLabel: string
}

export type DropTargetStatus =
  | "valid"
  | "self_or_descendant"
  | "same_location"

export type BookshelfDragHoverStatus = "none" | DropTargetStatus

export type BookshelfDragOverlayState =
  | {
      readonly phase: "dragging"
      readonly payload: BookshelfDragPayload
      readonly hoverStatus: BookshelfDragHoverStatus
      readonly hoverTargetName: string | null
    }
  | {
      readonly phase: "dropping" | "cancelling"
      readonly payload: BookshelfDragPayload
      readonly fromX: number
      readonly fromY: number
      readonly toX: number
      readonly toY: number
    }

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  )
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

function getElementCenter(
  element: HTMLElement,
  fallbackX: number,
  fallbackY: number
): { x: number; y: number } {
  const rect = element.getBoundingClientRect()
  if (rect.width > 0 || rect.height > 0) {
    return {
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
    }
  }
  return { x: fallbackX, y: fallbackY }
}

/** Evaluates whether dropping `payload` onto `targetGroupId` is valid or blocked. */
export function evaluateDropTarget(
  payload: BookshelfDragPayload,
  targetGroupId: string | null
): DropTargetStatus {
  if (targetGroupId !== null && payload.groupDescendantIds.has(targetGroupId)) {
    return "self_or_descendant"
  }
  const hasMovableBook = payload.bookIds.some(
    (id) => payload.bookSourceGroupIds.get(id) !== targetGroupId
  )
  const hasMovableGroup = payload.groupIds.some(
    (id) => payload.groupCurrentParentIds.get(id) !== targetGroupId
  )
  if (!hasMovableBook && !hasMovableGroup) {
    return "same_location"
  }
  return "valid"
}

function resolveDropTarget(
  payload: BookshelfDragPayload,
  clientX: number,
  clientY: number
): {
  element: HTMLElement
  targetGroupId: string | null
  targetName: string
  status: DropTargetStatus
} | null {
  if (typeof document.elementFromPoint !== "function") return null
  const hit = document.elementFromPoint(clientX, clientY)
  const target = hit?.closest<HTMLElement>("[data-drop-group-target]")
  if (!target) return null
  const rawId = target.dataset["dropGroupId"]
  if (rawId === undefined) return null
  const targetGroupId = rawId === "" ? null : rawId
  const targetName = target.dataset["dropGroupName"] ?? ""
  return {
    element: target,
    targetGroupId,
    targetName,
    status: evaluateDropTarget(payload, targetGroupId),
  }
}

export function useBookshelfDrag({
  disabled = false,
  onDropItems,
}: {
  disabled?: boolean | undefined
  onDropItems: (
    payload: BookshelfDragPayload,
    targetGroupId: string | null
  ) => void
}) {
  const [activeDrag, setActiveDrag] = useState<BookshelfDragPayload | null>(
    null
  )
  const [overlayState, setOverlayState] =
    useState<BookshelfDragOverlayState | null>(null)
  const overlayElRef = useRef<HTMLDivElement | null>(null)
  const pointerPosRef = useRef<{ x: number; y: number }>({ x: 0, y: 0 })
  const dragCleanup = useRef<(() => void) | null>(null)
  const justDraggedRef = useRef(false)
  const clearClickTimerRef = useRef<number | undefined>(undefined)
  const settleTimerRef = useRef<number | undefined>(undefined)
  const receivedTimersRef = useRef<Map<HTMLElement, number>>(new Map())
  const dropItemsRef = useRef(onDropItems)

  useEffect(() => {
    dropItemsRef.current = onDropItems
  })

  useEffect(() => {
    const receivedTimers = receivedTimersRef.current
    return () => {
      dragCleanup.current?.()
      if (clearClickTimerRef.current !== undefined) {
        window.clearTimeout(clearClickTimerRef.current)
      }
      if (settleTimerRef.current !== undefined) {
        window.clearTimeout(settleTimerRef.current)
      }
      for (const [element, timer] of receivedTimers) {
        window.clearTimeout(timer)
        element.removeAttribute("data-drop-received")
      }
      receivedTimers.clear()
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
      if (settleTimerRef.current !== undefined) {
        window.clearTimeout(settleTimerRef.current)
        settleTimerRef.current = undefined
      }

      const source = event.currentTarget
      const pointerId = event.pointerId
      const startX = event.clientX
      const startY = event.clientY
      let latestX = startX
      let latestY = startY
      let originCenter = { x: startX, y: startY }
      let activated = false
      let highlightedEl: HTMLElement | null = null
      let highlightedAttr: "data-drop-active" | "data-drop-invalid" | null =
        null
      let lastHoverStatus: BookshelfDragHoverStatus = "none"
      let lastHoverTargetName: string | null = null
      let scrollContainer: HTMLElement | null = null
      let scrollVelocity = 0
      let scrollFrame: number | undefined

      const setHighlight = (
        target: HTMLElement | null,
        attr: "data-drop-active" | "data-drop-invalid" | null
      ) => {
        if (target === highlightedEl && attr === highlightedAttr) return
        if (highlightedEl && highlightedAttr) {
          highlightedEl.removeAttribute(highlightedAttr)
        }
        if (target && attr) {
          target.setAttribute(attr, "true")
        }
        highlightedEl = target
        highlightedAttr = attr
      }

      const refreshTarget = (clientX: number, clientY: number) => {
        const resolved = resolveDropTarget(payload, clientX, clientY)
        const nextAttr =
          resolved?.status === "valid"
            ? "data-drop-active"
            : resolved?.status === "self_or_descendant"
              ? "data-drop-invalid"
              : null
        setHighlight(nextAttr ? resolved!.element : null, nextAttr)

        const nextHoverStatus: BookshelfDragHoverStatus = resolved
          ? resolved.status
          : "none"
        const nextHoverTargetName =
          resolved?.status === "valid" ? resolved.targetName : null

        document.documentElement.dataset["bookshelfDragging"] =
          nextHoverStatus === "self_or_descendant" ? "invalid" : "true"

        if (
          nextHoverStatus !== lastHoverStatus ||
          nextHoverTargetName !== lastHoverTargetName
        ) {
          lastHoverStatus = nextHoverStatus
          lastHoverTargetName = nextHoverTargetName
          setOverlayState((current) =>
            current && current.phase === "dragging"
              ? {
                  ...current,
                  hoverStatus: nextHoverStatus,
                  hoverTargetName: nextHoverTargetName,
                }
              : current
          )
        }
      }

      const stepScroll = () => {
        if (!scrollContainer || scrollVelocity === 0) {
          scrollFrame = undefined
          return
        }
        const previousScrollTop = scrollContainer.scrollTop
        scrollContainer.scrollTop += scrollVelocity
        if (scrollContainer.scrollTop !== previousScrollTop) {
          refreshTarget(latestX, latestY)
        }
        scrollFrame = requestAnimationFrame(stepScroll)
      }

      const updateAutoScroll = (clientY: number) => {
        if (!scrollContainer) return
        const rect = scrollContainer.getBoundingClientRect()
        if (rect.height <= 0) return
        const edge = 56
        if (clientY < rect.top + edge) {
          const ratio = Math.min(
            1,
            Math.max(0, (rect.top + edge - clientY) / edge)
          )
          scrollVelocity = -(2 + ratio * 10)
        } else if (clientY > rect.bottom - edge) {
          const ratio = Math.min(
            1,
            Math.max(0, (clientY - (rect.bottom - edge)) / edge)
          )
          scrollVelocity = 2 + ratio * 10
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

      const cleanupSession = (
        overlayMode: "immediate" | "cancel" | "keep"
      ) => {
        setHighlight(null, null)
        delete document.documentElement.dataset["bookshelfDragging"]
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
        window.removeEventListener("pointermove", move)
        window.removeEventListener("pointerup", drop)
        window.removeEventListener("pointercancel", cancelWithSpring)
        window.removeEventListener("blur", cancelImmediately)
        window.removeEventListener("keydown", onKeyDown, true)
        dragCleanup.current = null
        if (!activated) return

        setActiveDrag(null)
        markJustDragged()

        if (overlayMode === "immediate") {
          setOverlayState(null)
        } else if (overlayMode === "cancel") {
          if (prefersReducedMotion()) {
            setOverlayState(null)
          } else {
            const targetCenter = source.isConnected
              ? getElementCenter(source, originCenter.x, originCenter.y)
              : originCenter
            setOverlayState({
              phase: "cancelling",
              payload,
              fromX: latestX,
              fromY: latestY,
              toX: targetCenter.x,
              toY: targetCenter.y,
            })
            settleTimerRef.current = window.setTimeout(() => {
              setOverlayState(null)
              settleTimerRef.current = undefined
            }, CANCEL_SETTLE_MS)
          }
        }
      }

      const activate = (clientX: number, clientY: number) => {
        activated = true
        originCenter = getElementCenter(source, startX, startY)
        window.getSelection()?.removeAllRanges()
        scrollContainer = findScrollContainer(source)
        try {
          source.setPointerCapture(pointerId)
        } catch {
          // Synthetic or detached pointer events may reject capture.
        }
        pointerPosRef.current = { x: clientX, y: clientY }
        document.documentElement.dataset["bookshelfDragging"] = "true"
        setActiveDrag(payload)
        setOverlayState({
          phase: "dragging",
          payload,
          hoverStatus: "none",
          hoverTargetName: null,
        })
      }

      const move = (pointer: PointerEvent) => {
        if (pointer.pointerId !== pointerId) return
        latestX = pointer.clientX
        latestY = pointer.clientY
        if (!activated) {
          if (
            Math.hypot(latestX - startX, latestY - startY) < DRAG_THRESHOLD_PX
          ) {
            return
          }
          activate(latestX, latestY)
        }
        pointerPosRef.current = { x: latestX, y: latestY }
        if (overlayElRef.current) {
          overlayElRef.current.style.transform = `translate3d(${latestX}px, ${latestY}px, 0)`
        }
        updateAutoScroll(latestY)
        refreshTarget(latestX, latestY)
      }

      const drop = (pointer: PointerEvent) => {
        if (pointer.pointerId !== pointerId) return
        latestX = pointer.clientX
        latestY = pointer.clientY
        const resolved = activated
          ? resolveDropTarget(payload, latestX, latestY)
          : null

        if (activated && resolved?.status === "valid") {
          const targetElement = resolved.element
          const targetCenter = getElementCenter(targetElement, latestX, latestY)

          const existingTimer = receivedTimersRef.current.get(targetElement)
          if (existingTimer !== undefined) {
            window.clearTimeout(existingTimer)
          }
          targetElement.removeAttribute("data-drop-received")
          void targetElement.offsetWidth
          targetElement.setAttribute("data-drop-received", "true")
          const timer = window.setTimeout(() => {
            targetElement.removeAttribute("data-drop-received")
            receivedTimersRef.current.delete(targetElement)
          }, DROP_RECEIVED_MS)
          receivedTimersRef.current.set(targetElement, timer)

          cleanupSession("keep")
          dropItemsRef.current(payload, resolved.targetGroupId)

          if (prefersReducedMotion()) {
            setOverlayState(null)
          } else {
            setOverlayState({
              phase: "dropping",
              payload,
              fromX: latestX,
              fromY: latestY,
              toX: targetCenter.x,
              toY: targetCenter.y,
            })
            settleTimerRef.current = window.setTimeout(() => {
              setOverlayState(null)
              settleTimerRef.current = undefined
            }, DROP_SETTLE_MS)
          }
          return
        }

        cleanupSession(activated ? "cancel" : "immediate")
      }

      const cancelWithSpring = () => {
        cleanupSession(activated ? "cancel" : "immediate")
      }

      const cancelImmediately = () => {
        cleanupSession("immediate")
      }

      const onKeyDown = (key: KeyboardEvent) => {
        if (activated && key.key === "Escape") {
          key.preventDefault()
          key.stopPropagation()
          cleanupSession("cancel")
        }
      }

      dragCleanup.current = cancelImmediately
      window.addEventListener("pointermove", move)
      window.addEventListener("pointerup", drop)
      window.addEventListener("pointercancel", cancelWithSpring)
      window.addEventListener("blur", cancelImmediately)
      window.addEventListener("keydown", onKeyDown, true)
    },
    [disabled]
  )

  return {
    activeDrag,
    isDragging: activeDrag !== null,
    overlayState,
    overlayElRef,
    pointerPosRef,
    startDrag,
    consumeDragClick,
  }
}
