import type { DetectedDocumentSurface } from "../../contracts/settings"
import { SHIRO_READER_STYLE_MARKER } from "../../settings/style-compiler"

export interface RgbColor {
  readonly r: number
  readonly g: number
  readonly b: number
}

export interface RgbaColor extends RgbColor {
  readonly a: number
}

export const PRESERVED_BACKGROUND_SELECTOR =
  "img, picture, video, canvas, svg, svg *, hr, pre, code, kbd, samp, mark"

export const DEFAULT_DOCUMENT_SURFACE: DetectedDocumentSurface = {
  hasPublisherBackground: false,
  backgroundColorHex: "#ffffff",
  backgroundImage: null,
  backgroundRepeat: null,
  backgroundPosition: null,
  backgroundSize: null,
  isDark: false,
  foregroundColorHex: null,
}

const WHITE_RGB: RgbColor = { r: 255, g: 255, b: 255 }

const CSS_NAMED_COLORS: Readonly<Record<string, string>> = {
  aliceblue: "#f0f8ff",
  antiquewhite: "#faebd7",
  aqua: "#00ffff",
  aquamarine: "#7fffd4",
  azure: "#f0ffff",
  beige: "#f5f5dc",
  bisque: "#ffe4c4",
  black: "#000000",
  blanchedalmond: "#ffebcd",
  blue: "#0000ff",
  blueviolet: "#8a2be2",
  brown: "#a52a2a",
  burlywood: "#deb887",
  cadetblue: "#5f9ea0",
  chartreuse: "#7fff00",
  chocolate: "#d2691e",
  coral: "#ff7f50",
  cornflowerblue: "#6495ed",
  cornsilk: "#fff8dc",
  crimson: "#dc143c",
  cyan: "#00ffff",
  darkblue: "#00008b",
  darkcyan: "#008b8b",
  darkgoldenrod: "#b8860b",
  darkgray: "#a9a9a9",
  darkgreen: "#006400",
  darkgrey: "#a9a9a9",
  darkkhaki: "#bdb76b",
  darkmagenta: "#8b008b",
  darkolivegreen: "#556b2f",
  darkorange: "#ff8c00",
  darkorchid: "#9932cc",
  darkred: "#8b0000",
  darksalmon: "#e9967a",
  darkseagreen: "#8fbc8f",
  darkslateblue: "#483d8b",
  darkslategray: "#2f4f4f",
  darkslategrey: "#2f4f4f",
  darkturquoise: "#00ced1",
  darkviolet: "#9400d3",
  deeppink: "#ff1493",
  deepskyblue: "#00bfff",
  dimgray: "#696969",
  dimgrey: "#696969",
  dodgerblue: "#1e90ff",
  firebrick: "#b22222",
  floralwhite: "#fffaf0",
  forestgreen: "#228b22",
  fuchsia: "#ff00ff",
  gainsboro: "#dcdcdc",
  ghostwhite: "#f8f8ff",
  gold: "#ffd700",
  goldenrod: "#daa520",
  gray: "#808080",
  green: "#008000",
  greenyellow: "#adff2f",
  grey: "#808080",
  honeydew: "#f0fff0",
  hotpink: "#ff69b4",
  indianred: "#cd5c5c",
  indigo: "#4b0082",
  ivory: "#fffff0",
  khaki: "#f0e68c",
  lavender: "#e6e6fa",
  lavenderblush: "#fff0f5",
  lawngreen: "#7cfc00",
  lemonchiffon: "#fffacd",
  lightblue: "#add8e6",
  lightcoral: "#f08080",
  lightcyan: "#e0ffff",
  lightgoldenrodyellow: "#fafad2",
  lightgray: "#d3d3d3",
  lightgreen: "#90ee90",
  lightgrey: "#d3d3d3",
  lightpink: "#ffb6c1",
  lightsalmon: "#ffa07a",
  lightseagreen: "#20b2aa",
  lightskyblue: "#87cefa",
  lightslategray: "#778899",
  lightslategrey: "#778899",
  lightsteelblue: "#b0c4de",
  lightyellow: "#ffffe0",
  lime: "#00ff00",
  limegreen: "#32cd32",
  linen: "#faf0e6",
  magenta: "#ff00ff",
  maroon: "#800000",
  mediumaquamarine: "#66cdaa",
  mediumblue: "#0000cd",
  mediumorchid: "#ba55d3",
  mediumpurple: "#9370db",
  mediumseagreen: "#3cb371",
  mediumslateblue: "#7b68ee",
  mediumspringgreen: "#00fa9a",
  mediumturquoise: "#48d1cc",
  mediumvioletred: "#c71585",
  midnightblue: "#191970",
  mintcream: "#f5fffa",
  mistyrose: "#ffe4e1",
  moccasin: "#ffe4b5",
  navajowhite: "#ffdead",
  navy: "#000080",
  oldlace: "#fdf5e6",
  olive: "#808000",
  olivedrab: "#6b8e23",
  orange: "#ffa500",
  orangered: "#ff4500",
  orchid: "#da70d6",
  palegoldenrod: "#eee8aa",
  palegreen: "#98fb98",
  paleturquoise: "#afeeee",
  palevioletred: "#db7093",
  papayawhip: "#ffefd5",
  peachpuff: "#ffdab9",
  peru: "#cd853f",
  pink: "#ffc0cb",
  plum: "#dda0dd",
  powderblue: "#b0e0e6",
  purple: "#800080",
  rebeccapurple: "#663399",
  red: "#ff0000",
  rosybrown: "#bc8f8f",
  royalblue: "#4169e1",
  saddlebrown: "#8b4513",
  salmon: "#fa8072",
  sandybrown: "#f4a460",
  seagreen: "#2e8b57",
  seashell: "#fff5ee",
  sienna: "#a0522d",
  silver: "#c0c0c0",
  skyblue: "#87ceeb",
  slateblue: "#6a5acd",
  slategray: "#708090",
  slategrey: "#708090",
  snow: "#fffafa",
  springgreen: "#00ff7f",
  steelblue: "#4682b4",
  tan: "#d2b48c",
  teal: "#008080",
  thistle: "#d8bfd8",
  tomato: "#ff6347",
  turquoise: "#40e0d0",
  violet: "#ee82ee",
  wheat: "#f5deb3",
  white: "#ffffff",
  whitesmoke: "#f5f5f5",
  yellow: "#ffff00",
  yellowgreen: "#9acd32",
}

