import type { CSSProperties, ComponentProps } from "react"
import { cn } from "cn"

type SliderProps = Omit<ComponentProps<"input">, "type" | "value" | "min" | "max"> & {
  value: number
  min: number
  max: number
}

/**
 * Flat range slider. Wraps the native `<input type="range">` so keyboard,
 * pointer and form semantics stay native; the track fill is driven by the
 * `--slider-fill` custom property (see `[data-slot="slider"]` in styles.css).
 */
function Slider({ className, style, value, min, max, ...props }: SliderProps) {
  const span = max - min
  const ratio = span > 0 ? (Math.min(Math.max(value, min), max) - min) / span : 0
  return (
    <input
      type="range"
      data-slot="slider"
      value={value}
      min={min}
      max={max}
      className={cn("w-full min-w-0", className)}
      style={{ ...style, "--slider-fill": `${ratio * 100}%` } as CSSProperties}
      {...props}
    />
  )
}

export { Slider }
