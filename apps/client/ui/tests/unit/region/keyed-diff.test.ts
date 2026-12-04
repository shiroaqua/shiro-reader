import { describe, expect, it } from "vitest"
import {
  applyKeyedDiff,
  createKeyedSnapshotState,
  fromRegionKey,
  getRegionItemKey,
  isKeyedRegion,
  regionsEqual,
  toRegionKey,
} from "@shiro/ui-shared/region"
import {
  buildArchivedBookItem,
  buildArchivedGroupItem,
  buildBook,
  buildBookTagIndexEntry,
} from "../../support/builders"

describe("keyed-diff and region key utilities", () => {
  it("encodes and decodes all 8 LibraryRegion variants deterministically", () => {
    const regions = [
      { kind: "bookshelf" as const },
      { kind: "archived_items" as const },
      { kind: "group_tree" as const },
      { kind: "tag_tree" as const },
      { kind: "bookshelf_tag_index" as const },
      { kind: "book_detail" as const, bookId: "book:with:colons" },
      { kind: "book_bookmarks" as const, bookId: "book-1" },
      { kind: "book_highlights" as const, bookId: "book-1" },
    ]

    for (const region of regions) {
      const key = toRegionKey(region)
      const roundTripped = fromRegionKey(key)
      expect(roundTripped).toEqual(region)
      expect(regionsEqual(region, roundTripped)).toBe(true)
    }

    expect(isKeyedRegion({ kind: "bookshelf" })).toBe(true)
    expect(isKeyedRegion({ kind: "archived_items" })).toBe(true)
    expect(isKeyedRegion({ kind: "bookshelf_tag_index" })).toBe(true)
    expect(isKeyedRegion({ kind: "group_tree" })).toBe(false)
    expect(isKeyedRegion({ kind: "tag_tree" })).toBe(false)
    expect(isKeyedRegion({ kind: "book_detail", bookId: "b1" })).toBe(false)
  })

  it("merges upserts and removals while preserving === object identity for untouched items", () => {
    const b1 = buildBook({ id: "b1", title: "Book 1" })
    const b2 = buildBook({ id: "b2", title: "Book 2" })
    const b3 = buildBook({ id: "b3", title: "Book 3" })

    const snap = createKeyedSnapshotState(1, [b1, b2, b3], (item) =>
      getRegionItemKey("bookshelf", item)
    )
    expect(snap.items).toHaveLength(3)
    expect(snap.items[0]).toBe(b1)
    expect(snap.items[1]).toBe(b2)
    expect(snap.items[2]).toBe(b3)

    const b2Renamed = buildBook({ id: "b2", title: "Book 2 (Updated)" })
    const b4Added = buildBook({ id: "b4", title: "Book 4" })

    const outcome = applyKeyedDiff(
      snap,
      {
        baseRev: 1,
        rev: 2,
        upserts: [b2Renamed, b4Added],
        removed: ["b3"],
      },
      (item) => getRegionItemKey("bookshelf", item)
    )

    expect(outcome.status).toBe("applied")
    if (outcome.status !== "applied") return

    expect(outcome.changed).toBe(true)
    expect(outcome.state.rev).toBe(2)
    expect(outcome.state.items.map((b) => b.id)).toEqual(["b1", "b2", "b4"])
    // Untouched b1 keeps exact JS object reference!
    expect(outcome.state.items[0]).toBe(b1)
    expect(outcome.state.items[1]).toBe(b2Renamed)
    expect(outcome.state.items[2]).toBe(b4Added)
  })

  it("advances rev without reallocating items array when diff has no effective changes", () => {
    const entry1 = buildBookTagIndexEntry({
      book_id: "b1",
      tags: [{ tag_id: "t1", value: null }],
    })
    const snap = createKeyedSnapshotState(3, [entry1], (item) =>
      getRegionItemKey("bookshelf_tag_index", item)
    )

    const noopOutcome = applyKeyedDiff(
      snap,
      {
        baseRev: 3,
        rev: 4,
        upserts: [],
        removed: ["non-existent"],
      },
      (item) => getRegionItemKey("bookshelf_tag_index", item)
    )

    expect(noopOutcome.status).toBe("applied")
    if (noopOutcome.status !== "applied") return
    expect(noopOutcome.changed).toBe(false)
    expect(noopOutcome.state.rev).toBe(4)
    expect(noopOutcome.state.items).toBe(snap.items)
  })

  it("reports gap when snapshot has not arrived or baseRev mismatches current rev", () => {
    const b1 = buildBook({ id: "b1" })
    expect(
      applyKeyedDiff(
        null,
        { baseRev: 1, rev: 2, upserts: [b1], removed: [] },
        (item) => item.id
      )
    ).toEqual({ status: "gap" })

    const snap = createKeyedSnapshotState(2, [b1], (item) => item.id)
    expect(
      applyKeyedDiff(
        snap,
        { baseRev: 5, rev: 6, upserts: [], removed: ["b1"] },
        (item) => item.id
      )
    ).toEqual({ status: "gap" })
  })

  it("disambiguates archived book and group items sharing the same UUID via kind-prefixed keys", () => {
    const sharedId = "shared-uuid-1"
    const bookItem = buildArchivedBookItem({ id: sharedId, title: "Shared Book" })
    const groupItem = buildArchivedGroupItem({ id: sharedId, name: "Shared Group" })

    expect(getRegionItemKey("archived_items", bookItem)).toBe(`book:${sharedId}`)
    expect(getRegionItemKey("archived_items", groupItem)).toBe(`group:${sharedId}`)

    const snap = createKeyedSnapshotState(1, [bookItem, groupItem], (item) =>
      getRegionItemKey("archived_items", item)
    )
    expect(snap.items).toHaveLength(2)

    const outcome = applyKeyedDiff(
      snap,
      {
        baseRev: 1,
        rev: 2,
        upserts: [],
        removed: [`book:${sharedId}`],
      },
      (item) => getRegionItemKey("archived_items", item)
    )
    expect(outcome.status).toBe("applied")
    if (outcome.status !== "applied") return
    expect(outcome.changed).toBe(true)
    expect(outcome.state.items).toEqual([groupItem])
  })
})
