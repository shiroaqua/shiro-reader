import { library } from "@shiro/ui-shared/api/library"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { collectSubtreeIds, findTag } from "@shiro/ui-shared/lib/tag-tree"
import type {
  TagDefinitionInput,
  TagTreeNode,
  TagValueRule,
  UndefineTagStrategy,
  UUID,
} from "@shiro/ui-shared/lib/types"

export type TagManageCommitOperationKind =
  | "undefine"
  | "define"
  | "move"
  | "rename"
  | "recolor"

export interface TagManageCommitOperation {
  readonly kind: TagManageCommitOperationKind
  readonly targetId: UUID
  readonly commandId: UUID
  readonly status: "succeeded" | "failed"
}

export async function commitTagChanges(changes: TagChanges) {
  const operations: TagManageCommitOperation[] = []
  const progress: CommitProgress = {
    createdIds: new Map(),
    movedIds: [],
    renamedIds: [],
    recoloredIds: [],
    deletedIds: [],
    operations,
  }
  let currentOperation: TagManageCommitOperation | null = null

  const executeStep = async (
    kind: TagManageCommitOperationKind,
    targetId: UUID,
    run: (commandId: UUID) => Promise<void>
  ): Promise<void> => {
    let commandId = createCommandId()
    if (kind === "define" && commandId === targetId) {
      commandId = createCommandId()
    }
    currentOperation = {
      kind,
      targetId,
      commandId,
      status: "failed",
    }
    await run(commandId)
    operations.push({
      kind,
      targetId,
      commandId,
      status: "succeeded",
    })
    currentOperation = null
  }

  try {
    for (const [id, strategy] of changes.earlyDeletes) {
      await executeStep("undefine", id, (commandId) =>
        library.tag.undefine(id, strategy, commandId)
      )
      progress.deletedIds.push(id)
    }
    for (const create of changes.creates) {
      const { draftId, ...definition } = create
      const parentId = definition.parent_id
        ? (progress.createdIds.get(definition.parent_id) ??
          definition.parent_id)
        : null
      const valueRule: TagValueRule = definition.value_rule ?? {
        kind: "flag_only",
      }
      await executeStep("define", definition.id, (commandId) =>
        library.tag.define(
          {
            ...definition,
            parent_id: parentId,
            value_rule: valueRule,
          },
          commandId
        )
      )
      progress.createdIds.set(draftId, definition.id)
    }
    for (const [id, parentId] of changes.moves) {
      const resolvedParentId = parentId
        ? (progress.createdIds.get(parentId) ?? parentId)
        : null
      await executeStep("move", id, (commandId) =>
        library.tag.move(id, resolvedParentId, commandId)
      )
      progress.movedIds.push(id)
    }
    for (const [id, strategy] of changes.lateDeletes) {
      await executeStep("undefine", id, (commandId) =>
        library.tag.undefine(id, strategy, commandId)
      )
      progress.deletedIds.push(id)
    }
    for (const [id, name] of changes.renames) {
      await executeStep("rename", id, (commandId) =>
        library.tag.rename(id, name, commandId)
      )
      progress.renamedIds.push(id)
    }
    for (const [id, color] of changes.recolors) {
      await executeStep("recolor", id, (commandId) =>
        library.tag.recolor(id, color, commandId)
      )
      progress.recoloredIds.push(id)
    }
  } catch (error) {
    if (currentOperation !== null) {
      operations.push(currentOperation)
    }
    throw new TagManageCommitError(error, progress, currentOperation)
  }
}

export type PendingDelete = { strategy: UndefineTagStrategy }

export type PendingCreate = TagDefinitionInput & { draftId: string }

export type TagChanges = {
  earlyDeletes: [string, UndefineTagStrategy][]
  creates: PendingCreate[]
  moves: [string, string | null][]
  lateDeletes: [string, UndefineTagStrategy][]
  renames: [string, string][]
  recolors: [string, string][]
}

export function countTagChanges(changes: TagChanges): number {
  return (
    changes.earlyDeletes.length +
    changes.creates.length +
    changes.moves.length +
    changes.lateDeletes.length +
    changes.renames.length +
    changes.recolors.length
  )
}

