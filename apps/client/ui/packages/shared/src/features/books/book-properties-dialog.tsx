import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react"
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog"
import {
  Calendar,
  ChevronLeft,
  Hash,
  LoaderCircle,
  Pencil,
  Plus,
  X,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { shouldCancelUnderlyingModalDismiss } from "@shiro/ui-shared/components/ui/dialog"
import { Input } from "@shiro/ui-shared/components/ui/input"
import { Label } from "@shiro/ui-shared/components/ui/label"
import { NativeSelect } from "@shiro/ui-shared/components/ui/native-select"
import { Skeleton } from "@shiro/ui-shared/components/ui/skeleton"
import { Textarea } from "@shiro/ui-shared/components/ui/textarea"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { tagNameColor } from "@shiro/ui-shared/features/tags/tag-color-picker"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import {
  formatBookAuthors,
  formatBookLanguage,
  isFullIsoDate,
  matchLanguageOption,
  MAX_BOOK_AUTHORS,
  normalizeAuthorInputs,
} from "@shiro/ui-shared/lib/book-metadata"
import { formatBookTagSearchQuery } from "@shiro/ui-shared/lib/book-search"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { getGroupPath } from "@shiro/ui-shared/lib/group-tree"
import {
  formatBookDateTime,
  formatBookPublishedDate,
  formatByteSize,
} from "@shiro/ui-shared/lib/format"
import { translateTagName, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { LANGUAGE_OPTIONS } from "@shiro/ui-shared/lib/tag-value-patterns"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type Book,
  type BookDetail,
  type BookMetadata,
  type DirtyBookMetadataPatch,
  type GroupTreeNode,
  type Tag,
  type TagTreeNode,
} from "@shiro/ui-shared/lib/types"
import {
  useLibraryRegion,
  type LibraryRegionState,
} from "@shiro/ui-shared/region"
import { cn } from "cn"

type AuthorDraftRow = {
  key: number
  value: string
}

type MetadataFormBaseline = {
  title: string
  subtitle: string
  authors: string[]
  publisher: string
  published_date: string
  language: string
  identifier: string
  description: string
}

type MetadataFormDraft = {
  title: string
  subtitle: string
  authors: AuthorDraftRow[]
  publisher: string
  published_date: string
  language: string
  identifier: string
  description: string
}

function isBookUnavailableError(error: unknown): boolean {
  return (
    error instanceof CommandError &&
    (error.payload.key === "library.book.not_found" ||
      error.payload.key === "library.book.already_archived")
  )
}

function stringArraysEqual(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((item, index) => item === b[index])
}

type MetadataPatchDraft = {
  readonly subtitle: string | null
  readonly authors: readonly string[]
  readonly publisher: string | null
  readonly published_date: string | null
  readonly language: string | null
  readonly description: string | null
  readonly identifier: string | null
}

function normalizeNullableField(
  value: string | null | undefined
): string | null {
  const trimmed = value?.trim() ?? ""
  return trimmed === "" ? null : trimmed
}

function normalizeLanguageField(
  value: string | null | undefined
): string | null {
  const trimmed = value?.trim() ?? ""
  if (trimmed === "") return null
  return matchLanguageOption(trimmed)?.code ?? trimmed
}

function buildDirtyMetadataPatch(
  initial: BookMetadata,
  draft: MetadataPatchDraft
): DirtyBookMetadataPatch {
  const nextSubtitle = normalizeNullableField(draft.subtitle)
  const nextAuthors = normalizeAuthorInputs([...draft.authors])
  const nextPublisher = normalizeNullableField(draft.publisher)
  const nextPublishedDate = normalizeNullableField(draft.published_date)
  const nextLanguage = normalizeLanguageField(draft.language)
  const nextDescription = normalizeNullableField(draft.description)
  const nextIdentifier = normalizeNullableField(draft.identifier)

  return {
    ...(nextSubtitle !== normalizeNullableField(initial.subtitle)
      ? { subtitle: nextSubtitle }
      : {}),
    ...(!stringArraysEqual(nextAuthors, normalizeAuthorInputs(initial.authors))
      ? { authors: nextAuthors }
      : {}),
    ...(nextPublisher !== normalizeNullableField(initial.publisher)
      ? { publisher: nextPublisher }
      : {}),
    ...(nextPublishedDate !== normalizeNullableField(initial.published_date)
      ? { published_date: nextPublishedDate }
      : {}),
    ...(nextLanguage !== normalizeLanguageField(initial.language)
      ? { language: nextLanguage }
      : {}),
    ...(nextDescription !== normalizeNullableField(initial.description)
      ? { description: nextDescription }
      : {}),
    ...(nextIdentifier !== normalizeNullableField(initial.identifier)
      ? { identifier: nextIdentifier }
      : {}),
  }
}

function toBaselineValues(
  title: string,
  metadata: BookMetadata
): MetadataFormBaseline {
  const normalizedLanguage = metadata.language?.trim() ?? ""
  return {
    title: title.trim(),
    subtitle: metadata.subtitle?.trim() ?? "",
    authors: normalizeAuthorInputs(metadata.authors),
    publisher: metadata.publisher?.trim() ?? "",
    published_date: metadata.published_date?.trim() ?? "",
    language:
      normalizedLanguage === ""
        ? ""
        : (matchLanguageOption(normalizedLanguage)?.code ?? normalizedLanguage),
    identifier: metadata.identifier?.trim() ?? "",
    description: metadata.description?.trim() ?? "",
  }
}

function normalizeDraftValues(values: MetadataFormDraft): MetadataFormBaseline {
  return {
    title: values.title.trim(),
    subtitle: values.subtitle.trim(),
    authors: normalizeAuthorInputs(values.authors.map((row) => row.value)),
    publisher: values.publisher.trim(),
    published_date: values.published_date.trim(),
    language: values.language.trim(),
    identifier: values.identifier.trim(),
    description: values.description.trim(),
  }
}

function formsEqual(
  a: MetadataFormBaseline,
  b: MetadataFormBaseline
): boolean {
  return (
    a.title === b.title &&
    a.subtitle === b.subtitle &&
    stringArraysEqual(a.authors, b.authors) &&
    a.publisher === b.publisher &&
    a.published_date === b.published_date &&
    a.language === b.language &&
    a.identifier === b.identifier &&
    a.description === b.description
  )
}

function flattenTagTree(nodes: readonly TagTreeNode[], out: Map<string, Tag>) {
  for (const node of nodes) {
    const { children, ...tag } = node
    out.set(tag.id, tag)
    flattenTagTree(children, out)
  }
}

export function BookPropertiesDialog({
  book,
  open,
  onOpenChange,
  onBookArchived,
  onSearchTag,
  onNavigateGroup,
}: {
  book: Book
  open: boolean
  onOpenChange: (open: boolean) => void
  onBookArchived?: (() => void) | undefined
  onSearchTag?: ((query: string) => void) | undefined
  onNavigateGroup?: ((groupId: string | null) => void) | undefined
}) {
  const { t } = useTranslation()
  const [mode, setMode] = useState<"view" | "edit">("view")
  const [isSaving, setIsSaving] = useState(false)
  const [prevOpen, setPrevOpen] = useState(open)
  if (open !== prevOpen) {
    setPrevOpen(open)
    if (!open) {
      setMode("view")
      setIsSaving(false)
    }
  }

  const detailRegion = useLibraryRegion(
    open && book.id ? { kind: "book_detail", bookId: book.id } : null
  )
  const tagTreeRegion = useLibraryRegion(open ? { kind: "tag_tree" } : null)
  const groupTreeRegion = useLibraryRegion(open ? { kind: "group_tree" } : null)
  const isDetailMissing =
    open && detailRegion.status === "ready" && detailRegion.data === null

  useEffect(() => {
    if (isDetailMissing) {
      onBookArchived?.()
      onOpenChange(false)
    }
  }, [isDetailMissing, onBookArchived, onOpenChange])

  const isMobile = isMobilePlatform()
  const labelTitle =
    mode === "edit"
      ? t("local.book.metadata.edit_title")
      : t("local.book.details.title")

  return (
    <DialogPrimitive.Root
      open={open}
      onOpenChange={(next, eventDetails) => {
        if (shouldCancelUnderlyingModalDismiss(next, eventDetails, true)) return
        if (!next) {
          if (isSaving) {
            eventDetails.cancel()
            return
          }
          if (eventDetails.reason === "escape-key" && mode === "edit") {
            eventDetails.cancel()
            setMode("view")
            return
          }
        }
        onOpenChange(next)
      }}
    >
      <DialogPrimitive.Portal>
        {!isMobile && (
          <DialogPrimitive.Backdrop className="fixed inset-0 z-50 bg-foreground/15 transition-opacity duration-150 data-ending-style:opacity-0 data-starting-style:opacity-0 supports-backdrop-filter:backdrop-blur-xs max-sm:hidden" />
        )}
        <DialogPrimitive.Popup
          data-slot="book-properties-dialog"
          aria-label={labelTitle}
          className={cn(
            "fixed z-50 flex flex-col bg-background text-sm text-foreground outline-none transition-[opacity,translate] duration-200 data-ending-style:opacity-0 data-starting-style:opacity-0",
            isMobile
              ? "inset-0"
              : "max-sm:inset-0 sm:top-1/2 sm:left-1/2 sm:max-h-[min(44rem,calc(100dvh-2rem))] sm:w-full sm:max-w-lg sm:-translate-x-1/2 sm:-translate-y-1/2 sm:overflow-hidden sm:rounded-2xl sm:bg-popover sm:text-popover-foreground sm:shadow-overlay"
          )}
        >
          {open && !isDetailMissing && (
            <BookPropertiesBody
              key={book.id}
              book={book}
              detailRegion={detailRegion}
              tagTreeRegion={tagTreeRegion}
              groupTreeRegion={groupTreeRegion}
              mode={mode}
              isMobile={isMobile}
              onModeChange={setMode}
              onSavingChange={setIsSaving}
              onClose={() => onOpenChange(false)}
              onBookArchived={onBookArchived}
              onSearchTag={onSearchTag}
              onNavigateGroup={onNavigateGroup}
            />
          )}
        </DialogPrimitive.Popup>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  )
}

function BookPropertiesBody({
  book,
  detailRegion,
  tagTreeRegion,
  groupTreeRegion,
  mode,
  isMobile,
  onModeChange,
  onSavingChange,
  onClose,
  onBookArchived,
  onSearchTag,
  onNavigateGroup,
}: {
  book: Book
  detailRegion: LibraryRegionState<BookDetail | null>
  tagTreeRegion: LibraryRegionState<TagTreeNode[]>
  groupTreeRegion: LibraryRegionState<GroupTreeNode[]>
  mode: "view" | "edit"
  isMobile: boolean
  onModeChange: (mode: "view" | "edit") => void
  onSavingChange: (saving: boolean) => void
  onClose: () => void
  onBookArchived?: (() => void) | undefined
  onSearchTag?: ((query: string) => void) | undefined
  onNavigateGroup?: ((groupId: string | null) => void) | undefined
}) {
  const { t, locale } = useTranslation()
  const formIdPrefix = useId()

  const nextAuthorKeyRef = useRef(0)
  const pendingFocusAuthorKeyRef = useRef<number | null>(null)
  const authorInputRefs = useRef(new Map<number, HTMLInputElement>())

  const detail = detailRegion.data ?? null
  const displayTitle = detail?.title ?? book.title
  const groupId = detail ? detail.group_id : book.group_id
  const metadata = detail?.metadata
  const isDetailLoading = detailRegion.status !== "ready"
  const [isSaving, setIsSaving] = useState(false)

  const groupPathLabel = useMemo(() => {
    if (groupId === null) return null
    if (!groupTreeRegion.data) return undefined
    const path = getGroupPath(groupTreeRegion.data, groupId)
    return path.length > 0 ? path.map((item) => item.name).join(" / ") : null
  }, [groupId, groupTreeRegion.data])

  const [draft, setDraft] = useState<MetadataFormDraft>(() => ({
    title: displayTitle,
    subtitle: "",
    authors: [],
    publisher: "",
    published_date: "",
    language: "",
    identifier: "",
    description: "",
  }))
  const [baseline, setBaseline] = useState<MetadataFormBaseline>(() => ({
    title: displayTitle,
    subtitle: "",
    authors: [],
    publisher: "",
    published_date: "",
    language: "",
    identifier: "",
    description: "",
  }))
  const baselineRef = useRef<MetadataFormBaseline>(baseline)
  const initialMetadataRef = useRef<BookMetadata | null>(null)

  const handleUnavailableBook = () => {
    onBookArchived?.()
    onClose()
  }

  const detailTags = detail?.tags
  const resolvedTags = useMemo(() => {
    if (!tagTreeRegion.data || !detailTags) return []
    const tagById = new Map<string, Tag>()
    flattenTagTree(tagTreeRegion.data, tagById)
    return detailTags.flatMap((binding) => {
      const tag = tagById.get(binding.tag_id)
      if (!tag) return []
      const displayName = translateTagName(tag.name, locale)
      const value =
        binding.value !== null && binding.value !== "" ? binding.value : null
      return [
        {
          tag,
          displayName,
          value,
          query: formatBookTagSearchQuery(tag, value, locale),
        },
      ]
    })
  }, [tagTreeRegion.data, detailTags, locale])

  const submitSave = async (submitted: MetadataFormDraft) => {
    if (isSaving) return
    const nextDraft = normalizeDraftValues(submitted)
    if (
      nextDraft.title === "" ||
      nextDraft.title.startsWith(RESERVED_TEMP_NAME_PREFIX)
    ) {
      return
    }
    setIsSaving(true)
    onSavingChange(true)
    try {
      const currentBaseline: MetadataFormBaseline = {
        ...baselineRef.current,
        authors: [...baselineRef.current.authors],
      }

      const commitBaseline = () => {
        const snapshot: MetadataFormBaseline = {
          ...currentBaseline,
          authors: [...currentBaseline.authors],
        }
        baselineRef.current = snapshot
        setBaseline(snapshot)
      }

      if (nextDraft.title !== currentBaseline.title) {
        await library.bookshelf.book.rename(
          book.id,
          nextDraft.title,
          createCommandId()
        )
        currentBaseline.title = nextDraft.title
        commitBaseline()
      }

      const initialMetadata = initialMetadataRef.current ?? metadata
      if (initialMetadata) {
        const dirtyPatch = buildDirtyMetadataPatch(initialMetadata, {
          subtitle: normalizeNullableField(nextDraft.subtitle),
          authors: nextDraft.authors,
          publisher: normalizeNullableField(nextDraft.publisher),
          published_date: normalizeNullableField(nextDraft.published_date),
          language: normalizeLanguageField(nextDraft.language),
          description: normalizeNullableField(nextDraft.description),
          identifier: normalizeNullableField(nextDraft.identifier),
        })
        if (Object.keys(dirtyPatch).length > 0) {
          await library.bookshelf.book.editMetadata(
            book.id,
            dirtyPatch,
            createCommandId()
          )
          initialMetadataRef.current = {
            ...initialMetadata,
            ...(dirtyPatch.subtitle !== undefined
              ? { subtitle: dirtyPatch.subtitle }
              : {}),
            ...(dirtyPatch.authors !== undefined
              ? { authors: [...dirtyPatch.authors] }
              : {}),
            ...(dirtyPatch.publisher !== undefined
              ? { publisher: dirtyPatch.publisher }
              : {}),
            ...(dirtyPatch.published_date !== undefined
              ? { published_date: dirtyPatch.published_date }
              : {}),
            ...(dirtyPatch.language !== undefined
              ? { language: dirtyPatch.language }
              : {}),
            ...(dirtyPatch.description !== undefined
              ? { description: dirtyPatch.description }
              : {}),
            ...(dirtyPatch.identifier !== undefined
              ? { identifier: dirtyPatch.identifier }
              : {}),
          }
        }
      }

      Object.assign(currentBaseline, nextDraft)
      commitBaseline()
      onModeChange("view")
    } catch (error) {
      if (isBookUnavailableError(error)) {
        handleUnavailableBook()
      }
    } finally {
      setIsSaving(false)
      onSavingChange(false)
    }
  }

  const normalizedDraft = normalizeDraftValues(draft)
  const isDirty = !formsEqual(normalizedDraft, baseline)
  const isTitleMissing = normalizedDraft.title === ""
  const isTitleReservedPrefix = normalizedDraft.title.startsWith(
    RESERVED_TEMP_NAME_PREFIX
  )
  const formattedAuthors = metadata
    ? formatBookAuthors(metadata.authors, locale)
    : null
  const unmatchedServerLanguage =
    metadata?.language && !matchLanguageOption(metadata.language)
      ? metadata.language.trim()
      : null

  const enterEditMode = () => {
    if (!metadata || isSaving) return
    const initial = toBaselineValues(displayTitle, metadata)
    const authorRows: AuthorDraftRow[] = initial.authors.map((value) => {
      const key = nextAuthorKeyRef.current
      nextAuthorKeyRef.current += 1
      return { key, value }
    })
    initialMetadataRef.current = metadata
    baselineRef.current = { ...initial, authors: [...initial.authors] }
    setBaseline({ ...initial, authors: [...initial.authors] })
    setDraft({
      title: displayTitle,
      subtitle: metadata.subtitle ?? "",
      authors: authorRows,
      publisher: metadata.publisher ?? "",
      published_date: metadata.published_date ?? "",
      language: initial.language,
      identifier: metadata.identifier ?? "",
      description: metadata.description ?? "",
    })
    onModeChange("edit")
  }

  const exitEditMode = () => {
    if (isSaving) return
    onModeChange("view")
  }

  const headerTitle =
    mode === "edit"
      ? t("local.book.metadata.edit_title")
      : t("local.book.details.title")

  return (
    <>
      <header
        className={cn(
          "flex shrink-0 items-center justify-between gap-2 border-b px-4 py-3",
          isMobile
            ? "pt-[max(0.75rem,env(safe-area-inset-top,0px))]"
            : "max-sm:pt-[max(0.75rem,env(safe-area-inset-top,0px))] sm:px-5 sm:py-3.5"
        )}
      >
        <div className="flex min-w-0 items-center gap-1.5">
          {mode === "edit" ? (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("local.common.back")}
              disabled={isSaving}
              onClick={exitEditMode}
            >
              <ChevronLeft className="size-5" aria-hidden="true" />
            </Button>
          ) : (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t("local.common.back")}
              className={cn(!isMobile && "sm:hidden")}
              onClick={onClose}
            >
              <ChevronLeft className="size-5" aria-hidden="true" />
            </Button>
          )}
          <DialogPrimitive.Title className="truncate font-heading text-base font-semibold">
            {headerTitle}
          </DialogPrimitive.Title>
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {mode === "view" ? (
            <>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                aria-label={t("local.book.metadata.edit")}
                disabled={!metadata || isDetailLoading}
                onClick={enterEditMode}
              >
                <Pencil aria-hidden="true" />
                <span>{t("local.book.metadata.edit")}</span>
              </Button>
              {!isMobile && (
                <DialogPrimitive.Close
                  render={
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-sm"
                      aria-label={t("local.common.close")}
                      className="max-sm:hidden"
                    />
                  }
                >
                  <X aria-hidden="true" />
                </DialogPrimitive.Close>
              )}
            </>
          ) : (
            <Button
              type="button"
              size="sm"
              disabled={
                isSaving || !isDirty || isTitleMissing || isTitleReservedPrefix
              }
              onClick={() => {
                void submitSave(draft)
              }}
            >
              {isSaving && (
                <LoaderCircle className="animate-spin" aria-hidden="true" />
              )}
              {isSaving
                ? t("local.book.metadata.saving")
                : t("local.book.metadata.save")}
            </Button>
          )}
        </div>
      </header>

      <div
        className={cn(
          "min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-4 sm:px-5",
          isMobile
            ? "pb-[max(1.25rem,env(safe-area-inset-bottom,0px))]"
            : "max-sm:pb-[max(1.25rem,env(safe-area-inset-bottom,0px))] sm:pb-5"
        )}
      >
        {mode === "view" ? (
          <div className="flex flex-col gap-5">
            <div className="flex items-start gap-4">
              <BookCover
                bookId={book.id}
                className="aspect-[5/7] w-24 shrink-0 rounded-xl sm:w-28"
              />
              <div className="flex min-w-0 flex-1 flex-col gap-1 pt-1">
                <p className="text-base leading-snug font-semibold wrap-break-word text-foreground">
                  {displayTitle}
                </p>
                {metadata?.subtitle && (
                  <p className="text-sm leading-snug wrap-break-word text-foreground/85">
                    {metadata.subtitle}
                  </p>
                )}
                {formattedAuthors && (
                  <p className="mt-0.5 text-sm leading-snug wrap-break-word text-muted-foreground">
                    {formattedAuthors}
                  </p>
                )}
              </div>
            </div>

            {isDetailLoading || !metadata ? (
              <div
                aria-busy="true"
                aria-label={t("local.common.loading")}
                className="flex flex-col gap-3"
              >
                {Array.from({ length: 6 }).map((_, index) => (
                  <div key={index} className="flex items-center gap-4">
                    <Skeleton className="h-4 w-20 shrink-0" />
                    <Skeleton className="h-4 flex-1" />
                  </div>
                ))}
              </div>
            ) : (
              <dl className="grid grid-cols-[max-content_minmax(0,1fr)] items-baseline gap-x-4 gap-y-3 text-sm">
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.description")}
                  value={metadata.description}
                  fallback={t("local.book.metadata.unknown")}
                  multiline
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.language")}
                  value={formatBookLanguage(metadata.language)}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.publisher")}
                  value={metadata.publisher}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.identifier")}
                  value={metadata.identifier}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.format")}
                  value={metadata.book_type.toUpperCase()}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.file_size")}
                  value={formatByteSize(metadata.file_size)}
                  fallback={t("local.book.metadata.unknown")}
                />
                {book.page_count != null && book.page_count > 0 && (
                  <MetadataReadOnlyRow
                    label={t("local.book.metadata.page_count")}
                    value={String(book.page_count)}
                    fallback={t("local.book.metadata.unknown")}
                  />
                )}
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.published_date")}
                  value={formatBookPublishedDate(metadata.published_date, locale)}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.created_at")}
                  value={formatBookDateTime(metadata.created_at, locale)}
                  fallback={t("local.book.metadata.unknown")}
                />
                <MetadataReadOnlyRow
                  label={t("local.book.metadata.updated_at")}
                  value={formatBookDateTime(metadata.updated_at, locale)}
                  fallback={t("local.book.metadata.unknown")}
                />
                <dt className="font-medium text-muted-foreground">
                  {t("local.book.group")}
                </dt>
                <dd className="min-w-0 wrap-break-word text-foreground">
                  {groupId === null ? (
                    <span className="text-muted-foreground">
                      {t("local.group.ungrouped")}
                    </span>
                  ) : groupPathLabel === undefined ? (
                    <span className="text-muted-foreground">
                      {t("local.common.loading")}
                    </span>
                  ) : groupPathLabel === null ? (
                    <span className="text-muted-foreground">
                      {t("local.group.ungrouped")}
                    </span>
                  ) : onNavigateGroup ? (
                    <Button
                      type="button"
                      variant="link"
                      size={null}
                      onClick={() => {
                        onClose()
                        onNavigateGroup(groupId)
                      }}
                      className="max-w-full justify-start rounded text-left font-normal"
                    >
                      <span className="truncate">{groupPathLabel}</span>
                    </Button>
                  ) : (
                    groupPathLabel
                  )}
                </dd>
              </dl>
            )}

            {resolvedTags.length > 0 && (
              <section
                aria-label={t("local.book.tags")}
                className="flex flex-col gap-2.5 border-t pt-4"
              >
                <h3 className="text-sm font-semibold text-foreground">
                  {t("local.book.tags")}
                </h3>
                <ul className="flex flex-wrap gap-2">
                  {resolvedTags.map(({ tag, displayName, value, query }) => {
                    const accent =
                      tagNameColor(tag.color) ?? "var(--foreground)"
                    const label =
                      value !== null ? `${displayName}: ${value}` : displayName
                    return (
                      <li key={tag.id}>
                        <Button
                          type="button"
                          variant="ghost"
                          size={null}
                          title={label}
                          style={{ "--tag-accent": accent } as CSSProperties}
                          onClick={() => {
                            onClose()
                            onSearchTag?.(query)
                          }}
                          className="h-7 max-w-full gap-1 rounded-full bg-[color-mix(in_oklab,var(--tag-accent)_12%,transparent)] px-2.5 text-xs font-normal text-(--tag-accent) hover:bg-[color-mix(in_oklab,var(--tag-accent)_20%,transparent)] hover:text-(--tag-accent) pointer-coarse:h-8"
                        >
                          <Hash
                            aria-hidden="true"
                            className="size-3 shrink-0 opacity-70"
                          />
                          <span className="truncate font-medium">
                            {displayName}
                          </span>
                          {value !== null && (
                            <span className="truncate text-foreground/80">
                              {value}
                            </span>
                          )}
                        </Button>
                      </li>
                    )
                  })}
                </ul>
              </section>
            )}
          </div>
        ) : (
          <form
            className="flex flex-col gap-4"
            onSubmit={(event) => {
              event.preventDefault()
              if (
                !isSaving &&
                isDirty &&
                !isTitleMissing &&
                !isTitleReservedPrefix
              ) {
                void submitSave(draft)
              }
            }}
          >
            <div className="flex items-start gap-4">
              <BookCover
                bookId={book.id}
                className="aspect-[5/7] w-24 shrink-0 rounded-xl sm:w-28"
              />
              <div className="flex min-w-0 flex-1 flex-col gap-3">
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor={`${formIdPrefix}-title`}>
                    {t("local.book.title")}{" "}
                    <span className="text-destructive" aria-hidden="true">
                      *
                    </span>
                  </Label>
                  <Input
                    id={`${formIdPrefix}-title`}
                    value={draft.title}
                    placeholder={t("local.book.metadata.title_placeholder")}
                    aria-invalid={isTitleMissing || isTitleReservedPrefix}
                    disabled={isSaving}
                    onChange={(event) =>
                      setDraft((current) => ({
                        ...current,
                        title: event.target.value,
                      }))
                    }
                  />
                  {isTitleReservedPrefix && (
                    <p role="alert" className="text-xs text-destructive">
                      {t("local.common.validation.reserved_prefix").replace(
                        "{prefix}",
                        RESERVED_TEMP_NAME_PREFIX
                      )}
                    </p>
                  )}
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor={`${formIdPrefix}-subtitle`}>
                    {t("local.book.metadata.subtitle")}
                  </Label>
                  <Input
                    id={`${formIdPrefix}-subtitle`}
                    maxLength={256}
                    value={draft.subtitle}
                    placeholder={t("local.book.metadata.subtitle_placeholder")}
                    disabled={isSaving}
                    onChange={(event) =>
                      setDraft((current) => ({
                        ...current,
                        subtitle: event.target.value,
                      }))
                    }
                  />
                </div>
              </div>
            </div>

            <div
              role="group"
              aria-labelledby={`${formIdPrefix}-authors-label`}
              className="flex flex-col gap-1.5"
            >
              <span
                id={`${formIdPrefix}-authors-label`}
                className="text-sm font-medium text-foreground"
              >
                {t("local.book.metadata.authors")}
              </span>
              {draft.authors.length > 0 && (
                <div className="flex flex-col gap-2">
                  {draft.authors.map((row, index) => (
                    <div key={row.key} className="flex items-center gap-2">
                      <Input
                        ref={(element) => {
                          if (element) {
                            authorInputRefs.current.set(row.key, element)
                            if (pendingFocusAuthorKeyRef.current === row.key) {
                              pendingFocusAuthorKeyRef.current = null
                              element.focus()
                            }
                          } else {
                            authorInputRefs.current.delete(row.key)
                          }
                        }}
                        maxLength={256}
                        value={row.value}
                        aria-label={t(
                          "local.book.metadata.author_item_label"
                        ).replace("{index}", String(index + 1))}
                        placeholder={t(
                          "local.book.metadata.author_placeholder"
                        )}
                        disabled={isSaving}
                        onChange={(event) =>
                          setDraft((current) => ({
                            ...current,
                            authors: current.authors.map((item) =>
                              item.key === row.key
                                ? { ...item, value: event.target.value }
                                : item
                            ),
                          }))
                        }
                      />
                      <Button
                        type="button"
                        variant="soft"
                        size="icon-sm"
                        className="shrink-0 pointer-coarse:size-10"
                        aria-label={`${t("local.book.metadata.remove_author")} ${index + 1}`}
                        disabled={isSaving}
                        onClick={() =>
                          setDraft((current) => ({
                            ...current,
                            authors: current.authors.filter(
                              (item) => item.key !== row.key
                            ),
                          }))
                        }
                      >
                        <X aria-hidden="true" />
                      </Button>
                    </div>
                  ))}
                </div>
              )}
              <Button
                type="button"
                variant="soft"
                size="sm"
                className="self-start"
                disabled={isSaving || draft.authors.length >= MAX_BOOK_AUTHORS}
                onClick={() => {
                  const newKey = nextAuthorKeyRef.current
                  nextAuthorKeyRef.current += 1
                  pendingFocusAuthorKeyRef.current = newKey
                  setDraft((current) => ({
                    ...current,
                    authors: [...current.authors, { key: newKey, value: "" }],
                  }))
                }}
              >
                <Plus aria-hidden="true" />
                {t("local.book.metadata.add_author")}
              </Button>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${formIdPrefix}-description`}>
                {t("local.book.metadata.description")}
              </Label>
              <Textarea
                id={`${formIdPrefix}-description`}
                rows={4}
                maxLength={16_384}
                value={draft.description}
                placeholder={t("local.book.metadata.description_placeholder")}
                disabled={isSaving}
                onChange={(event) =>
                  setDraft((current) => ({
                    ...current,
                    description: event.target.value,
                  }))
                }
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${formIdPrefix}-language`}>
                {t("local.book.metadata.language")}
              </Label>
              <NativeSelect
                id={`${formIdPrefix}-language`}
                value={draft.language}
                disabled={isSaving}
                className="pointer-coarse:h-10"
                onChange={(event) =>
                  setDraft((current) => ({
                    ...current,
                    language: event.target.value,
                  }))
                }
              >
                <option value="">
                  {t("local.book.metadata.language_unset")}
                </option>
                {unmatchedServerLanguage && (
                  <option value={unmatchedServerLanguage} disabled>
                    {unmatchedServerLanguage}
                  </option>
                )}
                {LANGUAGE_OPTIONS.map(({ code, label }) => (
                  <option key={code} value={code}>
                    {label}
                  </option>
                ))}
              </NativeSelect>
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${formIdPrefix}-publisher`}>
                {t("local.book.metadata.publisher")}
              </Label>
              <Input
                id={`${formIdPrefix}-publisher`}
                maxLength={256}
                value={draft.publisher}
                placeholder={t("local.book.metadata.publisher_placeholder")}
                disabled={isSaving}
                onChange={(event) =>
                  setDraft((current) => ({
                    ...current,
                    publisher: event.target.value,
                  }))
                }
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${formIdPrefix}-identifier`}>
                {t("local.book.metadata.identifier")}
              </Label>
              <Input
                id={`${formIdPrefix}-identifier`}
                maxLength={128}
                value={draft.identifier}
                placeholder={t("local.book.metadata.identifier_placeholder")}
                disabled={isSaving}
                onChange={(event) =>
                  setDraft((current) => ({
                    ...current,
                    identifier: event.target.value,
                  }))
                }
              />
            </div>

            <div className="flex flex-col gap-1.5">
              <Label htmlFor={`${formIdPrefix}-published-date`}>
                {t("local.book.metadata.published_date")}
              </Label>
              <div className="flex items-center gap-2">
                <Input
                  id={`${formIdPrefix}-published-date`}
                  value={draft.published_date}
                  placeholder={t(
                    "local.book.metadata.published_date_placeholder"
                  )}
                  disabled={isSaving}
                  className="flex-1"
                  onChange={(event) =>
                    setDraft((current) => ({
                      ...current,
                      published_date: event.target.value,
                    }))
                  }
                />
                <div
                  className={cn(
                    "relative flex size-8 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground has-focus-visible:ring-2 has-focus-visible:ring-ring/50 pointer-coarse:size-10",
                    isSaving && "pointer-events-none opacity-50"
                  )}
                >
                  <Calendar className="size-4" aria-hidden="true" />
                  <input
                    type="date"
                    aria-label={t("local.book.metadata.pick_date")}
                    title={t("local.book.metadata.pick_date")}
                    value={
                      isFullIsoDate(draft.published_date.trim())
                        ? draft.published_date.trim()
                        : ""
                    }
                    disabled={isSaving}
                    onChange={(event) =>
                      setDraft((current) => ({
                        ...current,
                        published_date: event.target.value,
                      }))
                    }
                    className="absolute inset-0 size-full cursor-pointer opacity-0 [&::-webkit-calendar-picker-indicator]:absolute [&::-webkit-calendar-picker-indicator]:inset-0 [&::-webkit-calendar-picker-indicator]:h-full [&::-webkit-calendar-picker-indicator]:w-full [&::-webkit-calendar-picker-indicator]:cursor-pointer"
                  />
                </div>
              </div>
            </div>
          </form>
        )}
      </div>
    </>
  )
}

function MetadataReadOnlyRow({
  label,
  value,
  fallback,
  multiline = false,
}: {
  label: string
  value: string | null | undefined
  fallback: string
  multiline?: boolean
}) {
  const hasValue = value !== null && value !== undefined && value !== ""
  return (
    <>
      <dt className="font-medium text-muted-foreground">{label}</dt>
      <dd
        className={cn(
          "min-w-0 wrap-break-word",
          multiline && "whitespace-pre-wrap",
          hasValue ? "text-foreground" : "text-muted-foreground"
        )}
      >
        {hasValue ? value : fallback}
      </dd>
    </>
  )
}
