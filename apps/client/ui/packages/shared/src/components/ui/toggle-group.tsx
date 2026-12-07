import type { ReactNode } from "react"
import { Toggle as TogglePrimitive } from "@base-ui/react/toggle"
import { ToggleGroup as ToggleGroupPrimitive } from "@base-ui/react/toggle-group"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "cn"

const toggleGroupVariants = cva("flex min-w-0", {
  variants: {
    variant: {
      /** One track, the pressed item lifts onto a card-colored pill. */
      segmented: "gap-0.5 rounded-lg bg-muted p-0.5",
      /** Separate soft chips; the pressed chip turns tonal. */
      chips: "flex-wrap gap-1.5",
    },
  },
  defaultVariants: { variant: "segmented" },
})

const toggleGroupItemVariants = cva(
  "inline-flex min-w-0 flex-1 items-center justify-center gap-1.5 font-medium whitespace-nowrap transition-colors outline-none select-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        segmented:
          "rounded-md text-muted-foreground hover:text-foreground data-pressed:bg-card data-pressed:text-foreground in-data-[dark-surface=true]:data-pressed:bg-accent",
        chips:
          "rounded-lg bg-muted text-foreground hover:bg-accent/70 data-pressed:bg-secondary data-pressed:text-secondary-foreground data-pressed:ring-2 data-pressed:ring-primary/40",
      },
      size: {
        default: "h-8 px-3 text-sm pointer-coarse:h-10",
        sm: "h-7 px-2.5 text-xs pointer-coarse:h-9",
      },
    },
    defaultVariants: { variant: "segmented", size: "sm" },
  }
)

type ToggleGroupVariant = NonNullable<VariantProps<typeof toggleGroupVariants>["variant"]>
type ToggleGroupSize = NonNullable<VariantProps<typeof toggleGroupItemVariants>["size"]>

export type ToggleGroupOption<Value extends string> = {
  value: Value
  label: ReactNode
  /** Accessible name when `label` is not plain text (e.g. icon-only). */
  ariaLabel?: string | undefined
  title?: string | undefined
  disabled?: boolean | undefined
}

/**
 * Single-select group of toggle buttons (segmented control). Each option is a
 * `button[aria-pressed]`; pressing the active option keeps it selected.
 */
function ToggleGroup<Value extends string>({
  value,
  onValueChange,
  options,
  variant = "segmented",
  size = "sm",
  disabled,
  className,
  itemClassName,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
}: {
  value: Value | null
  onValueChange: (value: Value) => void
  options: readonly ToggleGroupOption<Value>[]
  variant?: ToggleGroupVariant | undefined
  size?: ToggleGroupSize | undefined
  disabled?: boolean | undefined
  className?: string | undefined
  itemClassName?: string | undefined
  "aria-label"?: string | undefined
  "aria-labelledby"?: string | undefined
}) {
  return (
    <ToggleGroupPrimitive<Value>
      data-slot="toggle-group"
      data-variant={variant}
      value={value === null ? [] : [value]}
      onValueChange={(next) => {
        const picked = next[0]
        if (picked !== undefined && picked !== value) onValueChange(picked)
      }}
      disabled={disabled}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      className={cn(toggleGroupVariants({ variant }), className)}
    >
      {options.map((option) => (
        <TogglePrimitive<Value>
          key={option.value}
          value={option.value}
          disabled={option.disabled}
          aria-label={option.ariaLabel}
          title={option.title}
          data-slot="toggle-group-item"
          className={cn(toggleGroupItemVariants({ variant, size }), itemClassName)}
        >
          {option.label}
        </TogglePrimitive>
      ))}
    </ToggleGroupPrimitive>
  )
}

export { ToggleGroup, toggleGroupItemVariants }
