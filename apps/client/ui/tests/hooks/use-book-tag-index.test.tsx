import { act, renderHook, waitFor } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import { library } from "@shiro/ui-shared/api/library"
import { useBookTagIndex } from "@shiro/ui-shared/features/books/use-book-tag-index"
import { makeBook, makeBookTag, makeTagNode } from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { tauriTestHost } from "../support/mock-tauri"

describe("useBookTagIndex", () => {
  it("defers tag_tree and bookshelf_tag_index region subscriptions until enabled turns true", async () => {
    const book = makeBook({ id: "b1", title: "Dune" })
    const tag = makeTagNode({
      id: "t1",
      name: "SciFi",
      value_rule: { kind: "flag_only" },
    })
    const fakeLibrary = new FakeLibrary()
      .seedBooks([book])
      .seedTags([tag])
      .seedBindings("b1", [makeBookTag("t1")])
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result, rerender } = renderHook(
      ({ enabled }: { enabled: boolean }) => useBookTagIndex(enabled),
      { initialProps: { enabled: false } }
    )

    await waitFor(() => {
      expect(result.current.books).toHaveLength(1)
    })

    const initialSubscribedKinds = tauriTestHost
      .invokeCalls("library_subscribe")
      .map((call) => (call.args?.region as { kind: string }).kind)
    expect(initialSubscribedKinds).toEqual(["bookshelf"])
    expect(result.current.index).toBeNull()
    expect(result.current.isLoading).toBe(false)

    rerender({ enabled: true })

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false)
      expect(result.current.index).not.toBeNull()
    })

    const subscribedKinds = tauriTestHost
      .invokeCalls("library_subscribe")
      .map((call) => (call.args?.region as { kind: string }).kind)
    expect(subscribedKinds).toContain("tag_tree")
    expect(subscribedKinds).toContain("bookshelf_tag_index")
    expect(result.current.loaded).toBe(1)
    expect(result.current.total).toBe(1)
    expect(result.current.index?.bookCountByTag.get("t1")).toBe(1)
  })

  it("indexes large bookshelves via single bookshelf_tag_index region without N+1 per-book queries", async () => {
    const books = Array.from({ length: 15 }, (_, idx) =>
      makeBook({ id: `book-${idx}`, title: `Book ${idx}` })
    )
    const tag = makeTagNode({
      id: "t-series",
      name: "Series",
      value_rule: { kind: "free_text" },
    })
    const fakeLibrary = new FakeLibrary().seedBooks(books).seedTags([tag])
    for (let idx = 0; idx < 10; idx += 1) {
      fakeLibrary.seedBindings(`book-${idx}`, [makeBookTag("t-series", "Foundation")])
    }
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => useBookTagIndex(true))

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false)
      expect(result.current.index).not.toBeNull()
    })

    expect(tauriTestHost.invokeCalls("library_subscribe")).toHaveLength(3)
    expect(result.current.loaded).toBe(15)
    expect(result.current.total).toBe(15)
    expect(result.current.index?.bookCountByTag.get("t-series")).toBe(10)
    expect(
      result.current.index?.valuesByTag.get("t-series")?.get("Foundation")
    ).toBe(10)
  })

  it("reactively updates tag counts and tag names when bindings and tags change", async () => {
    const b1 = makeBook({ id: "b1", title: "Book One" })
    const b2 = makeBook({ id: "b2", title: "Book Two" })
    const tag = makeTagNode({
      id: "t1",
      name: "DraftName",
      value_rule: { kind: "flag_only" },
    })
    const fakeLibrary = new FakeLibrary()
      .seedBooks([b1, b2])
      .seedTags([tag])
      .seedBindings("b1", [makeBookTag("t1")])
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => useBookTagIndex(true))

    await waitFor(() => {
      expect(result.current.index?.bookCountByTag.get("t1")).toBe(1)
    })

    await act(async () => {
      await library.bookshelf.book.bindTag("b2", { tag_id: "t1", value: null })
      await library.tag.rename("t1", "FinalName")
    })

    await waitFor(() => {
      expect(result.current.index?.bookCountByTag.get("t1")).toBe(2)
      expect(result.current.index?.tagsByName.has("FinalName")).toBe(true)
    })

    await act(async () => {
      await library.bookshelf.book.unbindTag("b1", "t1")
    })

    await waitFor(() => {
      expect(result.current.index?.bookCountByTag.get("t1")).toBe(1)
    })
  })

  it("indexes conflict-split tag names and regex-constrained TagValueRule contracts", async () => {
    const b1 = makeBook({ id: "b1", title: "Dune" })
    const splitFlagTag = makeTagNode({
      id: "t-split-flag",
      name: "SciFi (1)",
      value_rule: { kind: "flag_only" },
    })
    const splitRegexTag = makeTagNode({
      id: "t-split-code",
      name: "Code (2)",
      value_rule: { kind: "regex_constrained", pattern: "^[A-Z]{2}-[0-9]{3}$" },
    })
    const fakeLibrary = new FakeLibrary()
      .seedBooks([b1])
      .seedTags([splitFlagTag, splitRegexTag])
      .seedBindings("b1", [
        makeBookTag("t-split-flag"),
        makeBookTag("t-split-code", "AB-123"),
      ])
    tauriTestHost.attachLibrary(fakeLibrary)

    const { result } = renderHook(() => useBookTagIndex(true))

    await waitFor(() => {
      expect(result.current.isLoading).toBe(false)
      expect(result.current.index).not.toBeNull()
    })

    const indexedFlag = result.current.index?.tags.find(
      (entry) => entry.tag.id === "t-split-flag"
    )
    const indexedCode = result.current.index?.tags.find(
      (entry) => entry.tag.id === "t-split-code"
    )
    expect(indexedFlag?.tokenName).toBe("SciFi (1)")
    expect(indexedFlag?.tag.value_rule).toEqual({ kind: "flag_only" })
    expect(indexedCode?.tokenName).toBe("Code (2)")
    expect(indexedCode?.tag.value_rule).toEqual({
      kind: "regex_constrained",
      pattern: "^[A-Z]{2}-[0-9]{3}$",
    })
    expect(result.current.index?.tagsByName.has("SciFi (1)")).toBe(true)
    expect(result.current.index?.tagsByName.has("Code (2)")).toBe(true)
    expect(result.current.index?.bookCountByTag.get("t-split-flag")).toBe(1)
    expect(
      result.current.index?.valuesByTag.get("t-split-code")?.get("AB-123")
    ).toBe(1)
  })
})
