import { useId, useState, type CSSProperties, type ReactNode } from "react"
import {
  ALargeSmall,
  ChevronLeft,
  ChevronRight,
  LayoutGrid,
  MoreHorizontal,
  Palette,
  Pointer,
  RotateCcw,
} from "lucide-react"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@shiro/ui-shared/components/ui/dropdown-menu"
import { Label } from "@shiro/ui-shared/components/ui/label"
import { Slider } from "@shiro/ui-shared/components/ui/slider"
import { Switch } from "@shiro/ui-shared/components/ui/switch"
import {
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
} from "@shiro/ui-shared/components/ui/tabs"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import {
  useTranslation,
  type LocalTranslationKey,
} from "@shiro/ui-shared/lib/i18n"
import { DEFAULT_APP_THEME } from "@shiro/ui-shared/lib/theme"
import { cn } from "cn"
import type { EngineCapabilities } from "../../contracts/engine"
import type {
  CustomFontMeta,
  ReaderColumnCount,
  ReaderFlowMode,
  ReaderFontChoice,
  ReaderProfile,
  ReaderProfilePatch,
  ReaderTextAlign,
} from "../../contracts/settings"
import {
  countBookOverrides,
  hasBookOverrides,
  isFieldOverridden,
} from "../../settings/cascade"
import { READER_SETTING_BOUNDS } from "../../settings/defaults"
import {
  deleteCustomFont,
  pickAndImportCustomFont,
  resetBookReaderOverrides,
  resetGlobalReaderSettings,
  setBookReaderOverrideField,
  updateGlobalReaderField,
  useEffectiveReaderProfile,
  useSystemFonts,
} from "../../settings/reader-settings-store"
import { FontPickerModal } from "./FontPickerModal"
import { SurfacePresetPicker } from "./SurfacePresetPicker"

export type SettingsScope = "global" | "book"
export type SettingsSection = keyof ReaderProfile

export interface ReaderSettingsPanelProps {
  readonly bookHash: string
  readonly capabilities: EngineCapabilities
  readonly isMobile?: boolean | undefined
  readonly surfaceCssVars?: Readonly<Record<string, string>> | undefined
  readonly isDarkSurface?: boolean | undefined
  readonly renderTitle?: ((title: string) => ReactNode) | undefined
  readonly onClose?: (() => void) | undefined
  readonly className?: string | undefined
}

const CARD_CLASS =
  "flex flex-col gap-4 rounded-xl bg-card p-3.5 in-data-[dark-surface=true]:bg-muted"

const SWITCH_LIST_CARD_CLASS =
  "divide-y divide-border/60 overflow-hidden rounded-xl bg-card in-data-[dark-surface=true]:bg-muted"

const SUBSECTION_HEADER_CLASS =
  "flex items-center gap-1.5 px-1 text-xs font-medium text-muted-foreground"

/** Segmented track sitting on a setting card; keeps the active pill distinct on light and dark surfaces. */
const CARD_SEGMENTED_CLASS = "bg-muted in-data-[dark-surface=true]:bg-background"

const SETTINGS_SECTIONS: readonly {
  readonly id: SettingsSection
  readonly icon: typeof ALargeSmall
  readonly labelKey: LocalTranslationKey
}[] = [
  {
    id: "typography",
    icon: ALargeSmall,
    labelKey: "local.reader.settings.group.typography",
  },
  {
    id: "layout",
    icon: LayoutGrid,
    labelKey: "local.reader.settings.group.layout",
  },
  {
    id: "appearance",
    icon: Palette,
    labelKey: "local.reader.settings.group.appearance",
  },
  {
    id: "behavior",
    icon: Pointer,
    labelKey: "local.reader.settings.group.behavior",
  },
]

const FONT_WEIGHT_KEYS = ["auto", "300", "400", "500", "600", "700"] as const
type FontWeightKey = (typeof FONT_WEIGHT_KEYS)[number]

const COLUMN_COUNT_KEYS = ["auto", "1", "2"] as const
type ColumnCountKey = (typeof COLUMN_COUNT_KEYS)[number]

const TEXT_ALIGNS = [
  "auto",
  "start",
  "justify",
] as const satisfies readonly ReaderTextAlign[]

const FLOW_MODES = [
  "paginated",
  "scrolled",
] as const satisfies readonly ReaderFlowMode[]

function isSettingsSection(value: string): value is SettingsSection {
  return (
    value === "typography" ||
    value === "layout" ||
    value === "appearance" ||
    value === "behavior"
  )
}

const FONT_SECTION_FIELDS: readonly (keyof ReaderProfile["typography"])[] = [
  "font",
  "fontSizePx",
  "fontWeight",
]

