import type { UUID } from "@shiro/ui-shared/lib/types"
import type { BookmarkLocator, HighlightLocator } from "./engine"

export type HighlightStyle =
  | "highlight"
  | "underline"
  | "wavy_underline"
  | "strikethrough"

export interface HighlightAppearance {
  readonly style: HighlightStyle
  readonly color?: string | null | undefined
}

export interface BookmarkItem {
  readonly id: UUID
  readonly book_id: UUID
  readonly locator: BookmarkLocator
  readonly progression: number | null
  readonly label: string | null
  readonly created_at: string
  readonly updated_at: string
}

export interface HighlightItem {
  readonly id: UUID
  readonly book_id: UUID
  readonly locator: HighlightLocator
  readonly progression: number | null
  readonly quote: string
  readonly appearance: HighlightAppearance
  readonly created_at: string
  readonly updated_at: string
}

export interface SectionFilterParams {
  readonly href?: string | undefined
  readonly pageIndex?: number | undefined
}

export interface AddBookmarkInput {
  readonly id?: UUID | undefined
  readonly bookId: UUID
  readonly locator: BookmarkLocator
  readonly progression?: number | null | undefined
  readonly label?: string | null | undefined
}

export interface AddHighlightInput {
  readonly id?: UUID | undefined
  readonly bookId: UUID
  readonly locator: HighlightLocator
  readonly progression?: number | null | undefined
  readonly quote: string
  readonly appearance: HighlightAppearance
}
