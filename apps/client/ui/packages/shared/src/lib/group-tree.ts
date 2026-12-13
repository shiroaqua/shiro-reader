import type { BookSort } from "@shiro/ui-shared/lib/book-sort"
import {
  formatCountMessage,
  type LocalTranslationKey,
} from "@shiro/ui-shared/lib/i18n"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type Book,
  type GroupTreeNode,
  type UUID,
} from "@shiro/ui-shared/lib/types"

export type GroupNameValidationError =
  | "empty"
  | "invalid_format"
  | "reserved_prefix"

const PREVIEW_BOOK_LIMIT = 4

function hasControlChar(value: string): boolean {
  for (const char of value) {
    const code = char.codePointAt(0)
    if (
      code !== undefined &&
      ((code >= 0 && code <= 0x1f) || (code >= 0x7f && code <= 0x9f))
    ) {
      return true
    }
  }
  return false
}

/**
 * Validates a group name using the same character rules as backend `GroupName::parse`:
 * non-empty, no leading/trailing whitespace, no control characters, no `/` or `\`,
 * and must not start with `RESERVED_TEMP_NAME_PREFIX`.
 */
export function validateGroupName(raw: string): GroupNameValidationError | null {
  if (raw.length === 0) return "empty"
  if (raw.startsWith(RESERVED_TEMP_NAME_PREFIX)) return "reserved_prefix"
  if (
    raw.trim() !== raw ||
    hasControlChar(raw) ||
    raw.includes("/") ||
    raw.includes("\\")
  ) {
    return "invalid_format"
  }
  return null
}

export function findGroup(
  nodes: readonly GroupTreeNode[],
  id: string
): GroupTreeNode | undefined {
  for (const node of nodes) {
    if (node.id === id) return node
    const found = findGroup(node.children, id)
    if (found) return found
  }
  return undefined
}

/** Returns the inclusive root-to-node ancestor chain, or an empty array when not found. */
export function getGroupPath(
  nodes: readonly GroupTreeNode[],
  id: string
): GroupTreeNode[] {
  for (const node of nodes) {
    if (node.id === id) return [node]
    const childPath = getGroupPath(node.children, id)
    if (childPath.length > 0) return [node, ...childPath]
  }
  return []
}

/** Returns the node's own id followed by all descendant group ids. */
export function collectGroupSubtreeIds(node: GroupTreeNode): string[] {
  return [node.id, ...node.children.flatMap(collectGroupSubtreeIds)]
}

/**
 * Resolves the set of group ids included in a search/browse scope:
 * `null` represents root (unbounded across all books), while a specific group
 * resolves to that group and all of its descendant subgroups.
 */
export function collectScopeGroupIds(
  nodes: readonly GroupTreeNode[],
  groupId: string | null
): ReadonlySet<string> | null {
  if (groupId === null) return null
  const group = findGroup(nodes, groupId)
  if (!group) return new Set()
  return new Set(collectGroupSubtreeIds(group))
}

export function getDirectChildGroups(
  nodes: readonly GroupTreeNode[],
  parentId: string | null
): readonly GroupTreeNode[] {
  if (parentId === null) return nodes
  return findGroup(nodes, parentId)?.children ?? []
}

export function hasSiblingGroupName(
  nodes: readonly GroupTreeNode[],
  parentId: string | null,
  name: string,
  exceptId?: string
): boolean {
  return getDirectChildGroups(nodes, parentId).some(
    (group) => group.id !== exceptId && group.name === name
  )
}

const compareTimestamp = (a: string, b: string) =>
  (Date.parse(a) || 0) - (Date.parse(b) || 0)