function clampByte(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.min(255, Math.max(0, Math.round(value)))
}

function clampUnit(value: number): number {
  if (!Number.isFinite(value)) return 0
  return Math.min(1, Math.max(0, value))
}

function parseRgbChannel(token: string): number | null {
  const trimmed = token.trim()
  if (!trimmed) return null
  if (trimmed.endsWith("%")) {
    const pct = Number.parseFloat(trimmed.slice(0, -1))
    if (!Number.isFinite(pct)) return null
    return clampByte((pct / 100) * 255)
  }
  const num = Number.parseFloat(trimmed)
  if (!Number.isFinite(num)) return null
  return clampByte(num)
}

function parseAlphaChannel(token: string): number | null {
  const trimmed = token.trim()
  if (!trimmed) return null
  if (trimmed.endsWith("%")) {
    const pct = Number.parseFloat(trimmed.slice(0, -1))
    if (!Number.isFinite(pct)) return null
    return clampUnit(pct / 100)
  }
  const num = Number.parseFloat(trimmed)
  if (!Number.isFinite(num)) return null
  return clampUnit(num)
}

function parseUnitChannel(token: string): number | null {
  const trimmed = token.trim()
  if (!trimmed) return null
  if (trimmed.endsWith("%")) {
    const pct = Number.parseFloat(trimmed.slice(0, -1))
    if (!Number.isFinite(pct)) return null
    return clampUnit(pct / 100)
  }
  const num = Number.parseFloat(trimmed)
  if (!Number.isFinite(num)) return null
  return clampUnit(num)
}

