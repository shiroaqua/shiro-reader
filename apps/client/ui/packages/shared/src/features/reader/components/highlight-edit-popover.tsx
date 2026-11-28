import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react"
import { createPortal } from "react-dom"
import { Check, Copy, Trash2 } from "lucide-react"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import {
  HIGHLIGHT_PALETTE,
  HIGHLIGHT_STYLES,
  colorsMatchHex,
  getHighlightStyleLabelKey,
  setActiveHighlightColor,
  toOpaqueHexColor,
} from "../annotations/palette"
import type {
  HighlightAppearance,
  HighlightItem,
  HighlightStyle,
} from "../contracts/annotations"
import type { SelectionAnchorGeometry } from "../contracts/selection"
import {
  computeToolbarPosition,
  type SafeViewportInsets,
} from "../selection/geometry"
import { HighlightStyleIcon } from "./highlight-style-icons"
import type { SelectionToolbarViewportBounds } from "./selection-toolbar"

export interface HighlightEditPopoverProps {
  readonly highlight: HighlightItem | null
  readonly anchor: SelectionAnchorGeometry | null
  readonly viewportBounds?: SelectionToolbarViewportBounds | null | undefined
  readonly safeInsets?: SafeViewportInsets | undefined
  readonly viewportCssVars?: Readonly<Record<string, string>> | undefined
  readonly isDarkSurface?: boolean | undefined
  readonly onChangeAppearance: (
    highlight: HighlightItem,
    appearance: HighlightAppearance
  ) => Promise<void> | void
  readonly onCopy: (quote: string) => Promise<void> | void
  readonly onDelete: (highlight: HighlightItem) => Promise<void> | void
  readonly onClose: () => void
}

