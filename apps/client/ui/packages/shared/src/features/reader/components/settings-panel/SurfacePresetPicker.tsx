import { Check } from "lucide-react"
import type { AppTheme } from "@shiro/ui-shared/lib/theme"
import { useTranslation, type LocalTranslationKey } from "@shiro/ui-shared/lib/i18n"
import { Toggle } from "@shiro/ui-shared/components/ui/toggle"
import type { ReaderSurfacePreset } from "../../contracts/settings"
import {
  READER_SURFACE_PRESETS,
  resolveSurfacePalette,
} from "../../settings/defaults"

const SURFACE_LABEL_KEYS: Readonly<
  Record<ReaderSurfacePreset, LocalTranslationKey>
> = {
  follow_app: "local.reader.settings.surface.follow_app",
  paper_light: "local.reader.settings.surface.paper_light",
  sepia_warm: "local.reader.settings.surface.sepia_warm",
  eye_green: "local.reader.settings.surface.eye_green",
  night_dark: "local.reader.settings.surface.night_dark",
  amoled_black: "local.reader.settings.surface.amoled_black",
}

export interface SurfacePresetPickerProps {
  readonly value: ReaderSurfacePreset
  readonly appTheme: AppTheme
  readonly onChange: (surface: ReaderSurfacePreset) => void
}

export function SurfacePresetPicker({
  value,
  appTheme,
  onChange,
}: SurfacePresetPickerProps) {
  const { t } = useTranslation()

  return (
    <div className="grid grid-cols-2 gap-2.5">
      {READER_SURFACE_PRESETS.map((preset) => {
        const palette = resolveSurfacePalette(preset, appTheme)
        const selected = value === preset
        return (
          <Toggle
            key={preset}
            type="button"
            variant="ghost"
            size="sm"
            pressed={selected}
            onPressedChange={() => onChange(preset)}
            className="h-auto min-w-0 flex-col items-stretch gap-1.5 rounded-xl p-1.5 font-normal hover:bg-muted/70 data-pressed:bg-secondary/60 data-pressed:font-medium data-pressed:ring-2 data-pressed:ring-primary/50 pointer-coarse:h-auto in-data-[dark-surface=true]:hover:bg-background/60 in-data-[dark-surface=true]:data-pressed:bg-background"
          >
            <span
              className="relative flex h-12 w-full items-start justify-end rounded-lg p-1.5 ring-1 ring-foreground/15"
              style={{
                backgroundColor: palette.backgroundHex,
                color: palette.foregroundHex,
              }}
            >
              {selected && (
                <span
                  className="flex size-4 items-center justify-center rounded-full"
                  style={{
                    backgroundColor: palette.foregroundHex,
                    color: palette.backgroundHex,
                  }}
                >
                  <Check className="size-2.5" strokeWidth={3} aria-hidden="true" />
                </span>
              )}
            </span>
            <span className="truncate text-center text-xs">
              {t(SURFACE_LABEL_KEYS[preset])}
            </span>
          </Toggle>
        )
      })}
    </div>
  )
}
