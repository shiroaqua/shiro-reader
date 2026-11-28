import { createElement } from "react"
import { bookAnnotationStore } from "../../annotations/book-annotation-store"
import {
  HIGHLIGHT_STYLES,
  getActiveHighlightColor,
  getHighlightStyleLabelKey,
  useActiveHighlightColor,
} from "../../annotations/palette"
import { HighlightStyleIcon } from "../../components/highlight-style-icons"
import type { HighlightStyle } from "../../contracts/annotations"
import type {
  SelectionActionPlugin,
  SelectionContext,
} from "../../contracts/selection"

function isAnnotationEligible(ctx: SelectionContext): boolean {
  return (
    ctx.locator !== null &&
    ctx.text.trim().length > 0 &&
    ctx.textOrigin === "original"
  )
}

function ActiveStyleIcon({ style }: { readonly style: HighlightStyle }) {
  const color = useActiveHighlightColor()
  return createElement(HighlightStyleIcon, { style, color })
}

function createStyleActionPlugin(
  style: HighlightStyle,
  order: number
): SelectionActionPlugin {
  return {
    id: `builtin.${style}`,
    group: "annotation",
    order,
    labelKey: getHighlightStyleLabelKey(style),
    iconOnly: true,
    renderIcon: () => createElement(ActiveStyleIcon, { style }),
    isAvailable: (ctx) => isAnnotationEligible(ctx),
    execute: async (ctx) => {
      if (!ctx.locator) return { outcome: "keep_open" }
      const color = getActiveHighlightColor()
      await bookAnnotationStore.createHighlight({
        bookId: ctx.bookId,
        locator: ctx.locator,
        progression: ctx.progression ?? null,
        quote: ctx.text,
        appearance: {
          style,
          color,
        },
      })
      return { outcome: "dismiss" }
    },
  }
}

export const highlightStylePlugins: readonly SelectionActionPlugin[] =
  HIGHLIGHT_STYLES.map((style, idx) =>
    createStyleActionPlugin(style, (idx + 1) * 10)
  )
