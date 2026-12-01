import type { LocalTranslationKey } from "@shiro/ui-shared/lib/i18n"
import type { HighlightStyle } from "../contracts/annotations"

export interface HighlightColorPreset {
  readonly id: "yellow" | "red" | "blue" | "green" | "black"
  /** Canonical 6-digit uppercase hex stored on highlight records (opaque base). */
  readonly hex: string
  readonly labelKey: LocalTranslationKey
}

/** Yamabuki Yellow — default Japanese stationery highlight color. */
export const DEFAULT_HIGHLIGHT_COLOR = "#E6B422"
export const HIGHLIGHT_COLOR_RED = "#E06A6A"
export const HIGHLIGHT_COLOR_BLUE = "#5896D2"
export const HIGHLIGHT_COLOR_GREEN = "#5DAE8B"
/** Sumi Black — crisp ink black for strikethroughs across light and dark surfaces. */
export const HIGHLIGHT_COLOR_BLACK = "#333333"

/** Five Japanese stationery (和色) preset colors. */
export const HIGHLIGHT_PALETTE: readonly HighlightColorPreset[] = [
  {
    id: "yellow",
    hex: DEFAULT_HIGHLIGHT_COLOR,
    labelKey: "local.reader.highlight.color.yellow",
  },
  {
    id: "red",
    hex: HIGHLIGHT_COLOR_RED,
    labelKey: "local.reader.highlight.color.red",
  },
  {
    id: "blue",
    hex: HIGHLIGHT_COLOR_BLUE,
    labelKey: "local.reader.highlight.color.blue",
  },
  {
    id: "green",
    hex: HIGHLIGHT_COLOR_GREEN,
    labelKey: "local.reader.highlight.color.green",
  },
  {
    id: "black",
    hex: HIGHLIGHT_COLOR_BLACK,
    labelKey: "local.reader.highlight.color.black",
  },
] as const

export const HIGHLIGHT_STYLES: readonly HighlightStyle[] = [
  "highlight",
  "underline",
  "wavy_underline",
  "strikethrough",
] as const

export const DEFAULT_HIGHLIGHT_STYLE_COLORS: Readonly<
  Record<HighlightStyle, string>
> = {
  highlight: DEFAULT_HIGHLIGHT_COLOR,
  underline: HIGHLIGHT_COLOR_RED,
  wavy_underline: HIGHLIGHT_COLOR_BLUE,
  strikethrough: HIGHLIGHT_COLOR_BLACK,
}

export function getDefaultHighlightStyleColor(style: HighlightStyle): string {
  return DEFAULT_HIGHLIGHT_STYLE_COLORS[style]
}

export const HIGHLIGHT_FILL_OPACITY = 0.34

/**
 * Extracts a normalized uppercase `#RRGGBB` string so `highlight` can apply
 * translucent fill opacity while line styles remain 100% opaque.
 */
export function toOpaqueHexColor(
  color: string | null | undefined,
  fallback: string = DEFAULT_HIGHLIGHT_COLOR
): string {
  if (!color) return fallback
  const trimmed = color.trim()
  if (/^#[0-9A-Fa-f]{6}([0-9A-Fa-f]{2})?$/.test(trimmed)) {
    return `#${trimmed.slice(1, 7).toUpperCase()}`
  }
  return fallback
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
