import { describe, expect, it } from "vitest"
import {
  buildGroupSummaries,
  collectGroupSubtreeIds,
  collectScopeGroupIds,
  findGroup,
  flattenGroupTargets,
  formatGroupContentsSummary,
  getDirectChildGroups,
  getGroupPath,
  hasSiblingGroupName,
  sortGroups,
  validateGroupName,
} from "@shiro/ui-shared/lib/group-tree"
import { translateLocal } from "@shiro/ui-shared/lib/i18n"
import { RESERVED_TEMP_NAME_PREFIX } from "@shiro/ui-shared/lib/types"
import { makeBook, makeGroupTreeNode } from "../../support/builders"

describe("group-tree helpers", () => {
  it("validates group names using backend character rules", () => {
    expect(validateGroupName("")).toBe("empty")
    expect(validateGroupName(" Fiction")).toBe("invalid_format")
    expect(validateGroupName("Fiction ")).toBe("invalid_format")
    expect(validateGroupName("\tFiction")).toBe("invalid_format")
    expect(validateGroupName("Sci\nFi")).toBe("invalid_format")
    expect(validateGroupName("Sci/Fi")).toBe("invalid_format")
    expect(validateGroupName("Sci\\Fi")).toBe("invalid_format")
    expect(validateGroupName("__shiro_tmp_abc")).toBe("reserved_prefix")
    expect(validateGroupName(RESERVED_TEMP_NAME_PREFIX)).toBe("reserved_prefix")

    expect(validateGroupName("Science Fiction")).toBeNull()
    expect(validateGroupName("2026·科幻 (精选)")).toBeNull()
    expect(validateGroupName("Sci-Fi (1)")).toBeNull()
    expect(validateGroupName("archive__shiro_tmp_abc")).toBeNull()
  })

  it("finds groups, builds ancestor paths, and resolves subtree/scope ids", () => {
    const leaf = makeGroupTreeNode({ id: "g-leaf", name: "Hard Sci-Fi" })
    const child = makeGroupTreeNode({
      id: "g-child",
      name: "Sci-Fi",
      children: [leaf],
    })
    const root = makeGroupTreeNode({
      id: "g-root",
      name: "Fiction",
      children: [child],
    })
    const other = makeGroupTreeNode({ id: "g-other", name: "History" })
    const tree = [root, other]

    expect(findGroup(tree, "g-leaf")?.name).toBe("Hard Sci-Fi")
    expect(findGroup(tree, "missing")).toBeUndefined()

    expect(getGroupPath(tree, "g-leaf").map((node) => node.id)).toEqual([
      "g-root",
      "g-child",
      "g-leaf",
    ])
    expect(getGroupPath(tree, "missing")).toEqual([])

    expect(collectGroupSubtreeIds(root)).toEqual([
      "g-root",
      "g-child",
      "g-leaf",
    ])

    expect(collectScopeGroupIds(tree, null)).toBeNull()
    expect(collectScopeGroupIds(tree, "g-child")).toEqual(
      new Set(["g-child", "g-leaf"])
    )
    expect(collectScopeGroupIds(tree, "missing")).toEqual(new Set())

    expect(getDirectChildGroups(tree, null).map((node) => node.id)).toEqual([
      "g-root",
      "g-other",
    ])
    expect(
      getDirectChildGroups(tree, "g-root").map((node) => node.id)
    ).toEqual(["g-child"])
    expect(getDirectChildGroups(tree, "missing")).toEqual([])

    expect(hasSiblingGroupName(tree, null, "Fiction")).toBe(true)
    expect(hasSiblingGroupName(tree, null, "Fiction", "g-root")).toBe(false)
    expect(hasSiblingGroupName(tree, "g-root", "Sci-Fi")).toBe(true)
    expect(hasSiblingGroupName(tree, "g-root", "Fantasy")).toBe(false)
  })

  it("sorts groups naturally by title, created_at, and updated_at", () => {
    const g10 = makeGroupTreeNode({
      id: "g10",
      name: "Volume 10",
      created_at: "2026-01-03T00:00:00Z",
      updated_at: "2026-01-10T00:00:00Z",
    })
    const g2 = makeGroupTreeNode({
      id: "g2",
      name: "Volume 2",
      created_at: "2026-01-01T00:00:00Z",
      updated_at: "2026-01-20T00:00:00Z",
    })
    const gA = makeGroupTreeNode({
      id: "ga",
      name: "Alpha",
      created_at: "2026-01-02T00:00:00Z",
      updated_at: "2026-01-05T00:00:00Z",
    })

    expect(
      sortGroups([g10, g2, gA], { field: "title", order: "asc" }, "en").map(
        (g) => g.id
      )
    ).toEqual(["ga", "g2", "g10"])
    expect(
      sortGroups(
        [g10, g2, gA],
        { field: "created_at", order: "asc" },
        "en"
      ).map((g) => g.id)
    ).toEqual(["g2", "ga", "g10"])
    expect(
      sortGroups(
        [g10, g2, gA],
        { field: "updated_at", order: "desc" },
        "en"
      ).map((g) => g.id)
    ).toEqual(["g2", "g10", "ga"])
  })

  it("builds recursive group summaries with up to 4 preview covers (direct first, then subgroups)", () => {
    const emptyChild = makeGroupTreeNode({ id: "g-empty", name: "Empty" })
    const subA = makeGroupTreeNode({ id: "g-sub-a", name: "Sub A" })
    const subB = makeGroupTreeNode({ id: "g-sub-b", name: "Sub B" })
    const parent = makeGroupTreeNode({
      id: "g-parent",
      name: "Parent",
      children: [emptyChild, subA, subB],
    })

    const books = [
      makeBook({ id: "b-root", title: "Root Book", group_id: null }),
      makeBook({ id: "b-p1", title: "Parent 1", group_id: "g-parent" }),
      makeBook({ id: "b-a1", title: "Sub A 1", group_id: "g-sub-a" }),
      makeBook({ id: "b-a2", title: "Sub A 2", group_id: "g-sub-a" }),
      makeBook({ id: "b-b1", title: "Sub B 1", group_id: "g-sub-b" }),
      makeBook({ id: "b-b2", title: "Sub B 2", group_id: "g-sub-b" }),
    ]

    const summaries = buildGroupSummaries([parent], books)

    expect(summaries.get("g-empty")).toEqual({
      directBookCount: 0,
      totalBookCount: 0,
      childGroupCount: 0,
      totalSubgroupCount: 0,
      previewBookIds: [],
    })
    expect(summaries.get("g-sub-a")).toMatchObject({
      directBookCount: 2,
      totalBookCount: 2,
      previewBookIds: ["b-a1", "b-a2"],
    })
    expect(summaries.get("g-parent")).toMatchObject({
      directBookCount: 1,
      totalBookCount: 5,
      childGroupCount: 3,
      totalSubgroupCount: 3,
    })
    expect(summaries.get("g-parent")?.previewBookIds).toEqual([
      "b-p1",
      "b-a1",
      "b-a2",
      "b-b1",
    ])
  })

  it("flattens group targets with excluded subtrees and formats contents summary", () => {
    const leaf = makeGroupTreeNode({ id: "g-leaf", name: "Leaf" })
    const branch = makeGroupTreeNode({
      id: "g-branch",
      name: "Branch",
      children: [leaf],
    })
    const sibling = makeGroupTreeNode({ id: "g-sibling", name: "Sibling" })

    expect(
      flattenGroupTargets([branch, sibling], new Set(["g-branch"])).map(
        ({ node, depth }) => ({ id: node.id, depth })
      )
    ).toEqual([{ id: "g-sibling", depth: 0 }])

    expect(
      flattenGroupTargets([branch, sibling]).map(({ node, depth }) => ({
        id: node.id,
        depth,
      }))
    ).toEqual([
      { id: "g-branch", depth: 0 },
      { id: "g-leaf", depth: 1 },
      { id: "g-sibling", depth: 0 },
    ])

    const tEn = (key: Parameters<typeof translateLocal>[0]) =>
      translateLocal(key, "en")
    expect(formatGroupContentsSummary(0, 0, tEn)).toBeNull()
    expect(formatGroupContentsSummary(1, 0, tEn)).toBe("Contains 1 subgroup")
    expect(formatGroupContentsSummary(0, 3, tEn)).toBe("Contains 3 books")
    expect(formatGroupContentsSummary(2, 1, tEn)).toBe(
      "Contains 2 subgroups, 1 book"
    )

    const tZh = (key: Parameters<typeof translateLocal>[0]) =>
      translateLocal(key, "zh")
    expect(formatGroupContentsSummary(1, 3, tZh)).toBe("含 1 个子分组、3 本")
    expect(formatGroupContentsSummary(0, 3, tZh)).toBe("含 3 本")
  })
})