export function HighlightEditPopover({
  highlight,
  anchor,
  viewportBounds,
  safeInsets,
  viewportCssVars,
  isDarkSurface = false,
  onChangeAppearance,
  onCopy,
  onDelete,
  onClose,
}: HighlightEditPopoverProps) {
  const { t } = useTranslation()
  const popoverRef = useRef<HTMLDivElement | null>(null)
  const [popoverSize, setPopoverSize] = useState<{
    readonly width: number
    readonly height: number
  }>({ width: 220, height: 82 })

  useLayoutEffect(() => {
    const el = popoverRef.current
    if (!el || !highlight || !anchor) return

    const measure = () => {
      const rect = el.getBoundingClientRect()
      const width = rect.width > 0 ? rect.width : el.offsetWidth || 220
      const height = rect.height > 0 ? rect.height : el.offsetHeight || 82
      setPopoverSize((prev) =>
        prev.width === width && prev.height === height
          ? prev
          : { width, height }
      )
    }

    measure()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(measure)
    observer.observe(el)
    return () => {
      observer.disconnect()
    }
  }, [highlight, anchor])

  useEffect(() => {
    if (!highlight || !anchor || typeof document === "undefined") return

    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault()
        onClose()
      }
    }
    const handlePointerDownOutside = (event: PointerEvent) => {
      const el = popoverRef.current
      if (!el) return
      if (event.target instanceof Node && el.contains(event.target)) {
        return
      }
      onClose()
    }

    document.addEventListener("keydown", handleKeyDown)
    document.addEventListener("pointerdown", handlePointerDownOutside)
    return () => {
      document.removeEventListener("keydown", handleKeyDown)
      document.removeEventListener("pointerdown", handlePointerDownOutside)
    }
  }, [highlight, anchor, onClose])

  if (!highlight || !anchor || typeof document === "undefined") {
    return null
  }

  const viewportWidth =
    typeof window !== "undefined" ? window.innerWidth : 1024
  const viewportHeight =
    typeof window !== "undefined" ? window.innerHeight : 768
  const resolvedBounds =
    viewportBounds && viewportBounds.width > 0 && viewportBounds.height > 0
      ? viewportBounds
      : { left: 0, top: 0, width: viewportWidth, height: viewportHeight }

  const position = computeToolbarPosition(
    anchor,
    popoverSize,
    resolvedBounds,
    safeInsets,
    { width: viewportWidth, height: viewportHeight }
  )

  const currentColor = toOpaqueHexColor(highlight.appearance.color)
  const currentStyle = highlight.appearance.style
  const surfaceVarsStyle = (viewportCssVars ?? {}) as CSSProperties

  const handleStyleClick = (style: HighlightStyle) => {
    if (style === currentStyle) return
    void onChangeAppearance(highlight, {
      style,
      color: currentColor,
    })
  }

  const handleColorClick = (hex: string) => {
    setActiveHighlightColor(hex)
    if (colorsMatchHex(currentColor, hex)) return
    void onChangeAppearance(highlight, {
      style: currentStyle,
      color: hex,
    })
  }

  return createPortal(
    <div
      ref={popoverRef}
      role="dialog"
      aria-label={t("local.reader.highlight.edit_toolbar_label")}
      data-testid="highlight-edit-popover"
      data-placement={position.placement}
      data-dark-surface={isDarkSurface ? "true" : "false"}
      style={{
        ...surfaceVarsStyle,
        colorScheme: isDarkSurface ? "dark" : "light",
        position: "fixed",
        left: `${position.left}px`,
        top: `${position.top}px`,
        zIndex: 120,
        backgroundColor: "var(--reader-chrome-bg, var(--popover))",
        color: "var(--reader-fg, var(--popover-foreground))",
        borderColor: "var(--reader-chrome-border, var(--border))",
      }}
      className="relative flex flex-col rounded-xl border shadow-lg backdrop-blur-sm select-none"
    >
      <div className="flex items-center gap-1 p-1">
        {HIGHLIGHT_STYLES.map((style) => {
          const isSelected = currentStyle === style
          return (
            <button
              key={style}
              type="button"
              aria-label={t(getHighlightStyleLabelKey(style))}
              aria-pressed={isSelected}
              title={t(getHighlightStyleLabelKey(style))}
              onClick={() => handleStyleClick(style)}
              className={cn(
                "inline-flex items-center justify-center rounded-lg px-2 py-1.5 transition-colors",
                "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                isDarkSurface ? "hover:bg-white/10" : "hover:bg-black/5",
                isSelected && (isDarkSurface ? "bg-white/15" : "bg-black/10")
              )}
            >
              <HighlightStyleIcon style={style} color={currentColor} />
            </button>
          )
        })}

        <span
          aria-hidden="true"
          style={{
            backgroundColor: "var(--reader-chrome-border, var(--border))",
          }}
          className="mx-0.5 h-4 w-px"
        />

        <button
          type="button"
          aria-label={t("local.reader.selection.copy")}
          title={t("local.reader.selection.copy")}
          onClick={() => {
            void onCopy(highlight.quote)
            onClose()
          }}
          className={cn(
            "inline-flex items-center justify-center rounded-lg px-2 py-1.5 transition-colors",
            "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            isDarkSurface ? "hover:bg-white/10" : "hover:bg-black/5"
          )}
        >
          <Copy className="size-4" aria-hidden="true" />
        </button>

        <button
          type="button"
          aria-label={t("local.reader.highlight.delete")}
          title={t("local.reader.highlight.delete")}
          onClick={() => {
            void onDelete(highlight)
            onClose()
          }}
          className={cn(
            "inline-flex items-center justify-center rounded-lg px-2 py-1.5 text-destructive transition-colors",
            "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            isDarkSurface ? "hover:bg-white/10" : "hover:bg-black/5"
          )}
        >
          <Trash2 className="size-4" aria-hidden="true" />
        </button>
      </div>

      <div
        role="group"
        aria-label={t("local.reader.highlight.color.picker")}
        style={{ borderColor: "var(--reader-chrome-border, var(--border))" }}
        className="flex items-center justify-center gap-2 border-t px-2.5 py-2"
      >
        {HIGHLIGHT_PALETTE.map((preset) => {
          const selected = colorsMatchHex(currentColor, preset.hex)
          return (
            <button
              key={preset.id}
              type="button"
              aria-label={t(preset.labelKey)}
              aria-pressed={selected}
              title={t(preset.labelKey)}
              style={{ backgroundColor: preset.hex }}
              onClick={() => handleColorClick(preset.hex)}
              className={cn(
                "flex size-5 items-center justify-center rounded-full ring-1 ring-black/15 transition-transform hover:scale-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                selected &&
                  "ring-2 ring-foreground ring-offset-2 ring-offset-background"
              )}
            >
              {selected && (
                <Check
                  className="size-3 text-white drop-shadow-xs"
                  aria-hidden="true"
                />
              )}
            </button>
          )
        })}
      </div>

      {position.placement !== "inside-top" && (
        <span
          aria-hidden="true"
          style={{
            left: `${position.arrowOffsetX}px`,
            backgroundColor: "var(--reader-chrome-bg, var(--popover))",
            borderColor: "var(--reader-chrome-border, var(--border))",
          }}
          className={cn(
            "pointer-events-none absolute size-2.5 -translate-x-1/2 rotate-45 border",
            position.placement === "top"
              ? "-bottom-1.5 border-t-0 border-l-0"
              : "-top-1.5 border-r-0 border-b-0"
          )}
        />
      )}
    </div>,
    document.body
  )
}