export type CommitProgress = {
  createdIds: Map<string, string>
  movedIds: string[]
  renamedIds: string[]
  recoloredIds: string[]
  deletedIds: string[]
  operations?: TagManageCommitOperation[]
}

export class TagManageCommitError extends Error {
  readonly progress: CommitProgress
  readonly operations: readonly TagManageCommitOperation[]
  readonly failedOperation: TagManageCommitOperation | null

  constructor(
    originalError: unknown,
    progress: CommitProgress,
    failedOperation: TagManageCommitOperation | null = null
  ) {
    super("Failed to commit tag changes", { cause: originalError })
    this.name = "TagManageCommitError"
    this.progress = progress
    this.failedOperation = failedOperation
    this.operations = progress.operations ? [...progress.operations] : []
  }
}

const SPLIT_SUFFIX_PATTERN = /^[\p{L}\p{N}.]+ (\(([1-9][0-9]*)\))$/u
const MAX_U64_DIGITS = "18446744073709551615"

export function extractTagSplitSuffix(name: string): string | null {
  const match = SPLIT_SUFFIX_PATTERN.exec(name)
  if (match === null) return null
  const suffix = match[1]
  const digits = match[2]
  if (suffix === undefined || digits === undefined) return null
  if (
    digits.length > MAX_U64_DIGITS.length ||
    (digits.length === MAX_U64_DIGITS.length && digits > MAX_U64_DIGITS)
  ) {
    return null
  }
  return suffix
}

export function areTagValueRulesCompatible(
  left: TagValueRule,
  right: TagValueRule
): boolean {
  if (left.kind !== right.kind) return false
  if (left.kind === "regex_constrained" && right.kind === "regex_constrained") {
    return left.pattern === right.pattern
  }
  return true
}

export function collectSelectedRoots(
  nodes: TagTreeNode[],
  selected: ReadonlySet<string>
): TagTreeNode[] {
  const roots: TagTreeNode[] = []
  const visit = (items: TagTreeNode[], hasSelectedAncestor: boolean) => {
    for (const node of items) {
      const isSelected = selected.has(node.id)
      if (isSelected && !hasSelectedAncestor) roots.push(node)
      visit(node.children, hasSelectedAncestor || isSelected)
    }
  }
  visit(nodes, false)
  return roots
}

export function collectTagMetadata(nodes: TagTreeNode[]) {
  const metadata = new Map<string, { depth: number; ancestors: string[] }>()
  const visit = (items: TagTreeNode[], ancestors: string[]) => {
    for (const node of items) {
      metadata.set(node.id, { depth: ancestors.length, ancestors })
      visit(node.children, [...ancestors, node.id])
    }
  }
  visit(nodes, [])
  return metadata
}

function cloneTagTree(nodes: readonly TagTreeNode[]): TagTreeNode[] {
  return nodes.map((node) => ({
    ...node,
    children: cloneTagTree(node.children),
  }))
}

/** Orders draft creates so any draft parent always precedes its draft children. */
export function sortPendingCreates(
  pendingCreates: readonly PendingCreate[]
): PendingCreate[] {
  const byId = new Map(pendingCreates.map((item) => [item.draftId, item]))
  const ordered: PendingCreate[] = []
  const visited = new Set<string>()
  const visiting = new Set<string>()

  const visit = (item: PendingCreate) => {
    if (visited.has(item.draftId) || visiting.has(item.draftId)) return
    visiting.add(item.draftId)
    if (item.parent_id) {
      const parent = byId.get(item.parent_id)
      if (parent) visit(parent)
    }
    visiting.delete(item.draftId)
    visited.add(item.draftId)
    ordered.push(item)
  }

  for (const item of pendingCreates) visit(item)
  return ordered
}

export function addPendingCreates(
  serverTree: TagTreeNode[],
  pendingCreates: PendingCreate[]
): TagTreeNode[] {
  const byId = new Map<string, TagTreeNode>()
  const cloneTree = (nodes: TagTreeNode[]): TagTreeNode[] =>
    nodes.map((node) => {
      const clone: TagTreeNode = { ...node, children: [] }
      byId.set(clone.id, clone)
      clone.children = cloneTree(node.children)
      return clone
    })
  const tree = cloneTree(serverTree)

  for (const create of sortPendingCreates(pendingCreates)) {
    const valueRule: TagValueRule = create.value_rule ?? { kind: "flag_only" }
    const node: TagTreeNode = {
      id: create.draftId,
      name: create.name,
      parent_id: create.parent_id,
      color: create.color,
      value_rule: valueRule,
      created_at: "",
      updated_at: "",
      children: [],
    }
    const parent = create.parent_id ? byId.get(create.parent_id) : undefined
    if (parent) parent.children.push(node)
    else tree.push(node)
    byId.set(node.id, node)
  }

  return tree
}

