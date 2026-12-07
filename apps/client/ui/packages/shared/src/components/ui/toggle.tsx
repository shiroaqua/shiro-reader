import { Toggle as TogglePrimitive } from "@base-ui/react/toggle"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "cn"

const toggleVariants = cva(
  "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-lg text-sm font-medium whitespace-nowrap transition-colors outline-none select-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        /** Transparent until pressed; for toolbar icon toggles. */
        ghost:
          "hover:bg-accent/70 hover:text-accent-foreground data-pressed:bg-accent data-pressed:text-accent-foreground",
        /** Neutral fill; pressed state turns tonal. */
        soft: "bg-muted text-foreground hover:bg-accent/70 data-pressed:bg-secondary data-pressed:text-secondary-foreground data-pressed:ring-2 data-pressed:ring-primary/40",
      },
      size: {
        default: "h-8 px-3 pointer-coarse:h-10",
        sm: "h-7 rounded-md px-2.5 text-xs pointer-coarse:h-9",
        icon: "size-8 pointer-coarse:size-10",
        "icon-sm": "size-7 rounded-md pointer-coarse:size-9",
      },
    },
    defaultVariants: {
      variant: "ghost",
      size: "default",
    },
  }
)

function Toggle<Value extends string>({
  className,
  variant,
  size,
  ...props
}: TogglePrimitive.Props<Value> & VariantProps<typeof toggleVariants>) {
  return (
    <TogglePrimitive
      data-slot="toggle"
      className={cn(toggleVariants({ variant, size, className }))}
      {...props}
    />
  )
}

export { Toggle, toggleVariants }
