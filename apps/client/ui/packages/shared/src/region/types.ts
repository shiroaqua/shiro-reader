import type {
  BookmarkItem,
  HighlightItem,
} from "@shiro/ui-shared/features/reader/contracts/annotations"
import type {
  ArchivedItem,
  Book,
  BookDetail,
  BookTagIndexEntry,
  ConflictInboxItem,
  CrossDeviceProgressPrompt,
  GroupTreeNode,
  SyncStatusSnapshot,
  TagTreeNode,
} from "@shiro/ui-shared/lib/types"

export type LibraryRegion =
  | { readonly kind: "bookshelf" }
  | { readonly kind: "archived_items" }
  | { readonly kind: "group_tree" }
  | { readonly kind: "tag_tree" }
  | { readonly kind: "bookshelf_tag_index" }
  | { readonly kind: "book_detail"; readonly bookId: string }
  | { readonly kind: "book_bookmarks"; readonly bookId: string }
  | { readonly kind: "book_highlights"; readonly bookId: string }

export type LibraryRegionKind = LibraryRegion["kind"]

export type KeyedRegionKind =
  | "bookshelf"
  | "archived_items"
  | "bookshelf_tag_index"
  | "book_bookmarks"
  | "book_highlights"

export type SnapshotOnlyRegionKind = "group_tree" | "tag_tree" | "book_detail"

export type RegionByKind<K extends LibraryRegionKind> = Extract<
  LibraryRegion,
  { readonly kind: K }
>

export interface RegionItemMap {
  readonly bookshelf: Book
  readonly archived_items: ArchivedItem
  readonly bookshelf_tag_index: BookTagIndexEntry
  readonly book_bookmarks: BookmarkItem
  readonly book_highlights: HighlightItem
}

export interface RegionDataMap {
  readonly bookshelf: Book[]
  readonly archived_items: ArchivedItem[]
  readonly group_tree: GroupTreeNode[]
  readonly tag_tree: TagTreeNode[]
  readonly bookshelf_tag_index: BookTagIndexEntry[]
  readonly book_detail: BookDetail | null
  readonly book_bookmarks: BookmarkItem[]
  readonly book_highlights: HighlightItem[]
}

export interface RegionSnapshotPayloadMap {
  readonly bookshelf: readonly Book[]
  readonly archived_items: readonly ArchivedItem[]
  readonly group_tree: readonly GroupTreeNode[]
  readonly tag_tree: readonly TagTreeNode[]
  readonly bookshelf_tag_index: readonly BookTagIndexEntry[]
  readonly book_detail: BookDetail | null
  readonly book_bookmarks: readonly BookmarkItem[]
  readonly book_highlights: readonly HighlightItem[]
}

export type RegionValue<R extends LibraryRegion> = RegionDataMap[R["kind"]]

export type LibraryRegionSnapshotFrame<
  K extends LibraryRegionKind = LibraryRegionKind,
> = {
  [P in K]: {
    readonly frame: "snapshot"
    readonly region: RegionByKind<P>
    readonly rev: number
    readonly data: RegionSnapshotPayloadMap[P]
  }
}[K]

export type LibraryRegionKeyedDiffFrame<
  K extends KeyedRegionKind = KeyedRegionKind,
> = {
  [P in K]: {
    readonly frame: "keyed_diff"
    readonly region: RegionByKind<P>
    readonly baseRev: number
    readonly rev: number
    readonly upserts: readonly RegionItemMap[P][]
    readonly removed: readonly string[]
  }
}[K]

export type LibraryRegionFrame =
  | LibraryRegionSnapshotFrame
  | LibraryRegionKeyedDiffFrame

export type RegionKey =
  | "bookshelf"
  | "archived_items"
  | "group_tree"
  | "tag_tree"
  | "bookshelf_tag_index"
  | `book_detail:${string}`
  | `book_bookmarks:${string}`
  | `book_highlights:${string}`

export interface LibraryRegionIdleState {
  readonly status: "idle"
  readonly isLoading: false
  readonly isReady: false
  readonly data: undefined
  readonly rev: null
}

export interface LibraryRegionLoadingState {
  readonly status: "loading"
  readonly isLoading: true
  readonly isReady: false
  readonly data: undefined
  readonly rev: null
}

export interface LibraryRegionReadyState<T> {
  readonly status: "ready"
  readonly isLoading: false
  readonly isReady: true
  readonly data: T
  readonly rev: number
}

export type LibraryRegionActiveState<T> =
  | LibraryRegionLoadingState
  | LibraryRegionReadyState<T>

export type LibraryRegionState<T> =
  | LibraryRegionIdleState
  | LibraryRegionLoadingState
  | LibraryRegionReadyState<T>

export interface SubscribeRegionOptions {
  readonly immediate?: boolean | undefined
  readonly graceMs?: number | undefined
}

export function toRegionKey(region: LibraryRegion): RegionKey {
  switch (region.kind) {
    case "bookshelf":
    case "archived_items":
    case "group_tree":
    case "tag_tree":
    case "bookshelf_tag_index":
      return region.kind
    case "book_detail":
      return `book_detail:${region.bookId}`
    case "book_bookmarks":
      return `book_bookmarks:${region.bookId}`
    case "book_highlights":
      return `book_highlights:${region.bookId}`
  }
}

export function fromRegionKey(key: RegionKey): LibraryRegion {
  if (key === "bookshelf") return { kind: "bookshelf" }
  if (key === "archived_items") return { kind: "archived_items" }
  if (key === "group_tree") return { kind: "group_tree" }
  if (key === "tag_tree") return { kind: "tag_tree" }
  if (key === "bookshelf_tag_index") return { kind: "bookshelf_tag_index" }
  if (key.startsWith("book_detail:")) {
    return { kind: "book_detail", bookId: key.slice("book_detail:".length) }
  }
  if (key.startsWith("book_bookmarks:")) {
    return {
      kind: "book_bookmarks",
      bookId: key.slice("book_bookmarks:".length),
    }
  }
  return {
    kind: "book_highlights",
    bookId: key.slice("book_highlights:".length),
  }
}

export function regionsEqual(a: LibraryRegion, b: LibraryRegion): boolean {
  return toRegionKey(a) === toRegionKey(b)
}

export function isKeyedRegion(
  region: LibraryRegion
): region is RegionByKind<KeyedRegionKind> {
  return (
    region.kind === "bookshelf" ||
    region.kind === "archived_items" ||
    region.kind === "bookshelf_tag_index" ||
    region.kind === "book_bookmarks" ||
    region.kind === "book_highlights"
  )
}

export interface CasTransferProgressSnapshot {
  readonly totalPending: number
  readonly completed: number
}

export type ClientNotificationEvent =
  | {
      readonly event: "sync_status_updated"
      readonly payload: SyncStatusSnapshot
    }
  | {
      readonly event: "conflict_inbox_updated"
      readonly payload: readonly ConflictInboxItem[]
    }
  | {
      readonly event: "cross_device_progress"
      readonly payload: CrossDeviceProgressPrompt
    }
  | {
      readonly event: "cas_transfer_progress"
      readonly payload: CasTransferProgressSnapshot
    }
