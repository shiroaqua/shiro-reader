import type {
  BookSpanItemDto_Serialize,
  BookmarkItemDto_Serialize,
  HighlightAppearanceDto_Serialize,
  HighlightStyleDto,
} from "@shiro/ui-shared/api/bindings"
import type { UUID } from "@shiro/ui-shared/lib/types"
import type { BookmarkLocator, HighlightLocator } from "./engine"

export type HighlightStyle = HighlightStyleDto

export type HighlightAppearance = HighlightAppearanceDto_Serialize

export type BookmarkItem = BookmarkItemDto_Serialize

export type HighlightItem = BookSpanItemDto_Serialize

export interface SectionFilterParams {
  readonly href?: string | undefined
  readonly pageIndex?: number | undefined
}

export interface AddBookmarkInput {
  readonly id: UUID
  readonly bookId: UUID
  readonly locator: BookmarkLocator
  readonly progression?: number | null | undefined
  readonly label?: string | null | undefined
}

export interface AddHighlightInput {
  readonly id: UUID
  readonly bookId: UUID
  readonly locator: HighlightLocator
  readonly progression?: number | null | undefined
  readonly quote: string
  readonly appearance: HighlightAppearance
}
