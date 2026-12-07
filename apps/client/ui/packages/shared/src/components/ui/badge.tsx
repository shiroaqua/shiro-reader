import type { ComponentProps } from "react"
import { cva, type VariantProps } from "class-variance-authority"
import { cn } from "cn"

const badgeVariants = cva(
  "inline-flex w-fit shrink-0 items-center justify-center gap-1 rounded-full font-medium whitespace-nowrap tabular-nums [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-3",
  {
    variants: {
      variant: {
        /** Tonal, theme-tinted. */
        default: "bg-secondary text-secondary-foreground",
        solid: "bg-primary text-primary-foreground",
        muted: "bg-muted text-muted-foreground",
        success: "bg-success/12 text-success",
        warning: "bg-warning/12 text-warning",
        info: "bg-info/12 text-info",
        destructive: "bg-destructive/10 text-destructive",
      },
      size: {
        default: "h-5 min-w-5 px-2 text-xs",
        sm: "h-4 min-w-4 px-1.5 text-2xs",
      },
    },
    defaultVariants: { variant: "default", size: "default" },
  }
)

function Badge({
  className,
  variant,
  size,
  ...props
}: ComponentProps<"span"> & VariantProps<typeof badgeVariants>) {
  return (
    <span
      data-slot="badge"
      className={cn(badgeVariants({ variant, size }), className)}
      {...props}
    />
  )
}

/** Small status dot (e.g. "restart pending"). */
function StatusDot({
  className,
  tone = "warning",
  ...props
}: ComponentProps<"span"> & { tone?: "primary" | "success" | "warning" | "info" | "destructive" }) {
  return (
    <span
      data-slot="status-dot"
      className={cn(
        "inline-block size-2 shrink-0 rounded-full",
        {
          primary: "bg-primary",
          success: "bg-success",
          warning: "bg-warning",
          info: "bg-info",
          destructive: "bg-destructive",
        }[tone],
        className
      )}
      {...props}
    />
  )
}

export { Badge, StatusDot, badgeVariants }