const LAYOUT_TYPOGRAPHY_FIELDS: readonly (keyof ReaderProfile["typography"])[] = [
  "lineHeight",
  "letterSpacingEm",
  "wordSpacingEm",
  "textAlign",
  "hyphenation",
  "overridePublisherStyles",
]

function hasSectionOverride(
  bookPatch: ReaderProfilePatch | undefined,
  section: SettingsSection
): boolean {
  if (!bookPatch) return false
  switch (section) {
    case "typography": {
      const typoPatch = bookPatch.typography
      return (
        typoPatch !== undefined &&
        FONT_SECTION_FIELDS.some((key) => typoPatch[key] !== undefined)
      )
    }
    case "layout": {
      const layoutPatch = bookPatch.layout
      const typoPatch = bookPatch.typography
      const hasLayout =
        layoutPatch !== undefined &&
        Object.values(layoutPatch).some((val) => val !== undefined)
      const hasTypesetting =
        typoPatch !== undefined &&
        LAYOUT_TYPOGRAPHY_FIELDS.some((key) => typoPatch[key] !== undefined)
      return hasLayout || hasTypesetting
    }
    case "appearance":
      return bookPatch.appearance?.surface !== undefined
    case "behavior": {
      const behaviorPatch = bookPatch.behavior
      return (
        behaviorPatch !== undefined &&
        Object.values(behaviorPatch).some((val) => val !== undefined)
      )
    }
  }
}

function toFontWeightKey(weight: number | "auto"): FontWeightKey | null {
  const key = String(weight)
  return FONT_WEIGHT_KEYS.find((candidate) => candidate === key) ?? null
}

function fromFontWeightKey(key: FontWeightKey): number | "auto" {
  return key === "auto" ? "auto" : Number(key)
}

function toColumnCountKey(count: ReaderColumnCount): ColumnCountKey {
  return count === "auto" ? "auto" : count === 1 ? "1" : "2"
}

function fromColumnCountKey(key: ColumnCountKey): ReaderColumnCount {
  return key === "auto" ? "auto" : key === "1" ? 1 : 2
}

function getFontChoiceLabel(
  choice: ReaderFontChoice,
  customFonts: readonly CustomFontMeta[],
  t: (key: LocalTranslationKey) => string
): string {
  switch (choice.kind) {
    case "publisher":
      return t("local.reader.settings.font.publisher")
    case "preset":
      return t(`local.reader.settings.font.preset_${choice.preset}`)
    case "system":
      return choice.family
    case "custom":
      return (
        customFonts.find((f) => f.fontId === choice.fontId)?.familyName ??
        t("local.reader.settings.font.publisher")
      )
  }
}