function detachNode(nodes: TagTreeNode[], id: string): TagTreeNode | undefined {
  const index = nodes.findIndex((node) => node.id === id)
  if (index !== -1) return nodes.splice(index, 1)[0]
  for (const node of nodes) {
    const found = detachNode(node.children, id)
    if (found) return found
  }
  return undefined
}

/**
 * Applies moves in dependency order so moving an ancestor under a former
 * descendant waits until that descendant has moved out.
 */
function orderAndApplyMoves(
  baseTree: TagTreeNode[],
  moves: readonly [string, string | null][],
  mutateBase: boolean
): { orderedMoves: [string, string | null][]; tree: TagTreeNode[] } {
  const workingTree = mutateBase ? baseTree : cloneTagTree(baseTree)
  const orderedMoves: [string, string | null][] = []
  let remaining = [...moves]

  while (remaining.length > 0) {
    const deferred: [string, string | null][] = []
    let progressed = false

    for (const move of remaining) {
      const [id, parentId] = move
      const node = findTag(workingTree, id)
      const parent = parentId ? findTag(workingTree, parentId) : null
      if (!node || (parentId && !parent)) continue
      if (parentId && collectSubtreeIds(node).includes(parentId)) {
        deferred.push(move)
        continue
      }
      detachNode(workingTree, id)
      node.parent_id = parentId
      if (parent) parent.children.push(node)
      else workingTree.push(node)
      orderedMoves.push(move)
      progressed = true
    }

    if (!progressed) break
    remaining = deferred
  }

  return { orderedMoves, tree: workingTree }
}

export function applyPendingMoves(
  tree: TagTreeNode[],
  moves: ReadonlyMap<string, string | null>
): TagTreeNode[] {
  return orderAndApplyMoves(tree, [...moves], true).tree
}

export function collectCascadeDeletedIds(
  tree: TagTreeNode[],
  pendingDeletes: ReadonlyMap<string, PendingDelete>
): Set<string> {
  const deletedIds = new Set<string>()
  for (const [id, deletion] of pendingDeletes) {
    if (deletion.strategy !== "CASCADE") continue
    const tag = findTag(tree, id)
    if (tag) {
      for (const descendantId of collectSubtreeIds(tag)) {
        deletedIds.add(descendantId)
      }
    }
  }
  return deletedIds
}

export function resolveParentAfterPartialCommit(
  initialParentId: string | null,
  completedDeleteIds: ReadonlySet<string>,
  pendingDeletes: ReadonlyMap<string, PendingDelete>,
  pendingCreates: PendingCreate[],
  tree: TagTreeNode[]
): string | null {
  let parentId = initialParentId
  const visited = new Set<string>()
  while (parentId && completedDeleteIds.has(parentId)) {
    if (visited.has(parentId)) return null
    visited.add(parentId)
    if (pendingDeletes.get(parentId)?.strategy !== "PROMOTE") return null
    const pendingParent = pendingCreates.find(
      (create) => create.draftId === parentId
    )
    parentId = pendingParent
      ? pendingParent.parent_id
      : (findTag(tree, parentId)?.parent_id ?? null)
  }
  return parentId
}

