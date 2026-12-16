import type {
  CustomFontFormat as GeneratedCustomFontFormat,
  CustomFontMetaDto,
  ReaderAppearanceSettingsDto_Serialize,
  ReaderBehaviorSettingsDto_Serialize,
  ReaderFlowMode as GeneratedReaderFlowMode,
  ReaderFontChoiceDto,
  ReaderFontPreset as GeneratedReaderFontPreset,
  ReaderHyphenation as GeneratedReaderHyphenation,
  ReaderLayoutSettingsDto_Serialize,
  ReaderProfileDto_Serialize,
  ReaderProfilePatchDto_Serialize,
  ReaderSettingsSnapshotDto_Serialize,
  ReaderSurfacePreset as GeneratedReaderSurfacePreset,
  ReaderTextAlign as GeneratedReaderTextAlign,
  ReaderTypographySettingsDto_Serialize,
  SystemFontFamilyDto,
} from "@shiro/ui-shared/api/bindings"

export type ReaderSurfacePreset = GeneratedReaderSurfacePreset

export interface DetectedDocumentSurface {
  readonly hasPublisherBackground: boolean
  readonly backgroundColorHex: string
  readonly backgroundImage: string | null
  readonly backgroundRepeat: string | null
  readonly backgroundPosition: string | null
  readonly backgroundSize: string | null
  readonly isDark: boolean
  readonly foregroundColorHex: string | null
}

export type ReaderFontPreset = GeneratedReaderFontPreset
export type ReaderFontChoice = ReaderFontChoiceDto
export type ReaderTextAlign = GeneratedReaderTextAlign
export type ReaderHyphenation = GeneratedReaderHyphenation
export type ReaderFlowMode = GeneratedReaderFlowMode
export type ReaderAppearanceSettings = ReaderAppearanceSettingsDto_Serialize
export type ReaderTypographySettings = ReaderTypographySettingsDto_Serialize
export type ReaderLayoutSettings = ReaderLayoutSettingsDto_Serialize
export type ReaderColumnCount = ReaderLayoutSettings["columnCount"]
export type ReaderBehaviorSettings = ReaderBehaviorSettingsDto_Serialize
export type ReaderProfile = ReaderProfileDto_Serialize
export type ReaderProfilePatch = ReaderProfilePatchDto_Serialize
export type CustomFontFormat = GeneratedCustomFontFormat
export type CustomFontMeta = CustomFontMetaDto
export type SystemFontFamily = SystemFontFamilyDto
export type ReaderSettingsSnapshot = ReaderSettingsSnapshotDto_Serialize

export interface ReaderPaginatorAttributes {
  readonly flow: ReaderFlowMode
  readonly margin: string
  readonly gap: string
  readonly maxInlineSize: string
  readonly maxColumnCount: string
  readonly animated: boolean
}

export interface CompiledFontFace {
  readonly family: string
  readonly fontId: string
  readonly url: string
  readonly format: CustomFontFormat
}

export interface CompiledReaderStyle {
  readonly surface: ReaderSurfacePreset
  readonly isDarkSurface: boolean
  readonly surfaceBackgroundHex: string
  readonly viewportCssVars: Readonly<Record<string, string>>
  readonly viewportPaddingInlinePx: number
  readonly paginatorAttributes: ReaderPaginatorAttributes
  readonly showPageNumber: boolean
  readonly seamlessScroll: boolean
  readonly chapterCss: string
  readonly customFontFace: CompiledFontFace | null
  readonly usesFontFaceFallback: boolean
}
