import { useId, useState, type CSSProperties, type ReactNode } from "react"
import { ChevronRight, MoreHorizontal, RotateCcw } from "lucide-react"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@shiro/ui-shared/components/ui/dropdown-menu"
import { Label } from "@shiro/ui-shared/components/ui/label"
import { Slider } from "@shiro/ui-shared/components/ui/slider"
import { Switch } from "@shiro/ui-shared/components/ui/switch"
import { Tabs, TabsList, TabsTrigger } from "@shiro/ui-shared/components/ui/tabs"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { DEFAULT_APP_THEME } from "@shiro/ui-shared/lib/theme"
import { cn } from "cn"
import type { EngineCapabilities } from "../../contracts/engine"
import type {
  CustomFontMeta,
  ReaderColumnCount,
  ReaderFlowMode,
  ReaderFontChoice,
  ReaderProfile,
  ReaderTextAlign,
} from "../../contracts/settings"
import {
  countBookOverrides,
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

export interface ReaderSettingsPanelProps {
  readonly bookHash: string
  readonly capabilities: EngineCapabilities
  readonly isMobile?: boolean | undefined
  readonly surfaceCssVars?: Readonly<Record<string, string>> | undefined
  readonly isDarkSurface?: boolean | undefined
  readonly titleElement?: ReactNode | undefined
  readonly className?: string | undefined
}

const CARD_CLASS = "flex flex-col gap-4 rounded-xl bg-muted p-3.5"

const SWITCH_LIST_CARD_CLASS =
  "divide-y divide-border/60 overflow-hidden rounded-xl bg-muted"

const SECTION_HEADER_CLASS =
  "flex items-center gap-1.5 px-1 text-xs font-semibold text-muted-foreground"

/** Segmented track sitting on a `bg-muted` card; a neutral scrim keeps it visible on any reader surface. */
const CARD_SEGMENTED_CLASS = "bg-foreground/5"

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
  t: (key: Parameters<ReturnType<typeof useTranslation>["t"]>[0]) => string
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
  titleElement,
  className,
}: ReaderSettingsPanelProps) {
  const { t } = useTranslation()
  const runtime = useOptionalAppRuntime()
  const appTheme = runtime?.bootstrap?.theme ?? DEFAULT_APP_THEME

  const idPrefix = useId()
  const [scope, setScope] = useState<SettingsScope>("global")
  const [fontModalOpen, setFontModalOpen] = useState(false)

  const { snapshot, bookPatch, effectiveProfile } = useEffectiveReaderProfile(
    bookHash,
    isMobile
  )
  const { systemFonts } = useSystemFonts(
    fontModalOpen && snapshot.canEnumerateSystemFonts
  )

  const displayedProfile = scope === "global" ? snapshot.global : effectiveProfile
  const isScrolledFlow =
    capabilities.supportsFlowSwitch && displayedProfile.behavior.flow === "scrolled"
  const overrideCount = countBookOverrides(bookPatch)
  const reflowDisabled = !capabilities.supportsReflowTypography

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

  return (
    <div
      data-dark-surface={portalDarkSurface}
      className={cn("flex flex-col overflow-hidden text-xs", className)}
    >
      <div className="flex shrink-0 items-center justify-between gap-2 border-b px-4 py-2.5">
        {titleElement ?? (
          <h2 className="text-base font-semibold">
            {t("local.reader.settings.title")}
          </h2>
        )}
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("local.reader.settings.more_actions")}
              />
            }
          >
            <MoreHorizontal className="size-4" aria-hidden="true" />
          </DropdownMenuTrigger>
          <DropdownMenuContent
            align="end"
            sideOffset={4}
            style={portalSurfaceStyle}
            data-dark-surface={portalDarkSurface}
          >
            <DropdownMenuItem
              variant="destructive"
              disabled={scope === "book" && overrideCount === 0}
              onClick={() => {
                if (scope === "global") {
                  void resetGlobalReaderSettings(isMobile).catch(() => {})
                } else {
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

      <div className="min-h-0 flex-1 overflow-y-auto px-3.5 py-4">
        <div className="flex flex-col gap-6">
          <div className="flex flex-col gap-3">
            <Tabs
              value={scope}
              onValueChange={(next) =>
                setScope(next === "book" ? "book" : "global")
              }
            >
              <TabsList
                aria-label={t("local.reader.settings.title")}
                className="p-1"
              >
                <TabsTrigger value="global">
                  {t("local.reader.settings.scope.global")}
                </TabsTrigger>
                <TabsTrigger value="book">
                  <span>{t("local.reader.settings.scope.book")}</span>
                  {overrideCount > 0 && (
                    <Badge size="sm">{overrideCount}</Badge>
                  )}
                </TabsTrigger>
              </TabsList>
            </Tabs>

            {reflowDisabled && (
              <p className="rounded-xl bg-muted px-3 py-2.5 text-2xs text-muted-foreground">
                {t("local.reader.settings.fixed_layout_notice")}
              </p>
            )}
          </div>

          <section className="flex flex-col gap-2">
            <div className={SECTION_HEADER_CLASS}>
              <span>{t("local.reader.settings.group.appearance")}</span>
              {scope === "book" &&
                isFieldOverridden(bookPatch, "appearance", "surface") &&
                renderOverrideDot("appearance", "surface")}
            </div>
            <div className={cn(CARD_CLASS, "p-3")}>
              <SurfacePresetPicker
                value={displayedProfile.appearance.surface}
                appTheme={appTheme}
                onChange={(surface) =>
                  updateField("appearance", "surface", surface)
                }
              />
            </div>
          </section>

          <section className="flex flex-col gap-2">
            <span className={SECTION_HEADER_CLASS}>
              {t("local.reader.settings.group.typography")}
            </span>

            <div className={CARD_CLASS}>
              <div className="flex flex-col gap-1.5">
                {renderFieldHeader(
                  "typography",
                  "font",
                  t("local.reader.settings.font.label")
                )}
                <Button
                  type="button"
                  variant="soft"
                  size="sm"
                  disabled={reflowDisabled}
                  onClick={() => setFontModalOpen(true)}
                  className="justify-between text-xs"
                >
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
                </Button>
              </div>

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

          <section className="flex flex-col gap-2">
            <span className={SECTION_HEADER_CLASS}>
              {t("local.reader.settings.group.layout")}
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

            {!isMobile && (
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
            )}
          </section>

          <section className="flex flex-col gap-2">
            <span className={SECTION_HEADER_CLASS}>
              {t("local.reader.settings.group.behavior")}
            </span>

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
      </div>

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
