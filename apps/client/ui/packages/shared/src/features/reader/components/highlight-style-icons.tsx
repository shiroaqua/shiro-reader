import { Check } from "lucide-react"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import {
  HIGHLIGHT_PALETTE,
  colorsMatchHex,
  setActiveHighlightColor,
  toOpaqueHexColor,
  useActiveHighlightColor,
} from "../annotations/palette"
import type { HighlightStyle } from "../contracts/annotations"

export interface HighlightStyleIconProps {
  readonly style: HighlightStyle
  readonly color?: string | null | undefined
  readonly className?: string | undefined
}

export function HighlightStyleIcon({
  style,
  color,
  className,
}: HighlightStyleIconProps) {
  const hex = toOpaqueHexColor(color)

  switch (style) {
    case "highlight":
      return (
        <svg
          viewBox="0 0 20 20"
          aria-hidden="true"
          className={cn("size-4 shrink-0", className)}
        >
          <rect
            x="2.5"
            y="2.5"
            width="15"
            height="15"
            rx="3.5"
            fill={hex}
            fillOpacity={0.42}
          />
          <path
            d="M6.2 14.5L10 5l3.8 9.5M7.5 11.7h5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      )

    case "underline":
      return (
        <svg
          viewBox="0 0 20 20"
          aria-hidden="true"
          className={cn("size-4 shrink-0", className)}
        >
          <path
            d="M6.5 12.8L10 4.2l3.5 8.6M7.7 10.3h4.6"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <rect x="4" y="15.2" width="12" height="2.2" rx="1" fill={hex} />
        </svg>
      )

    case "wavy_underline":
      return (
        <svg
          viewBox="0 0 20 20"
          aria-hidden="true"
          className={cn("size-4 shrink-0", className)}
        >
          <path
            d="M6.5 12.6L10 4.2l3.5 8.4M7.7 10.1h4.6"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <path
            d="M3.5 16.1c1.1-1.3 2.1-1.3 3.2 0s2.1 1.3 3.2 0 2.1-1.3 3.2 0 2.1 1.3 3.4 0"
            fill="none"
            stroke={hex}
            strokeWidth="1.8"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      )

    case "strikethrough":
      return (
        <svg
          viewBox="0 0 20 20"
          aria-hidden="true"
          className={cn("size-4 shrink-0", className)}
        >
          <path
            d="M6.2 14.5L10 5l3.8 9.5M7.5 11.7h5"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <rect x="3.2" y="9.3" width="13.6" height="2" rx="1" fill={hex} />
        </svg>
      )
  }
}

export function HighlightColorSwatchDot({
  color,
  className,
}: {
  readonly color?: string | null | undefined
  readonly className?: string | undefined
}) {
  const hex = toOpaqueHexColor(color)
  return (
    <span
      aria-hidden="true"
      style={{ backgroundColor: hex }}
      className={cn(
        "inline-block size-3.5 shrink-0 rounded-full ring-1 ring-black/15 dark:ring-white/25",
        className
      )}
    />
  )
}

export function HighlightColorPickerSubpanel({
  onSelectColor,
}: {
  readonly onSelectColor?: (() => void) | undefined
}) {
  const { t } = useTranslation()
  const activeColor = useActiveHighlightColor()

  return (
    <div
      role="group"
      aria-label={t("local.reader.highlight.color.picker")}
      className="flex items-center justify-center gap-2"
    >
      {HIGHLIGHT_PALETTE.map((preset) => {
        const selected = colorsMatchHex(activeColor, preset.hex)
        return (
          <button
            key={preset.id}
            type="button"
            aria-label={t(preset.labelKey)}
            aria-pressed={selected}
            title={t(preset.labelKey)}
            style={{ backgroundColor: preset.hex }}
            onMouseDown={(event) => {
              // Keep the active selection alive inside the chapter iframe.
              event.preventDefault()
            }}
            onClick={() => {
              setActiveHighlightColor(preset.hex)
              onSelectColor?.()
            }}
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
  )
}
