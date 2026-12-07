import * as React from "react"
import { ChevronDown } from "lucide-react"
import { cn } from "cn"

/**
 * Native `<select>` styled to match `Input`. `className` sizes the wrapper;
 * the select fills it.
 */
function NativeSelect({
  className,
  ...props
}: React.ComponentProps<"select">) {
  return (
    <div
      data-slot="native-select-wrapper"
      className={cn("relative h-8 w-full min-w-0 pointer-coarse:h-10", className)}
    >
      <select
        data-slot="native-select"
        className="size-full min-w-0 appearance-none rounded-lg bg-muted pr-8 pl-3 text-sm transition-[color,background-color,box-shadow] outline-none hover:bg-accent/60 focus-visible:ring-2 focus-visible:ring-ring/50 disabled:pointer-events-none disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:ring-2 aria-invalid:ring-destructive/30"
        {...props}
      />
      <ChevronDown
        aria-hidden="true"
        className="pointer-events-none absolute top-1/2 right-2.5 size-4 -translate-y-1/2 text-muted-foreground"
      />
    </div>
  )
}

export { NativeSelect }