function parseHexColor(hex: string): RgbaColor | null {
  const body = hex.slice(1)
  if (!/^[0-9a-f]+$/i.test(body)) return null
  if (body.length === 3 || body.length === 4) {
    const r = Number.parseInt(body[0]! + body[0]!, 16)
    const g = Number.parseInt(body[1]! + body[1]!, 16)
    const b = Number.parseInt(body[2]! + body[2]!, 16)
    const a =
      body.length === 4
        ? Number.parseInt(body[3]! + body[3]!, 16) / 255
        : 1
    return { r, g, b, a }
  }
  if (body.length === 6 || body.length === 8) {
    const r = Number.parseInt(body.slice(0, 2), 16)
    const g = Number.parseInt(body.slice(2, 4), 16)
    const b = Number.parseInt(body.slice(4, 6), 16)
    const a =
      body.length === 8 ? Number.parseInt(body.slice(6, 8), 16) / 255 : 1
    return { r, g, b, a }
  }
  return null
}

export function parseCssColorToRgba(raw: string): RgbaColor | null {
  const trimmed = raw.trim().toLowerCase()
  if (!trimmed || trimmed === "none" || trimmed === "inherit" || trimmed === "initial" || trimmed === "unset") {
    return null
  }
  if (trimmed === "transparent") {
    return { r: 0, g: 0, b: 0, a: 0 }
  }
  if (trimmed.startsWith("#")) {
    return parseHexColor(trimmed)
  }

  const namedHex = CSS_NAMED_COLORS[trimmed]
  if (namedHex) {
    return parseHexColor(namedHex)
  }

  const rgbMatch = /^rgba?\((.+)\)$/i.exec(trimmed)
  if (rgbMatch) {
    const inner = rgbMatch[1]!.trim()
    if (inner.includes(",")) {
      const parts = inner.split(",").map((part) => part.trim())
      if (parts.length !== 3 && parts.length !== 4) return null
      const r = parseRgbChannel(parts[0]!)
      const g = parseRgbChannel(parts[1]!)
      const b = parseRgbChannel(parts[2]!)
      const a = parts.length === 4 ? parseAlphaChannel(parts[3]!) : 1
      if (r === null || g === null || b === null || a === null) return null
      return { r, g, b, a }
    }

    const slashIdx = inner.indexOf("/")
    const rgbPart = (slashIdx >= 0 ? inner.slice(0, slashIdx) : inner).trim()
    const alphaPart = slashIdx >= 0 ? inner.slice(slashIdx + 1).trim() : null
    const channels = rgbPart.split(/\s+/).filter(Boolean)
    if (channels.length !== 3) return null
    const r = parseRgbChannel(channels[0]!)
    const g = parseRgbChannel(channels[1]!)
    const b = parseRgbChannel(channels[2]!)
    const a = alphaPart !== null ? parseAlphaChannel(alphaPart) : 1
    if (r === null || g === null || b === null || a === null) return null
    return { r, g, b, a }
  }

  const srgbMatch = /^color\(\s*srgb\s+(.+)\)$/i.exec(trimmed)
  if (srgbMatch) {
    const inner = srgbMatch[1]!.trim()
    const slashIdx = inner.indexOf("/")
    const rgbPart = (slashIdx >= 0 ? inner.slice(0, slashIdx) : inner).trim()
    const alphaPart = slashIdx >= 0 ? inner.slice(slashIdx + 1).trim() : null
    const channels = rgbPart.split(/\s+/).filter(Boolean)
    if (channels.length !== 3) return null
    const rUnit = parseUnitChannel(channels[0]!)
    const gUnit = parseUnitChannel(channels[1]!)
    const bUnit = parseUnitChannel(channels[2]!)
    const a = alphaPart !== null ? parseAlphaChannel(alphaPart) : 1
    if (rUnit === null || gUnit === null || bUnit === null || a === null) {
      return null
    }
    return {
      r: clampByte(rUnit * 255),
      g: clampByte(gUnit * 255),
      b: clampByte(bUnit * 255),
      a,
    }
  }

  return null
}

export function compositeRgbaOverRgb(fg: RgbaColor, bg: RgbColor): RgbColor {
  const alpha = clampUnit(fg.a)
  if (alpha <= 0) return bg
  if (alpha >= 1) return { r: fg.r, g: fg.g, b: fg.b }
  const inv = 1 - alpha
  return {
    r: clampByte(fg.r * alpha + bg.r * inv),
    g: clampByte(fg.g * alpha + bg.g * inv),
    b: clampByte(fg.b * alpha + bg.b * inv),
  }
}

