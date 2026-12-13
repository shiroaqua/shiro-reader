import { createElement } from "react"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { bookAnnotationStore } from "../../annotations/book-annotation-store"
import { highlightColorMemory } from "../../annotations/highlight-color-memory"
import { DEFAULT_HIGHLIGHT_COLOR } from "../../annotations/palette"
import { HighlightStyleIcon } from "../../components/highlight-style-icons"
import type { HighlightAppearance } from "../../contracts/annotations"
import type {
  SelectionActionPlugin,
  SelectionContext,
} from "../../contracts/selection"

export const BUILTIN_HIGHLIGHT_ACTION_ID = "builtin.highlight"

export const DEFAULT_HIGHLIGHT_APPEARANCE: HighlightAppearance = {
  style: "highlight",
  color: DEFAULT_HIGHLIGHT_COLOR,
}

export function isAnnotationEligible(ctx: SelectionContext): boolean {
  return ctx.locator !== null && ctx.text.trim().length > 0
}

export const highlightActionPlugin: SelectionActionPlugin = {
  id: BUILTIN_HIGHLIGHT_ACTION_ID,
  group: "annotation",
  order: 10,
  labelKey: "local.reader.highlight.style.highlight",
  iconOnly: true,
  renderIcon: () =>
    createElement(HighlightStyleIcon, {
      style: DEFAULT_HIGHLIGHT_APPEARANCE.style,
      color: DEFAULT_HIGHLIGHT_APPEARANCE.color,
    }),
  isAvailable: isAnnotationEligible,
  execute: async (ctx) => {
    if (!ctx.locator) return { outcome: "keep_open" }
    const spanId = createCommandId()
    const commandId = createCommandId()
    await bookAnnotationStore.addHighlight(
      {
        id: spanId,
        bookId: ctx.bookId,
        locator: ctx.locator,
        progression: ctx.progression ?? null,
        quote: ctx.text,
        appearance: {
          style: DEFAULT_HIGHLIGHT_APPEARANCE.style,
          color: highlightColorMemory.resolveColor(
            ctx.tabId,
            DEFAULT_HIGHLIGHT_APPEARANCE.style
          ),
        },
      },
      undefined,
      commandId
    )
    return { outcome: "open_subpanel" }
  },
}
