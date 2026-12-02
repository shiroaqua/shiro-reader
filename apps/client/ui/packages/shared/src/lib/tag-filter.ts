import type { TagTreeNode } from "@shiro/ui-shared/lib/types"
import {
  translateTagName,
  type Locale,
  type TagNameDictionary,
} from "@shiro/ui-shared/lib/i18n"

/**
 * Keeps the nodes whose name contains the query, plus their ancestors so every match stays in place.
 * A matching node keeps its whole subtree. An empty query returns the tree unchanged.
 */
export function filterTagTree(
  nodes: TagTreeNode[],
  query: string,
  locale?: Locale,
  tagDictionary?: TagNameDictionary
): TagTreeNode[] {
  const keyword = query.trim().toLowerCase()
  if (keyword === "") return nodes
  return nodes.flatMap((node) => {
    const translatedName = translateTagName(
      node.name,
      locale,
      tagDictionary
    ).toLowerCase()
    if (
      node.name.toLowerCase().includes(keyword) ||
      translatedName.includes(keyword)
    )
      return [node]
    const children = filterTagTree(
      node.children,
      keyword,
      locale,
      tagDictionary
    )
    return children.length > 0 ? [{ ...node, children }] : []
  })
}