export function rgbToHex(r: number, g: number, b: number): string {
  const toHex = (value: number) => clampByte(value).toString(16).padStart(2, "0")
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`
}

function srgbToLinear(channel255: number): number {
  const s = clampUnit(channel255 / 255)
  return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
}

export function computeRelativeLuminance(r: number, g: number, b: number): number {
  return (
    0.2126 * srgbToLinear(r) +
    0.7152 * srgbToLinear(g) +
    0.0722 * srgbToLinear(b)
  )
}

export function isDarkRgb(r: number, g: number, b: number): boolean {
  return computeRelativeLuminance(r, g, b) < 0.179
}

function isAllowedBackgroundImageUrl(rawUrl: string): boolean {
  const trimmed = rawUrl.trim().toLowerCase()
  return trimmed.startsWith("blob:") || trimmed.startsWith("data:image/")
}

export function sanitizeBackgroundImage(
  raw: string | null | undefined
): string | null {
  if (!raw) return null
  const trimmed = raw.trim()
  if (!trimmed || trimmed.toLowerCase() === "none") {
    return null
  }

  const sanitized = trimmed.replace(
    /url\(\s*(?:"([^"]*)"|'([^']*)'|([^)\s"']+))\s*\)/gi,
    (match, dq: string | undefined, sq: string | undefined, uq: string | undefined) => {
      const candidate = (dq ?? sq ?? uq ?? "").trim()
      if (!candidate || !isAllowedBackgroundImageUrl(candidate)) {
        return "none"
      }
      return match
    }
  )

  const strippedLayers = sanitized
    .split(",")
    .map((layer) => layer.trim())
    .filter((layer) => layer.length > 0 && layer.toLowerCase() !== "none")
  if (strippedLayers.length === 0) {
    return null
  }
  return sanitized
}

export function areDetectedDocumentSurfacesEqual(
  a: DetectedDocumentSurface | null,
  b: DetectedDocumentSurface | null
): boolean {
  if (a === b) return true
  if (a === null || b === null) return false
  return (
    a.hasPublisherBackground === b.hasPublisherBackground &&
    a.backgroundColorHex === b.backgroundColorHex &&
    a.backgroundImage === b.backgroundImage &&
    a.backgroundRepeat === b.backgroundRepeat &&
    a.backgroundPosition === b.backgroundPosition &&
    a.backgroundSize === b.backgroundSize &&
    a.isDark === b.isDark &&
    a.foregroundColorHex === b.foregroundColorHex
  )
}

interface CachedDetectedSurfaces {
  reflow?: DetectedDocumentSurface
  fixed?: DetectedDocumentSurface
}

const detectedSurfaceCache = new WeakMap<Document, CachedDetectedSurfaces>()

interface SavedStyleContent {
  readonly styleEl: HTMLStyleElement | SVGStyleElement
  readonly text: string
}

interface ElementSurfaceStyles {
  readonly backgroundColor: string
  readonly backgroundImage: string
  readonly backgroundRepeat: string
  readonly backgroundPosition: string
  readonly backgroundSize: string
  readonly color: string
}

function readElementSurfaceStyles(
  doc: Document,
  el: Element | null | undefined
): ElementSurfaceStyles | null {
  if (!el) return null
  const view = doc.defaultView
  let computed: CSSStyleDeclaration | null = null
  if (view?.getComputedStyle) {
    computed = view.getComputedStyle(el)
  } else if (typeof getComputedStyle === "function") {
    try {
      computed = getComputedStyle(el)
    } catch {
      computed = null
    }
  }
  const inline = (el as Element & { readonly style?: CSSStyleDeclaration }).style

  return {
    backgroundColor:
      computed?.backgroundColor || inline?.backgroundColor || "",
    backgroundImage:
      computed?.backgroundImage || inline?.backgroundImage || "",
    backgroundRepeat:
      computed?.backgroundRepeat || inline?.backgroundRepeat || "",
    backgroundPosition:
      computed?.backgroundPosition || inline?.backgroundPosition || "",
    backgroundSize: computed?.backgroundSize || inline?.backgroundSize || "",
    color: computed?.color || inline?.color || "",
  }
}

function formatLegacyBackgroundAttrUrl(rawAttr: string | null): string | null {
  if (!rawAttr) return null
  const trimmed = rawAttr.trim()
  if (!trimmed) return null
  const escaped = trimmed.replace(/[\\"]/g, "\\$&")
  return sanitizeBackgroundImage(`url("${escaped}")`)
}

export function getOrDetectDocumentSurface(
  doc: Document,
  options?: { readonly isFixedLayout?: boolean }
): DetectedDocumentSurface {
  const isFixedLayout = options?.isFixedLayout === true
  const existing = detectedSurfaceCache.get(doc)
  const cached = isFixedLayout ? existing?.fixed : existing?.reflow
  if (cached) {
    return cached
  }

  const savedStyles: SavedStyleContent[] = []
  for (const styleEl of Array.from(doc.querySelectorAll("style"))) {
    const text = styleEl.textContent ?? ""
    if (
      styleEl.hasAttribute("data-shiro-continuous-style") ||
      text.includes(SHIRO_READER_STYLE_MARKER)
    ) {
      savedStyles.push({ styleEl, text })
      styleEl.textContent = ""
    }
  }

  const frameEl = doc.defaultView?.frameElement as
    | (Element & { readonly style?: CSSStyleDeclaration })
    | null
    | undefined
  const frameStyle = frameEl?.style
  const shouldRestoreFrameDisplay =
    frameStyle !== undefined &&
    typeof frameStyle.getPropertyValue === "function" &&
    frameStyle.display === "none"
  const prevFrameDisplay = shouldRestoreFrameDisplay
    ? frameStyle.getPropertyValue("display")
    : ""
  const prevFrameDisplayPriority = shouldRestoreFrameDisplay
    ? frameStyle.getPropertyPriority("display")
    : ""

  try {
    if (shouldRestoreFrameDisplay) {
      frameStyle.setProperty("display", "block")
    }

    const rootEl = doc.documentElement
    const bodyEl = doc.body
    const htmlStyles = readElementSurfaceStyles(doc, rootEl)
    const bodyStyles = readElementSurfaceStyles(doc, bodyEl)

    let htmlRgba = htmlStyles
      ? parseCssColorToRgba(htmlStyles.backgroundColor)
      : null
    if ((!htmlRgba || htmlRgba.a === 0) && rootEl) {
      const htmlBgAttr = rootEl.getAttribute("bgcolor")
      if (htmlBgAttr) {
        htmlRgba = parseCssColorToRgba(htmlBgAttr)
      }
    }

    let bodyRgba = bodyStyles
      ? parseCssColorToRgba(bodyStyles.backgroundColor)
      : null
    if ((!bodyRgba || bodyRgba.a === 0) && bodyEl) {
      const bodyBgAttr = bodyEl.getAttribute("bgcolor")
      if (bodyBgAttr) {
        bodyRgba = parseCssColorToRgba(bodyBgAttr)
      }
    }

    let effectiveRgb: RgbColor = WHITE_RGB
    if (htmlRgba && htmlRgba.a > 0) {
      effectiveRgb = compositeRgbaOverRgb(htmlRgba, effectiveRgb)
    }
    if (bodyRgba && bodyRgba.a > 0) {
      effectiveRgb = compositeRgbaOverRgb(bodyRgba, effectiveRgb)
    }

    let backgroundImage: string | null = null
    let backgroundRepeat: string | null = null
    let backgroundPosition: string | null = null
    let backgroundSize: string | null = null

    if (!isFixedLayout) {
      const bodyImage = sanitizeBackgroundImage(bodyStyles?.backgroundImage)
      if (bodyImage !== null) {
        backgroundImage = bodyImage
        backgroundRepeat = bodyStyles?.backgroundRepeat?.trim() || null
        backgroundPosition = bodyStyles?.backgroundPosition?.trim() || null
        backgroundSize = bodyStyles?.backgroundSize?.trim() || null
      } else {
        const legacyBodyImage = formatLegacyBackgroundAttrUrl(
          bodyEl?.getAttribute("background") ?? null
        )
        if (legacyBodyImage !== null) {
          backgroundImage = legacyBodyImage
          backgroundRepeat = bodyStyles?.backgroundRepeat?.trim() || null
          backgroundPosition = bodyStyles?.backgroundPosition?.trim() || null
          backgroundSize = bodyStyles?.backgroundSize?.trim() || null
        } else {
          const htmlImage = sanitizeBackgroundImage(htmlStyles?.backgroundImage)
          if (htmlImage !== null) {
            backgroundImage = htmlImage
            backgroundRepeat = htmlStyles?.backgroundRepeat?.trim() || null
            backgroundPosition = htmlStyles?.backgroundPosition?.trim() || null
            backgroundSize = htmlStyles?.backgroundSize?.trim() || null
          }
        }
      }
    }

    const hasBgColor =
      (bodyRgba !== null && bodyRgba.a > 0) ||
      (htmlRgba !== null && htmlRgba.a > 0)
    const hasPublisherBackground = hasBgColor || backgroundImage !== null

    const bodyFg = bodyStyles ? parseCssColorToRgba(bodyStyles.color) : null
    const htmlFg = htmlStyles ? parseCssColorToRgba(htmlStyles.color) : null
    const fgRgba =
      bodyFg && bodyFg.a > 0
        ? bodyFg
        : htmlFg && htmlFg.a > 0
          ? htmlFg
          : null

    let foregroundColorHex: string | null = null
    if (fgRgba) {
      const resolvedFg =
        fgRgba.a < 1 ? compositeRgbaOverRgb(fgRgba, effectiveRgb) : fgRgba
      foregroundColorHex = rgbToHex(resolvedFg.r, resolvedFg.g, resolvedFg.b)
    }

    let isDark = false
    if (hasBgColor) {
      isDark = isDarkRgb(effectiveRgb.r, effectiveRgb.g, effectiveRgb.b)
    } else if (backgroundImage !== null && fgRgba !== null) {
      const fgLum = computeRelativeLuminance(fgRgba.r, fgRgba.g, fgRgba.b)
      isDark = fgLum > 0.5
    }

    const detected: DetectedDocumentSurface = {
      hasPublisherBackground,
      backgroundColorHex: rgbToHex(
        effectiveRgb.r,
        effectiveRgb.g,
        effectiveRgb.b
      ),
      backgroundImage,
      backgroundRepeat,
      backgroundPosition,
      backgroundSize,
      isDark,
      foregroundColorHex,
    }

    const bucket = existing ?? {}
    if (isFixedLayout) {
      bucket.fixed = detected
    } else {
      bucket.reflow = detected
    }
    detectedSurfaceCache.set(doc, bucket)
    return detected
  } finally {
    if (shouldRestoreFrameDisplay) {
      if (prevFrameDisplay) {
        frameStyle.setProperty(
          "display",
          prevFrameDisplay,
          prevFrameDisplayPriority
        )
      } else {
        frameStyle.removeProperty("display")
      }
    }
    for (const saved of savedStyles) {
      saved.styleEl.textContent = saved.text
    }
  }
}

interface SavedCssProp {
  readonly value: string
  readonly priority: string
}

const SNAPSHOTTED_BACKGROUND_LONGHANDS = [
  "background-color",
  "background-image",
  "background-repeat",
  "background-position",
  "background-size",
  "background-attachment",
  "background-origin",
  "background-clip",
] as const

interface SavedElementBackground {
  readonly element: Element
  readonly bgcolorAttr: string | null
  readonly backgroundAttr: string | null
  readonly backgroundShorthand: SavedCssProp | null
  readonly longhands: ReadonlyArray<
    readonly [string, SavedCssProp]
  >
}

interface InlineBackgroundSnapshot {
  readonly descendants: readonly SavedElementBackground[]
}

const inlineBackgroundSnapshots = new WeakMap<Document, InlineBackgroundSnapshot>()

function captureElementBackground(el: Element): SavedElementBackground {
  const bgcolorAttr = el.getAttribute("bgcolor")
  const backgroundAttr = el.getAttribute("background")
  const styled = el as Element & { readonly style?: CSSStyleDeclaration }
  const style = styled.style

  let backgroundShorthand: SavedCssProp | null = null
  const longhands: Array<readonly [string, SavedCssProp]> = []

  if (style && typeof style.getPropertyValue === "function") {
    const bgVal = style.getPropertyValue("background")
    if (bgVal) {
      backgroundShorthand = {
        value: bgVal,
        priority: style.getPropertyPriority("background"),
      }
    }
    for (const prop of SNAPSHOTTED_BACKGROUND_LONGHANDS) {
      const value = style.getPropertyValue(prop)
      if (value) {
        longhands.push([
          prop,
          {
            value,
            priority: style.getPropertyPriority(prop),
          },
        ])
      }
    }
  }

  return {
    element: el,
    bgcolorAttr,
    backgroundAttr,
    backgroundShorthand,
    longhands,
  }
}

function clearElementInlineBackground(el: Element | null | undefined): void {
  if (!el) return
  if (typeof el.removeAttribute === "function") {
    el.removeAttribute("bgcolor")
    el.removeAttribute("background")
  }
  const styled = el as Element & { readonly style?: CSSStyleDeclaration }
  const style = styled.style
  if (!style || typeof style.removeProperty !== "function") return
  style.removeProperty("background")
  style.removeProperty("background-color")
  style.removeProperty("background-image")
}

function restoreElementBackground(saved: SavedElementBackground): void {
  const { element, bgcolorAttr, backgroundAttr, backgroundShorthand, longhands } =
    saved
  if (typeof element.setAttribute === "function") {
    if (bgcolorAttr !== null) {
      element.setAttribute("bgcolor", bgcolorAttr)
    }
    if (backgroundAttr !== null) {
      element.setAttribute("background", backgroundAttr)
    }
  }
  const styled = element as Element & { readonly style?: CSSStyleDeclaration }
  const style = styled.style
  if (!style || typeof style.setProperty !== "function") return

  if (backgroundShorthand?.value) {
    style.setProperty(
      "background",
      backgroundShorthand.value,
      backgroundShorthand.priority
    )
  }
  for (const [prop, savedProp] of longhands) {
    style.setProperty(prop, savedProp.value, savedProp.priority)
  }
}

export function snapshotPublisherInlineBackgrounds(doc: Document): void {
  if (inlineBackgroundSnapshots.has(doc)) return

  const descendants: SavedElementBackground[] = []
  const styledDescendants = doc.body?.querySelectorAll(
    "[style], [bgcolor], [background]"
  )
  if (styledDescendants) {
    for (const el of Array.from(styledDescendants)) {
      if (
        typeof el.matches === "function" &&
        el.matches(PRESERVED_BACKGROUND_SELECTOR)
      ) {
        continue
      }
      descendants.push(captureElementBackground(el))
    }
  }

  inlineBackgroundSnapshots.set(doc, { descendants })
}

export function syncPublisherInlineBackgrounds(
  doc: Document,
  mode: "default" | "override",
  options?: { readonly preserveBodyBackground?: boolean }
): void {
  snapshotPublisherInlineBackgrounds(doc)

  clearElementInlineBackground(doc.documentElement)
  if (!options?.preserveBodyBackground) {
    clearElementInlineBackground(doc.body)
  }

  if (mode === "override") {
    const styledDescendants = doc.body?.querySelectorAll(
      "[style], [bgcolor], [background]"
    )
    if (!styledDescendants) return
    for (const el of Array.from(styledDescendants)) {
      if (
        typeof el.matches === "function" &&
        el.matches(PRESERVED_BACKGROUND_SELECTOR)
      ) {
        continue
      }
      clearElementInlineBackground(el)
    }
    return
  }

  const snapshot = inlineBackgroundSnapshots.get(doc)
  if (!snapshot) return
  for (const saved of snapshot.descendants) {
    restoreElementBackground(saved)
  }
}

export function applySurfaceBackgroundToElement(
  el: HTMLElement,
  surface: DetectedDocumentSurface | null
): void {
  const { style } = el
  if (surface === null) {
    style.removeProperty("background-color")
    style.removeProperty("background-image")
    style.removeProperty("background-repeat")
    style.removeProperty("background-position")
    style.removeProperty("background-size")
    return
  }

  style.backgroundColor = surface.backgroundColorHex
  if (surface.backgroundImage !== null) {
    style.backgroundImage = surface.backgroundImage
    style.backgroundRepeat = surface.backgroundRepeat ?? "repeat"
    style.backgroundPosition = surface.backgroundPosition ?? "0% 0%"
    style.backgroundSize = surface.backgroundSize ?? "auto"
  } else {
    style.removeProperty("background-image")
    style.removeProperty("background-repeat")
    style.removeProperty("background-position")
    style.removeProperty("background-size")
  }
}
