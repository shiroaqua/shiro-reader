import { useSyncExternalStore } from "react"
import type { HighlightStyle } from "../contracts/annotations"
import {
  DEFAULT_HIGHLIGHT_STYLE_COLORS,
  getDefaultHighlightStyleColor,
  toOpaqueHexColor,
} from "./palette"

export type HighlightStyleColorMap = Readonly<Record<HighlightStyle, string>>

/**
 * Pure in-memory per-tab store remembering the latest color chosen by the user
 * for each highlight style. Resets to initial defaults when a book tab closes
 * or the reader is exited.
 */
class HighlightColorMemoryStore {
  private readonly snapshots = new Map<string, HighlightStyleColorMap>()
  private readonly listeners = new Map<string, Set<() => void>>()

  getSnapshot = (tabId: string): HighlightStyleColorMap => {
    return this.snapshots.get(tabId) ?? DEFAULT_HIGHLIGHT_STYLE_COLORS
  }

  subscribe = (tabId: string, listener: () => void): (() => void) => {
    let set = this.listeners.get(tabId)
    if (!set) {
      set = new Set()
      this.listeners.set(tabId, set)
    }
    set.add(listener)
    return () => {
      const current = this.listeners.get(tabId)
      if (!current) return
      current.delete(listener)
      if (current.size === 0) {
        this.listeners.delete(tabId)
      }
    }
  }

  resolveColor(tabId: string, style: HighlightStyle): string {
    return this.getSnapshot(tabId)[style]
  }

  rememberColor(tabId: string, style: HighlightStyle, hex: string): void {
    const normalized = toOpaqueHexColor(
      hex,
      getDefaultHighlightStyleColor(style)
    )
    const prev = this.getSnapshot(tabId)
    if (prev[style] === normalized) return
    this.snapshots.set(tabId, {
      ...prev,
      [style]: normalized,
    })
    this.notify(tabId)
  }

  clearTab(tabId: string): void {
    if (!this.snapshots.delete(tabId)) return
    this.notify(tabId)
  }

  clearTabs(tabIds: Iterable<string>): void {
    for (const tabId of tabIds) {
      this.clearTab(tabId)
    }
  }

  clearAll(): void {
    if (this.snapshots.size === 0) return
    const affectedTabIds = [...this.snapshots.keys()]
    this.snapshots.clear()
    for (const tabId of affectedTabIds) {
      this.notify(tabId)
    }
  }

  resetForTest(): void {
    this.snapshots.clear()
    this.listeners.clear()
  }

  private notify(tabId: string): void {
    const set = this.listeners.get(tabId)
    if (!set) return
    for (const listener of set) {
      listener()
    }
  }
}

export const highlightColorMemory = new HighlightColorMemoryStore()

const NOOP_SUBSCRIBE = () => () => {}
const GET_DEFAULT_STYLE_COLORS = (): HighlightStyleColorMap =>
  DEFAULT_HIGHLIGHT_STYLE_COLORS

export function useTabHighlightStyleColors(
  tabId: string | null | undefined
): HighlightStyleColorMap {
  return useSyncExternalStore(
    tabId
      ? (listener) => highlightColorMemory.subscribe(tabId, listener)
      : NOOP_SUBSCRIBE,
    tabId
      ? () => highlightColorMemory.getSnapshot(tabId)
      : GET_DEFAULT_STYLE_COLORS,
    GET_DEFAULT_STYLE_COLORS
  )
}

export function resetHighlightColorMemoryForTest(): void {
  highlightColorMemory.resetForTest()
}
