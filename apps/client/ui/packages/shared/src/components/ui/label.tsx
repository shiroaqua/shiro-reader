import type { ComponentProps } from "react"
import { cn } from "cn"

/** Form label; pairs with `Input`, `Textarea`, `NativeSelect`, `Slider` via `htmlFor`. */
function Label({ className, ...props }: ComponentProps<"label">) {
  return (
    <label
      data-slot="label"
      className={cn(
        "flex items-center gap-1.5 text-sm font-medium text-foreground select-none peer-disabled:opacity-50",
        className
      )}
      {...props}
    />
  )
}

/** Vertical label + control + description stack. */
function Field({ className, ...props }: ComponentProps<"div">) {
  return <div data-slot="field" className={cn("grid gap-1.5", className)} {...props} />
}

function FieldDescription({ className, ...props }: ComponentProps<"p">) {
  return (
    <p
      data-slot="field-description"
      className={cn("text-xs text-muted-foreground", className)}
      {...props}
    />
  )
}

export { Label, Field, FieldDescription }
