import type { KeyedRegionKind, RegionItemMap } from "./types"

export interface KeyedCollectionState<T> {
  readonly rev: number
  readonly items: T[]
  readonly byKey: ReadonlyMap<string, T>
}

export interface KeyedDiffPatch<T> {
  readonly baseRev: number
  readonly rev: number
  readonly upserts: readonly T[]
  readonly removed: readonly string[]
}

export type KeyedDiffOutcome<T> =
  | {
      readonly status: "applied"
      readonly state: KeyedCollectionState<T>
      readonly changed: boolean
    }
  | {
      readonly status: "gap"
    }

export function getRegionItemKey<K extends KeyedRegionKind>(
  kind: K,
  item: RegionItemMap[K]
): string {
  if (kind === "archived_items") {
    const archived = item as RegionItemMap["archived_items"]
    return `${archived.kind}:${archived.id}`
  }
  return "id" in item ? item.id : item.book_id
}

export function createKeyedSnapshotState<T>(
  rev: number,
  items: readonly T[],
  getKey: (item: T) => string
): KeyedCollectionState<T> {
  const byKey = new Map<string, T>()
  for (const item of items) {
    byKey.set(getKey(item), item)
  }
  return {
    rev,
    items: Array.from(byKey.values()),
    byKey,
  }
}

export function applyKeyedDiff<T>(
  current: KeyedCollectionState<T> | null | undefined,
  diff: KeyedDiffPatch<T>,
  getKey: (item: T) => string
): KeyedDiffOutcome<T> {
  if (!current || diff.baseRev !== current.rev) {
    return { status: "gap" }
  }

  const upsertKeys = new Set<string>()
  for (const item of diff.upserts) {
    upsertKeys.add(getKey(item))
  }

  const nextMap = new Map(current.byKey)
  let changed = false

  for (const removedKey of diff.removed) {
    if (!upsertKeys.has(removedKey) && nextMap.delete(removedKey)) {
      changed = true
    }
  }

  for (const item of diff.upserts) {
    const key = getKey(item)
    if (!nextMap.has(key) || nextMap.get(key) !== item) {
      nextMap.set(key, item)
      changed = true
    }
  }

  if (!changed) {
    return {
      status: "applied",
      changed: false,
      state: {
        rev: diff.rev,
        items: current.items,
        byKey: current.byKey,
      },
    }
  }

  return {
    status: "applied",
    changed: true,
    state: {
      rev: diff.rev,
      items: Array.from(nextMap.values()),
      byKey: nextMap,
    },
  }
}