export function prepareChanges(
  serverTree: TagTreeNode[],
  tree: TagTreeNode[],
  pendingCreates: PendingCreate[],
  pendingMoves: ReadonlyMap<string, string | null>,
  pendingRenames: ReadonlyMap<string, string>,
  pendingRecolors: ReadonlyMap<string, string>,
  pendingDeletes: ReadonlyMap<string, PendingDelete>
): TagChanges {
  const cascadeDeletedIds = collectCascadeDeletedIds(tree, pendingDeletes)
  const pendingCreatesById = new Map(
    pendingCreates.map((create) => [create.draftId, create])
  )

  const resolveParentId = (initialParentId: string | null) => {
    let parentId = initialParentId
    const visited = new Set<string>()
    while (parentId && pendingDeletes.has(parentId)) {
      if (visited.has(parentId)) return null
      visited.add(parentId)
      if (pendingDeletes.get(parentId)?.strategy === "CASCADE") return null
      const pendingParent = pendingCreatesById.get(parentId)
      parentId = pendingParent
        ? pendingParent.parent_id
        : (findTag(tree, parentId)?.parent_id ?? null)
    }
    return parentId
  }

  const creates = sortPendingCreates(
    pendingCreates
      .filter(
        (create) =>
          !pendingDeletes.has(create.draftId) &&
          !cascadeDeletedIds.has(create.draftId)
      )
      .map((create) => ({
        ...create,
        parent_id: resolveParentId(create.parent_id),
      }))
  )

  const renames = [...pendingRenames].filter(
    ([id]) => !pendingDeletes.has(id) && !cascadeDeletedIds.has(id)
  )
  const recolors = [...pendingRecolors].filter(
    ([id]) => !pendingDeletes.has(id) && !cascadeDeletedIds.has(id)
  )
  const rawMoves = [...pendingMoves]
    .filter(([id]) => !pendingDeletes.has(id) && !cascadeDeletedIds.has(id))
    .map(
      ([id, parentId]) =>
        [id, resolveParentId(parentId)] as [string, string | null]
    )
    .filter(([id, parentId]) => findTag(serverTree, id)?.parent_id !== parentId)

  const { orderedMoves: moves, tree: preDeleteTree } = orderAndApplyMoves(
    addPendingCreates(serverTree, creates),
    rawMoves,
    true
  )
  const preDeleteMetadata = collectTagMetadata(preDeleteTree)
  const pendingCreateIds = new Set(
    pendingCreates.map((create) => create.draftId)
  )

  const deleteMap = new Map<string, UndefineTagStrategy>()
  for (const [id, deletion] of pendingDeletes) {
    if (!pendingCreateIds.has(id)) {
      deleteMap.set(id, deletion.strategy)
    }
  }
  // A server tag dragged under a cascade-deleted parent is not moved on the server,
  // so include it in deletes explicitly if no cascade-deleted ancestor covers it there.
  for (const id of cascadeDeletedIds) {
    if (pendingCreateIds.has(id) || deleteMap.has(id)) continue
    const coveredOnServer = (
      preDeleteMetadata.get(id)?.ancestors ?? []
    ).some((ancestorId) => deleteMap.get(ancestorId) === "CASCADE")
    if (!coveredOnServer) {
      deleteMap.set(id, "CASCADE")
    }
  }

  const allDeletes = [...deleteMap]
    .filter(
      ([id]) =>
        !(preDeleteMetadata.get(id)?.ancestors ?? []).some(
          (ancestorId) => deleteMap.get(ancestorId) === "CASCADE"
        )
    )
    .sort(([leftId, leftStrategy], [rightId, rightStrategy]) => {
      const depthDiff =
        (preDeleteMetadata.get(rightId)?.depth ?? 0) -
        (preDeleteMetadata.get(leftId)?.depth ?? 0)
      if (depthDiff !== 0) return depthDiff
      // Run non-promoting deletes before PROMOTE deletes at the same depth to avoid sibling collisions.
      const leftRank = leftStrategy === "PROMOTE" ? 1 : 0
      const rightRank = rightStrategy === "PROMOTE" ? 1 : 0
      return leftRank - rightRank
    })

  // Defer deleting any server tag whose subtree contains a kept node being moved out.
  const movedNodeIds = new Set(moves.map(([id]) => id))
  const earlyDeletes: [string, UndefineTagStrategy][] = []
  const lateDeletes: [string, UndefineTagStrategy][] = []
  for (const entry of allDeletes) {
    const [id] = entry
    const serverNode = findTag(serverTree, id)
    const protectsMovedDescendant =
      serverNode !== undefined &&
      collectSubtreeIds(serverNode).some(
        (descendantId) => descendantId !== id && movedNodeIds.has(descendantId)
      )
    if (protectsMovedDescendant) lateDeletes.push(entry)
    else earlyDeletes.push(entry)
  }

  return { earlyDeletes, creates, moves, lateDeletes, renames, recolors }
}