export function sortGroups(
  groups: readonly GroupTreeNode[],
  { field, order }: BookSort,
  locale?: string
): GroupTreeNode[] {
  const collator = new Intl.Collator(locale, {
    numeric: true,
    sensitivity: "base",
  })
  const direction = order === "asc" ? 1 : -1
  const compare =
    field === "title"
      ? (a: GroupTreeNode, b: GroupTreeNode) =>
          direction * collator.compare(a.name, b.name) ||
          compareTimestamp(b.updated_at, a.updated_at)
      : (a: GroupTreeNode, b: GroupTreeNode) =>
          direction * compareTimestamp(a[field], b[field]) ||
          collator.compare(a.name, b.name)
  return [...groups].sort(compare)
}

export interface GroupSummary {
  readonly directBookCount: number
  readonly totalBookCount: number
  readonly childGroupCount: number
  readonly totalSubgroupCount: number
  readonly previewBookIds: readonly UUID[]
}

/**
 * Computes direct/recursive counts and up to 4 preview book IDs for each group in
 * the tree, taking direct books first and then filling from descendant groups
 * while preserving the caller's book ordering.
 */
export function buildGroupSummaries(
  nodes: readonly GroupTreeNode[],
  books: readonly Book[]
): ReadonlyMap<string, GroupSummary> {
  const booksByGroup = new Map<string, Book[]>()
  for (const book of books) {
    if (book.group_id === null) continue
    const bucket = booksByGroup.get(book.group_id)
    if (bucket) {
      bucket.push(book)
    } else {
      booksByGroup.set(book.group_id, [book])
    }
  }

  const summaries = new Map<string, GroupSummary>()

  const visit = (node: GroupTreeNode): GroupSummary => {
    const directBooks = booksByGroup.get(node.id) ?? []
    const previewBookIds: UUID[] = directBooks
      .slice(0, PREVIEW_BOOK_LIMIT)
      .map((book) => book.id)
    let totalBookCount = directBooks.length
    let totalSubgroupCount = node.children.length

    for (const child of node.children) {
      const childSummary = visit(child)
      totalBookCount += childSummary.totalBookCount
      totalSubgroupCount += childSummary.totalSubgroupCount
      if (previewBookIds.length < PREVIEW_BOOK_LIMIT) {
        const remaining = PREVIEW_BOOK_LIMIT - previewBookIds.length
        previewBookIds.push(...childSummary.previewBookIds.slice(0, remaining))
      }
    }

    const summary: GroupSummary = {
      directBookCount: directBooks.length,
      totalBookCount,
      childGroupCount: node.children.length,
      totalSubgroupCount,
      previewBookIds,
    }
    summaries.set(node.id, summary)
    return summary
  }

  for (const root of nodes) {
    visit(root)
  }

  return summaries
}

export type GroupTargetRow = {
  readonly node: GroupTreeNode
  readonly depth: number
}

export function flattenGroupTargets(
  nodes: readonly GroupTreeNode[],
  excluded?: ReadonlySet<string>,
  depth = 0,
  rows: GroupTargetRow[] = []
): GroupTargetRow[] {
  for (const node of nodes) {
    if (excluded?.has(node.id)) continue
    rows.push({ node, depth })
    flattenGroupTargets(node.children, excluded, depth + 1, rows)
  }
  return rows
}

export function formatGroupContentsSummary(
  subgroupCount: number,
  bookCount: number,
  t: (key: LocalTranslationKey) => string
): string | null {
  const groupsPart =
    subgroupCount > 0
      ? formatCountMessage(
          subgroupCount,
          "local.group.subgroup_count_one",
          "local.group.subgroup_count",
          t
        )
      : null
  const booksPart =
    bookCount > 0
      ? formatCountMessage(
          bookCount,
          "local.search.book_count_one",
          "local.search.book_count",
          t
        )
      : null
  if (groupsPart && booksPart) {
    return t("local.trash.group_contents_both")
      .replace("{groups}", groupsPart)
      .replace("{books}", booksPart)
  }
  const singlePart = groupsPart ?? booksPart
  if (!singlePart) return null
  return t("local.trash.group_contents_one").replace("{summary}", singlePart)
}
