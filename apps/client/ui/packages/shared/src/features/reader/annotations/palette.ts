import { useSyncExternalStore } from "react"
import type { LocalTranslationKey } from "@shiro/ui-shared/lib/i18n"
import type { HighlightStyle } from "../contracts/annotations"

export interface HighlightColorPreset {
  readonly id: "yellow" | "red" | "blue" | "green" | "purple"
  /** Canonical 6-digit uppercase hex stored on highlight records (opaque base). */
  readonly hex: string
  readonly labelKey: LocalTranslationKey
}

/** Yamabuki Yellow — default Japanese stationery highlight color. */
export const DEFAULT_HIGHLIGHT_COLOR = "#E6B422"

/** Five Japanese stationery (和色) preset colors. */
export const HIGHLIGHT_PALETTE: readonly HighlightColorPreset[] = [
  {
    id: "yellow",
    hex: DEFAULT_HIGHLIGHT_COLOR,
    labelKey: "local.reader.highlight.color.yellow",
  },
  {
    id: "red",
    hex: "#E06A6A",
    labelKey: "local.reader.highlight.color.red",
  },
  {
    id: "blue",
    hex: "#5896D2",
    labelKey: "local.reader.highlight.color.blue",
  },
  {
    id: "green",
    hex: "#5DAE8B",
    labelKey: "local.reader.highlight.color.green",
  },
  {
    id: "purple",
    hex: "#9B7EDE",
    labelKey: "local.reader.highlight.color.purple",
  },
] as const

export const HIGHLIGHT_STYLES: readonly HighlightStyle[] = [
  "highlight",
  "underline",
  "wavy_underline",
  "strikethrough",
] as const

export const HIGHLIGHT_FILL_OPACITY = 0.34

/**
 * Extracts a normalized uppercase `#RRGGBB` string so `highlight` can apply
 * translucent fill opacity while line styles remain 100% opaque.
 */
export function toOpaqueHexColor(color: string | null | undefined): string {
  if (!color) return DEFAULT_HIGHLIGHT_COLOR
  const trimmed = color.trim()
  if (/^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$/.test(trimmed)) {
    return `#${trimmed.slice(1, 7).toUpperCase()}`
  }
  return DEFAULT_HIGHLIGHT_COLOR
}

export function colorsMatchHex(
  a: string | null | undefined,
  b: string | null | undefined
): boolean {
  return toOpaqueHexColor(a) === toOpaqueHexColor(b)
}

export function getHighlightStyleLabelKey(
  style: HighlightStyle
): LocalTranslationKey {
  switch (style) {
    case "highlight":
      return "local.reader.highlight.style.highlight"
    case "underline":
      return "local.reader.highlight.style.underline"
    case "wavy_underline":
      return "local.reader.highlight.style.wavy_underline"
    case "strikethrough":
      return "local.reader.highlight.style.strikethrough"
  }
}

let activeHighlightColor = DEFAULT_HIGHLIGHT_COLOR
const colorListeners = new Set<() => void>()

export function getActiveHighlightColor(): string {
  return activeHighlightColor
}

export function setActiveHighlightColor(hex: string): void {
  const normalized = toOpaqueHexColor(hex)
  if (normalized === activeHighlightColor) return
  activeHighlightColor = normalized
  for (const listener of colorListeners) {
    listener()
  }
}

export function subscribeActiveHighlightColor(listener: () => void): () => void {
  colorListeners.add(listener)
  return () => {
    colorListeners.delete(listener)
  }
}

export function useActiveHighlightColor(): string {
  return useSyncExternalStore(
    subscribeActiveHighlightColor,
    getActiveHighlightColor,
    getActiveHighlightColor
  )
}

export function resetHighlightPreferencesForTest(): void {
  activeHighlightColor = DEFAULT_HIGHLIGHT_COLOR
  colorListeners.clear()
}
