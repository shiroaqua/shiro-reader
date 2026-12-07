import { useLayoutEffect, useRef, type RefObject } from "react"
import { prefersReducedMotion } from "@shiro/ui-shared/features/books/use-bookshelf-drag"

interface GridFlipSnapshot {
  readonly scopeKey: string
  readonly layoutSignature: string
  readonly gridWidth: number
  readonly positions: ReadonlyMap<string, { readonly left: number; readonly top: number }>
}

/** Animates remaining bookshelf cards into place via scroll-invariant FLIP when items leave or reorder. */
export function useBookshelfGridFlip(
  gridRef: RefObject<HTMLUListElement | null>,
  scopeKey: string,
  layoutSignature: string,
  enabled: boolean
): void {
  const prevRef = useRef<GridFlipSnapshot | null>(null)

  useLayoutEffect(() => {
    const gridEl = gridRef.current
    if (!enabled || !gridEl) {
      prevRef.current = null
      return
    }

    const gridRect = gridEl.getBoundingClientRect()
    const nextPositions = new Map<string, { left: number; top: number }>()
    const nextElements = new Map<string, HTMLElement>()

    for (const el of gridEl.querySelectorAll<HTMLElement>(
      "[data-bookshelf-item-key]"
    )) {
      const key = el.dataset["bookshelfItemKey"]
      if (!key) continue
      const rect = el.getBoundingClientRect()
      nextPositions.set(key, {
        left: rect.left - gridRect.left,
        top: rect.top - gridRect.top,
      })
      nextElements.set(key, el)
    }

    const prev = prevRef.current
    if (
      prev &&
      prev.scopeKey === scopeKey &&
      prev.layoutSignature !== layoutSignature &&
      Math.abs(prev.gridWidth - gridRect.width) <= 1 &&
      !prefersReducedMotion()
    ) {
      for (const [key, nextPos] of nextPositions) {
        const prevPos = prev.positions.get(key)
        const el = nextElements.get(key)
        if (!prevPos || !el || typeof el.animate !== "function") continue
        const dx = prevPos.left - nextPos.left
        const dy = prevPos.top - nextPos.top
        if (Math.abs(dx) > 1 || Math.abs(dy) > 1) {
          el.animate(
            [
              { transform: `translate3d(${dx}px, ${dy}px, 0)` },
              { transform: "translate3d(0, 0, 0)" },
            ],
            {
              duration: 240,
              easing: "cubic-bezier(0.22, 1, 0.36, 1)",
            }
          )
        }
      }
    }

    prevRef.current = {
      scopeKey,
      layoutSignature,
      gridWidth: gridRect.width,
      positions: nextPositions,
    }
  }, [gridRef, scopeKey, layoutSignature, enabled])
}