export function ReaderSettingsPanel({
  bookHash,
  capabilities,
  isMobile = false,
  surfaceCssVars,
  isDarkSurface,
  renderTitle,
  onClose,
  className,
}: ReaderSettingsPanelProps) {
  const { t } = useTranslation()
  const runtime = useOptionalAppRuntime()
  const appTheme = runtime?.bootstrap?.theme ?? DEFAULT_APP_THEME

  const idPrefix = useId()
  const [activeSection, setActiveSection] =
    useState<SettingsSection>("typography")
  const [scopeOverride, setScopeOverride] = useState<{
    readonly bookHash: string
    readonly scope: SettingsScope
  } | null>(null)
  const [fontModalOpen, setFontModalOpen] = useState(false)

  const { snapshot, bookPatch, effectiveProfile } = useEffectiveReaderProfile(
    bookHash,
    isMobile
  )
  const { systemFonts } = useSystemFonts(
    fontModalOpen && snapshot.canEnumerateSystemFonts
  )

  const hasOverrides = hasBookOverrides(bookPatch)
  const overrideCount = countBookOverrides(bookPatch)
  const scope: SettingsScope =
    scopeOverride?.bookHash === bookHash
      ? scopeOverride.scope
      : hasOverrides
        ? "book"
        : "global"

  const displayedProfile = scope === "global" ? snapshot.global : effectiveProfile
  const isScrolledFlow =
    capabilities.supportsFlowSwitch && displayedProfile.behavior.flow === "scrolled"
  const reflowDisabled = !capabilities.supportsReflowTypography

  const activeSectionMeta =
    SETTINGS_SECTIONS.find((section) => section.id === activeSection) ??
    SETTINGS_SECTIONS[0]!
  const activeSectionLabel = t(activeSectionMeta.labelKey)

  const fontWeightOptions: readonly ToggleGroupOption<FontWeightKey>[] =
    FONT_WEIGHT_KEYS.map((key) => ({
      value: key,
      label: key === "auto" ? t("local.reader.settings.font_weight_auto") : key,
    }))
  const textAlignOptions: readonly ToggleGroupOption<ReaderTextAlign>[] =
    TEXT_ALIGNS.map((align) => ({
      value: align,
      label: t(`local.reader.settings.text_align_${align}`),
    }))
  const columnCountOptions: readonly ToggleGroupOption<ColumnCountKey>[] =
    COLUMN_COUNT_KEYS.map((key) => ({
      value: key,
      label: t(`local.reader.settings.column_${key}`),
    }))
  const flowOptions: readonly ToggleGroupOption<ReaderFlowMode>[] =
    FLOW_MODES.map((flow) => ({
      value: flow,
      label: t(`local.reader.settings.flow_${flow}`),
    }))

  const portalSurfaceStyle: CSSProperties | undefined = surfaceCssVars
    ? {
        ...(surfaceCssVars as CSSProperties),
        colorScheme: isDarkSurface ? "dark" : "light",
      }
    : undefined
  const portalDarkSurface =
    isDarkSurface === undefined ? undefined : isDarkSurface ? "true" : "false"

  const updateField = <
    G extends keyof ReaderProfile,
    K extends keyof ReaderProfile[G],
  >(
    group: G,
    key: K,
    value: ReaderProfile[G][K]
  ) => {
    if (scope === "global") {
      updateGlobalReaderField(group, key, value)
    } else {
      setBookReaderOverrideField(bookHash, group, key, value)
    }
  }

  const renderOverrideDot = <G extends keyof ReaderProfile>(
    group: G,
    key: keyof ReaderProfile[G]
  ) => (
    <span
      data-testid={`override-dot-${String(group)}-${String(key)}`}
      className="inline-block size-1.5 shrink-0 rounded-full bg-primary"
      aria-hidden="true"
    />
  )

  const renderFieldHeader = <G extends keyof ReaderProfile>(
    group: G,
    key: keyof ReaderProfile[G],
    label: string,
    valueText?: string,
    htmlFor?: string
  ) => {
    const overridden =
      scope === "book" && isFieldOverridden(bookPatch, group, key)
    return (
      <div className="flex items-center justify-between gap-2 text-xs">
        <span className="flex items-center gap-1.5 font-medium">
          {htmlFor ? (
            <Label htmlFor={htmlFor} className="text-xs">
              {label}
            </Label>
          ) : (
            <span>{label}</span>
          )}
          {overridden && renderOverrideDot(group, key)}
        </span>
        {valueText && (
          <span className="tabular-nums text-muted-foreground">{valueText}</span>
        )}
      </div>
    )
  }

  const renderSwitchRow = <G extends keyof ReaderProfile>({
    group,
    keyName,
    id,
    label,
    checked,
    disabled = false,
    onCheckedChange,
  }: {
    group: G
    keyName: keyof ReaderProfile[G]
    id: string
    label: string
    checked: boolean
    disabled?: boolean
    onCheckedChange: (checked: boolean) => void
  }) => {
    const overridden =
      scope === "book" && isFieldOverridden(bookPatch, group, keyName)
    return (
      <div
        className={cn(
          "flex min-h-11 items-center justify-between gap-3 px-3.5 py-2.5",
          disabled && "opacity-50"
        )}
      >
        <Label
          htmlFor={id}
          className={cn(
            "min-w-0 flex-1 text-xs",
            disabled ? "cursor-not-allowed" : "cursor-pointer"
          )}
        >
          <span className="truncate">{label}</span>
          {overridden && renderOverrideDot(group, keyName)}
        </Label>
        <Switch
          id={id}
          aria-label={label}
          checked={checked}
          disabled={disabled}
          onCheckedChange={onCheckedChange}
        />
      </div>
    )
  }

  const fixedLayoutNotice = reflowDisabled ? (
    <p className="rounded-xl bg-card px-3 py-2.5 text-2xs text-muted-foreground in-data-[dark-surface=true]:bg-muted">
      {t("local.reader.settings.fixed_layout_notice")}
    </p>
  ) : null

  return (
    <div
      data-dark-surface={portalDarkSurface}
      className={cn(
        "flex flex-col overflow-hidden bg-sidebar text-xs text-sidebar-foreground",
        className
      )}
    >
      <Tabs
        value={activeSection}
        onValueChange={(next) => {
          if (typeof next === "string" && isSettingsSection(next)) {
            setActiveSection(next)
          }
        }}
        className="flex min-h-0 flex-1 flex-col overflow-hidden"
      >
        <div className="shrink-0 border-b border-sidebar-border/80">
          <div
            className={cn(
              "grid grid-cols-[2rem_1fr_2rem] items-center gap-2 px-3.5 pb-1.5",
              isMobile ? "pt-1.5" : "pt-2.5"
            )}
          >
            {onClose ? (
              <Button
                type="button"
                variant="chrome"
                size="icon-sm"
                onClick={onClose}
                aria-label={t("local.common.close")}
                className="rounded-lg"
              >
                <ChevronLeft className="size-4" aria-hidden="true" />
              </Button>
            ) : (
              <span aria-hidden="true" />
            )}

            <div className="flex min-w-0 flex-col items-center text-center">
              {renderTitle ? (
                renderTitle(activeSectionLabel)
              ) : (
                <h2 className="max-w-full truncate text-sm font-semibold">
                  {activeSectionLabel}
                </h2>
              )}
              {scope === "book" && (
                <span
                  data-testid="settings-scope-indicator"
                  className="max-w-full truncate text-2xs font-medium text-accent-foreground"
                >
                  {overrideCount > 0
                    ? `${t("local.reader.settings.scope.book")} · ${overrideCount}`
                    : t("local.reader.settings.scope.book")}
                </span>
              )}
            </div>

            <DropdownMenu>
              <DropdownMenuTrigger
                render={
                  <Button
                    type="button"
                    variant="chrome"
                    size="icon-sm"
                    aria-label={t("local.reader.settings.more_actions")}
                    className="rounded-lg bg-foreground/[0.06] hover:bg-foreground/10"
                  />
                }
              >
                <MoreHorizontal className="size-4" aria-hidden="true" />
              </DropdownMenuTrigger>
              <DropdownMenuContent
                align="end"
                sideOffset={6}
                style={portalSurfaceStyle}
                data-dark-surface={portalDarkSurface}
                className="min-w-44"
              >
                <DropdownMenuRadioGroup
                  value={scope}
                  onValueChange={(next) =>
                    setScopeOverride({
                      bookHash,
                      scope: next === "book" ? "book" : "global",
                    })
                  }
                >
                  <DropdownMenuRadioItem value="global" closeOnClick>
                    {t("local.reader.settings.scope.global")}
                  </DropdownMenuRadioItem>
                  <DropdownMenuRadioItem value="book" closeOnClick>
                    <span className="flex items-center gap-1.5">
                      <span>{t("local.reader.settings.scope.book")}</span>
                      {overrideCount > 0 && (
                        <Badge size="sm">{overrideCount}</Badge>
                      )}
                    </span>
                  </DropdownMenuRadioItem>
                </DropdownMenuRadioGroup>
                <DropdownMenuSeparator />
                <DropdownMenuItem
                  variant="destructive"
                  disabled={scope === "book" && overrideCount === 0}
                  onClick={() => {
                    if (scope === "global") {
                      void resetGlobalReaderSettings(isMobile).catch(() => {})
                    } else {
                      setScopeOverride(null)
                      void resetBookReaderOverrides(bookHash).catch(() => {})
                    }
                  }}
                >
                  <RotateCcw aria-hidden="true" />
                  {scope === "global"
                    ? t("local.reader.settings.reset_global")
                    : t("local.reader.settings.reset_book")}
                </DropdownMenuItem>
              </DropdownMenuContent>
            </DropdownMenu>
          </div>

          <TabsList
            aria-label={t("local.reader.settings.title")}
            className="flex items-center justify-center gap-2 bg-transparent px-3.5 pt-0.5 pb-2.5"
          >
            {SETTINGS_SECTIONS.map(({ id, icon: Icon, labelKey }) => {
              const label = t(labelKey)
              const sectionHasOverride =
                scope === "book" && hasSectionOverride(bookPatch, id)
              return (
                <TabsTrigger
                  key={id}
                  value={id}
                  aria-label={label}
                  title={label}
                  className="relative h-9 flex-none rounded-xl px-3 text-muted-foreground hover:bg-foreground/5 hover:text-foreground data-active:bg-foreground/10 data-active:text-foreground in-data-[dark-surface=true]:data-active:bg-accent pointer-coarse:h-10 pointer-coarse:px-3.5"
                >
                  <Icon className="size-[1.125rem]" aria-hidden="true" />
                  {sectionHasOverride && (
                    <span
                      data-testid={`section-override-dot-${id}`}
                      className="absolute top-1.5 right-1.5 size-1.5 rounded-full bg-primary"
                      aria-hidden="true"
                    />
                  )}
                </TabsTrigger>
              )
            })}
          </TabsList>
        </div>

        <TabsContent
          value="typography"
          className="min-h-0 flex-1 overflow-y-auto px-3.5 py-3.5 outline-none"
        >
          <div className="flex flex-col gap-4">
            {fixedLayoutNotice}

            <div className={CARD_CLASS}>
              <Button
                type="button"
                variant="soft"
                disabled={reflowDisabled}
                onClick={() => setFontModalOpen(true)}
                className="h-auto min-h-9 w-full justify-between gap-2 rounded-lg bg-muted/70 px-3 py-2 text-xs font-normal hover:bg-muted in-data-[dark-surface=true]:bg-background/70 in-data-[dark-surface=true]:hover:bg-background"
              >
                <span className="flex shrink-0 items-center gap-1.5 font-medium">
                  <span>{t("local.reader.settings.font.label")}</span>
                  {scope === "book" &&
                    isFieldOverridden(bookPatch, "typography", "font") &&
                    renderOverrideDot("typography", "font")}
                </span>
                <span className="flex min-w-0 items-center gap-1 text-muted-foreground">
                  <span className="truncate">
                    {getFontChoiceLabel(
                      displayedProfile.typography.font,
                      snapshot.customFonts,
                      t
                    )}
                  </span>
                  <ChevronRight
                    className="size-3.5 shrink-0"
                    aria-hidden="true"
                  />
                </span>
              </Button>

              <div className="flex flex-col gap-1.5">
                {renderFieldHeader(
                  "typography",
                  "fontSizePx",
                  t("local.reader.settings.font_size"),
                  `${displayedProfile.typography.fontSizePx}px`,
                  `${idPrefix}-font-size`
                )}
                <Slider
                  id={`${idPrefix}-font-size`}
                  aria-label={t("local.reader.settings.font_size")}
                  min={READER_SETTING_BOUNDS.fontSizePx.min}
                  max={READER_SETTING_BOUNDS.fontSizePx.max}
                  step={READER_SETTING_BOUNDS.fontSizePx.step}
                  disabled={reflowDisabled}
                  value={displayedProfile.typography.fontSizePx}
                  onChange={(e) =>
                    updateField(
                      "typography",
                      "fontSizePx",
                      Number(e.target.value)
                    )
                  }
                />
              </div>

              <div className="flex flex-col gap-1.5">
                {renderFieldHeader(
                  "typography",
                  "fontWeight",
                  t("local.reader.settings.font_weight"),
                  displayedProfile.typography.fontWeight === "auto"
                    ? t("local.reader.settings.font_weight_auto")
                    : String(displayedProfile.typography.fontWeight)
                )}
                <ToggleGroup
                  aria-label={t("local.reader.settings.font_weight")}
                  value={toFontWeightKey(displayedProfile.typography.fontWeight)}
                  onValueChange={(key) =>
                    updateField("typography", "fontWeight", fromFontWeightKey(key))
                  }
                  options={fontWeightOptions}
                  disabled={reflowDisabled}
                  className={CARD_SEGMENTED_CLASS}
                  itemClassName="px-1"
                />
              </div>
            </div>
          </div>
        </TabsContent>

        <TabsContent
          value="layout"
          className="min-h-0 flex-1 overflow-y-auto px-3.5 py-3.5 outline-none"
        >
          <div className="flex flex-col gap-4">
            {fixedLayoutNotice}

            <section className="flex flex-col gap-2">
              <span className={SUBSECTION_HEADER_CLASS}>
                {t("local.reader.settings.subgroup.paragraph")}
              </span>
              <div className={CARD_CLASS}>
                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "layout",
                    "paragraphSpacingEm",
                    t("local.reader.settings.paragraph_spacing"),
                    `${displayedProfile.layout.paragraphSpacingEm.toFixed(2)}em`,
                    `${idPrefix}-paragraph-spacing`
                  )}
                  <Slider
                    id={`${idPrefix}-paragraph-spacing`}
                    aria-label={t("local.reader.settings.paragraph_spacing")}
                    min={READER_SETTING_BOUNDS.paragraphSpacingEm.min}
                    max={READER_SETTING_BOUNDS.paragraphSpacingEm.max}
                    step={READER_SETTING_BOUNDS.paragraphSpacingEm.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.layout.paragraphSpacingEm}
                    onChange={(e) =>
                      updateField(
                        "layout",
                        "paragraphSpacingEm",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "layout",
                    "paragraphIndentEm",
                    t("local.reader.settings.paragraph_indent"),
                    displayedProfile.layout.paragraphIndentEm === "auto"
                      ? t("local.reader.settings.paragraph_indent_auto")
                      : `${displayedProfile.layout.paragraphIndentEm.toFixed(1)}em`,
                    `${idPrefix}-paragraph-indent`
                  )}
                  <Slider
                    id={`${idPrefix}-paragraph-indent`}
                    aria-label={t("local.reader.settings.paragraph_indent")}
                    min={READER_SETTING_BOUNDS.paragraphIndentEm.min}
                    max={READER_SETTING_BOUNDS.paragraphIndentEm.max}
                    step={READER_SETTING_BOUNDS.paragraphIndentEm.step}
                    disabled={reflowDisabled}
                    value={
                      displayedProfile.layout.paragraphIndentEm === "auto"
                        ? 0
                        : displayedProfile.layout.paragraphIndentEm
                    }
                    onChange={(e) => {
                      const value = Number(e.target.value)
                      updateField(
                        "layout",
                        "paragraphIndentEm",
                        value <= 0 ? "auto" : value
                      )
                    }}
                  />
                </div>
              </div>
            </section>

            <section className="flex flex-col gap-2">
              <span className={SUBSECTION_HEADER_CLASS}>
                {t("local.reader.settings.subgroup.spacing")}
              </span>
              <div className={CARD_CLASS}>
                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "typography",
                    "lineHeight",
                    t("local.reader.settings.line_height"),
                    displayedProfile.typography.lineHeight.toFixed(2),
                    `${idPrefix}-line-height`
                  )}
                  <Slider
                    id={`${idPrefix}-line-height`}
                    aria-label={t("local.reader.settings.line_height")}
                    min={READER_SETTING_BOUNDS.lineHeight.min}
                    max={READER_SETTING_BOUNDS.lineHeight.max}
                    step={READER_SETTING_BOUNDS.lineHeight.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.typography.lineHeight}
                    onChange={(e) =>
                      updateField(
                        "typography",
                        "lineHeight",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "typography",
                    "letterSpacingEm",
                    t("local.reader.settings.letter_spacing"),
                    `${displayedProfile.typography.letterSpacingEm.toFixed(2)}em`,
                    `${idPrefix}-letter-spacing`
                  )}
                  <Slider
                    id={`${idPrefix}-letter-spacing`}
                    aria-label={t("local.reader.settings.letter_spacing")}
                    min={READER_SETTING_BOUNDS.letterSpacingEm.min}
                    max={READER_SETTING_BOUNDS.letterSpacingEm.max}
                    step={READER_SETTING_BOUNDS.letterSpacingEm.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.typography.letterSpacingEm}
                    onChange={(e) =>
                      updateField(
                        "typography",
                        "letterSpacingEm",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "typography",
                    "wordSpacingEm",
                    t("local.reader.settings.word_spacing"),
                    `${displayedProfile.typography.wordSpacingEm.toFixed(2)}em`,
                    `${idPrefix}-word-spacing`
                  )}
                  <Slider
                    id={`${idPrefix}-word-spacing`}
                    aria-label={t("local.reader.settings.word_spacing")}
                    min={READER_SETTING_BOUNDS.wordSpacingEm.min}
                    max={READER_SETTING_BOUNDS.wordSpacingEm.max}
                    step={READER_SETTING_BOUNDS.wordSpacingEm.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.typography.wordSpacingEm}
                    onChange={(e) =>
                      updateField(
                        "typography",
                        "wordSpacingEm",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "typography",
                    "textAlign",
                    t("local.reader.settings.text_align")
                  )}
                  <ToggleGroup
                    aria-label={t("local.reader.settings.text_align")}
                    value={displayedProfile.typography.textAlign}
                    onValueChange={(align) =>
                      updateField("typography", "textAlign", align)
                    }
                    options={textAlignOptions}
                    disabled={reflowDisabled}
                    className={CARD_SEGMENTED_CLASS}
                  />
                </div>
              </div>
            </section>

            <section className="flex flex-col gap-2">
              <span className={SUBSECTION_HEADER_CLASS}>
                {t("local.reader.settings.subgroup.margins")}
              </span>
              <div className={CARD_CLASS}>
                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "layout",
                    "pageMarginInlinePx",
                    t("local.reader.settings.margin_inline"),
                    `${displayedProfile.layout.pageMarginInlinePx}px`,
                    `${idPrefix}-margin-inline`
                  )}
                  <Slider
                    id={`${idPrefix}-margin-inline`}
                    aria-label={t("local.reader.settings.margin_inline")}
                    min={READER_SETTING_BOUNDS.pageMarginInlinePx.min}
                    max={READER_SETTING_BOUNDS.pageMarginInlinePx.max}
                    step={READER_SETTING_BOUNDS.pageMarginInlinePx.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.layout.pageMarginInlinePx}
                    onChange={(e) =>
                      updateField(
                        "layout",
                        "pageMarginInlinePx",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "layout",
                    "pageMarginBlockPx",
                    t("local.reader.settings.margin_block"),
                    `${displayedProfile.layout.pageMarginBlockPx}px`,
                    `${idPrefix}-margin-block`
                  )}
                  <Slider
                    id={`${idPrefix}-margin-block`}
                    aria-label={t("local.reader.settings.margin_block")}
                    min={READER_SETTING_BOUNDS.pageMarginBlockPx.min}
                    max={READER_SETTING_BOUNDS.pageMarginBlockPx.max}
                    step={READER_SETTING_BOUNDS.pageMarginBlockPx.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.layout.pageMarginBlockPx}
                    onChange={(e) =>
                      updateField(
                        "layout",
                        "pageMarginBlockPx",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>

                <div className="flex flex-col gap-1.5">
                  {renderFieldHeader(
                    "layout",
                    "maxInlineSizePx",
                    t("local.reader.settings.max_inline_size"),
                    `${displayedProfile.layout.maxInlineSizePx}px`,
                    `${idPrefix}-max-inline-size`
                  )}
                  <Slider
                    id={`${idPrefix}-max-inline-size`}
                    aria-label={t("local.reader.settings.max_inline_size")}
                    min={READER_SETTING_BOUNDS.maxInlineSizePx.min}
                    max={READER_SETTING_BOUNDS.maxInlineSizePx.max}
                    step={READER_SETTING_BOUNDS.maxInlineSizePx.step}
                    disabled={reflowDisabled}
                    value={displayedProfile.layout.maxInlineSizePx}
                    onChange={(e) =>
                      updateField(
                        "layout",
                        "maxInlineSizePx",
                        Number(e.target.value)
                      )
                    }
                  />
                </div>
              </div>
            </section>

            {!isMobile && (
              <section className="flex flex-col gap-2">
                <span className={SUBSECTION_HEADER_CLASS}>
                  {t("local.reader.settings.subgroup.columns")}
                </span>
                <div className={CARD_CLASS}>
                  <div className="flex flex-col gap-1.5">
                    {renderFieldHeader(
                      "layout",
                      "columnCount",
                      t("local.reader.settings.column_count")
                    )}
                    <ToggleGroup
                      aria-label={t("local.reader.settings.column_count")}
                      value={toColumnCountKey(displayedProfile.layout.columnCount)}
                      onValueChange={(key) =>
                        updateField("layout", "columnCount", fromColumnCountKey(key))
                      }
                      options={columnCountOptions}
                      disabled={!capabilities.supportsColumnSwitch || isScrolledFlow}
                      className={CARD_SEGMENTED_CLASS}
                    />
                  </div>

                  <div className="flex flex-col gap-1.5">
                    {renderFieldHeader(
                      "layout",
                      "columnGapPercent",
                      t("local.reader.settings.column_gap"),
                      `${displayedProfile.layout.columnGapPercent}%`,
                      `${idPrefix}-column-gap`
                    )}
                    <Slider
                      id={`${idPrefix}-column-gap`}
                      aria-label={t("local.reader.settings.column_gap")}
                      min={READER_SETTING_BOUNDS.columnGapPercent.min}
                      max={READER_SETTING_BOUNDS.columnGapPercent.max}
                      step={READER_SETTING_BOUNDS.columnGapPercent.step}
                      disabled={
                        !capabilities.supportsColumnSwitch || isScrolledFlow
                      }
                      value={displayedProfile.layout.columnGapPercent}
                      onChange={(e) =>
                        updateField(
                          "layout",
                          "columnGapPercent",
                          Number(e.target.value)
                        )
                      }
                    />
                  </div>
                </div>
              </section>
            )}

            <section className="flex flex-col gap-2">
              <span className={SUBSECTION_HEADER_CLASS}>
                {t("local.reader.settings.subgroup.typography_options")}
              </span>
              <div className={SWITCH_LIST_CARD_CLASS}>
                {renderSwitchRow({
                  group: "typography",
                  keyName: "hyphenation",
                  id: `${idPrefix}-hyphenation`,
                  label: t("local.reader.settings.hyphenation"),
                  disabled: reflowDisabled,
                  checked: displayedProfile.typography.hyphenation === "auto",
                  onCheckedChange: (checked) =>
                    updateField(
                      "typography",
                      "hyphenation",
                      checked ? "auto" : "none"
                    ),
                })}
                {renderSwitchRow({
                  group: "typography",
                  keyName: "overridePublisherStyles",
                  id: `${idPrefix}-override-publisher`,
                  label: t("local.reader.settings.override_publisher"),
                  disabled: !capabilities.supportsPublisherStyleOverride,
                  checked: displayedProfile.typography.overridePublisherStyles,
                  onCheckedChange: (checked) =>
                    updateField("typography", "overridePublisherStyles", checked),
                })}
              </div>
            </section>
          </div>
        </TabsContent>

        <TabsContent
          value="appearance"
          className="min-h-0 flex-1 overflow-y-auto px-3.5 py-3.5 outline-none"
        >
          <div className="flex flex-col gap-4">
            <div className={cn(CARD_CLASS, "p-3")}>
              {scope === "book" &&
                isFieldOverridden(bookPatch, "appearance", "surface") &&
                renderFieldHeader(
                  "appearance",
                  "surface",
                  t("local.reader.settings.group.appearance")
                )}
              <SurfacePresetPicker
                value={displayedProfile.appearance.surface}
                appTheme={appTheme}
                onChange={(surface) =>
                  updateField("appearance", "surface", surface)
                }
              />
            </div>
          </div>
        </TabsContent>

        <TabsContent
          value="behavior"
          className="min-h-0 flex-1 overflow-y-auto px-3.5 py-3.5 outline-none"
        >
          <div className="flex flex-col gap-4">
            {fixedLayoutNotice}

            <div className={CARD_CLASS}>
              <div className="flex flex-col gap-1.5">
                {renderFieldHeader(
                  "behavior",
                  "flow",
                  t("local.reader.settings.flow")
                )}
                <ToggleGroup
                  aria-label={t("local.reader.settings.flow")}
                  value={displayedProfile.behavior.flow}
                  onValueChange={(flow) => updateField("behavior", "flow", flow)}
                  options={flowOptions}
                  disabled={!capabilities.supportsFlowSwitch}
                  className={CARD_SEGMENTED_CLASS}
                />
              </div>
            </div>

            <section className="flex flex-col gap-2">
              <span className={SUBSECTION_HEADER_CLASS}>
                {t("local.reader.settings.subgroup.interaction")}
              </span>
              <div className={SWITCH_LIST_CARD_CLASS}>
                {renderSwitchRow({
                  group: "behavior",
                  keyName: "animatedPageTurn",
                  id: `${idPrefix}-animated-page-turn`,
                  label: t("local.reader.settings.animated_page_turn"),
                  disabled: isScrolledFlow || !capabilities.supportsFlowSwitch,
                  checked: displayedProfile.behavior.animatedPageTurn,
                  onCheckedChange: (checked) =>
                    updateField("behavior", "animatedPageTurn", checked),
                })}
                {renderSwitchRow({
                  group: "behavior",
                  keyName: "seamlessScroll",
                  id: `${idPrefix}-seamless-scroll`,
                  label: t("local.reader.settings.seamless_scroll"),
                  disabled: !isScrolledFlow || !capabilities.supportsFlowSwitch,
                  checked: displayedProfile.behavior.seamlessScroll,
                  onCheckedChange: (checked) =>
                    updateField("behavior", "seamlessScroll", checked),
                })}
                {renderSwitchRow({
                  group: "behavior",
                  keyName: "tapZonesEnabled",
                  id: `${idPrefix}-tap-zones`,
                  label: t("local.reader.settings.tap_zones"),
                  checked: displayedProfile.behavior.tapZonesEnabled,
                  onCheckedChange: (checked) =>
                    updateField("behavior", "tapZonesEnabled", checked),
                })}
                {renderSwitchRow({
                  group: "behavior",
                  keyName: "showPageNumber",
                  id: `${idPrefix}-show-page-number`,
                  label: t("local.reader.settings.show_page_number"),
                  checked: displayedProfile.behavior.showPageNumber,
                  onCheckedChange: (checked) =>
                    updateField("behavior", "showPageNumber", checked),
                })}
              </div>
            </section>
          </div>
        </TabsContent>
      </Tabs>

      <FontPickerModal
        open={fontModalOpen}
        onOpenChange={setFontModalOpen}
        value={displayedProfile.typography.font}
        customFonts={snapshot.customFonts}
        systemFonts={systemFonts}
        canEnumerateSystemFonts={snapshot.canEnumerateSystemFonts}
        surfaceCssVars={surfaceCssVars}
        isDarkSurface={isDarkSurface}
        onSelect={(choice) => updateField("typography", "font", choice)}
        onImportCustomFont={() => {
          void pickAndImportCustomFont().catch(() => {})
        }}
        onDeleteCustomFont={(fontId) => {
          void deleteCustomFont(fontId).catch(() => {})
        }}
      />
    </div>
  )
}
