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
    <div className="grid grid-cols-3 gap-2">
      {READER_SURFACE_PRESETS.map((preset) => {
        const palette = resolveSurfacePalette(preset, appTheme)
        const selected = value === preset
        return (
          <Toggle
            key={preset}
            type="button"
            variant="soft"
            size="sm"
            pressed={selected}
            onPressedChange={() => onChange(preset)}
            className="min-w-0 justify-start gap-2 bg-card px-2 font-normal data-pressed:font-medium in-data-[dark-surface=true]:bg-background"
          >
            <span
              className="flex size-4 shrink-0 items-center justify-center rounded-full ring-1 ring-foreground/15"
              style={{
                backgroundColor: palette.backgroundHex,
                color: palette.foregroundHex,
              }}
            >
              {selected && <Check className="size-2.5" aria-hidden="true" />}
            </span>
            <span className="truncate">{t(SURFACE_LABEL_KEYS[preset])}</span>
          </Toggle>
        )
      })}
    </div>
  )
}
