import { useState } from "react"
import { Bookmark, Check, Highlighter, List, Pencil, Trash2, X } from "lucide-react"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Input } from "@shiro/ui-shared/components/ui/input"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import {
  bookAnnotationStore,
  useBookAnnotations,
} from "../annotations/book-annotation-store"
import { resolveChapterTitleForLocator } from "../annotations/locators"
import type { BookmarkItem, HighlightItem } from "../contracts/annotations"
import type { BookNavigationData, ReaderTocNode } from "../contracts/engine"
import { HighlightStyleIcon } from "./highlight-style-icons"
import { TocTree } from "./toc-tree"

const ROW_BUTTON_CLASS =
  "h-auto min-w-0 flex-1 justify-start gap-0.5 rounded-sm p-0 text-left font-normal whitespace-normal hover:bg-transparent hover:text-current"

export type ReaderNavigationTab = "toc" | "bookmarks" | "highlights"

export interface ReaderNavigationPanelProps {
  readonly bookId: string
  readonly toc: readonly ReaderTocNode[]
  readonly navigation?: BookNavigationData | null | undefined
  readonly activeTocIndex: number | null
  readonly activeTab?: ReaderNavigationTab | undefined
  readonly onActiveTabChange?: ((tab: ReaderNavigationTab) => void) | undefined
  readonly onSelectTocNode: (node: ReaderTocNode, index: number) => void
  readonly onSelectBookmark: (bookmark: BookmarkItem) => void
  readonly onSelectHighlight: (highlight: HighlightItem) => void
  readonly onExternalLink?: ((target: string, title?: string) => void) | undefined
  readonly className?: string | undefined
}

function formatProgressionLabel(progression: number | null): string | null {
  if (progression === null || !Number.isFinite(progression)) return null
  return `${Math.round(Math.min(1, Math.max(0, progression)) * 100)}%`
}

export function ReaderNavigationPanel({
  bookId,
  toc,
  navigation,
  activeTocIndex,
  activeTab,
  onActiveTabChange,
  onSelectTocNode,
  onSelectBookmark,
  onSelectHighlight,
  onExternalLink,
  className,
}: ReaderNavigationPanelProps) {
  const { t } = useTranslation()
  const [internalTab, setInternalTab] = useState<ReaderNavigationTab>("toc")
  const [editingBookmarkId, setEditingBookmarkId] = useState<string | null>(null)
  const [editingDraft, setEditingDraft] = useState("")
  const [savingBookmarkId, setSavingBookmarkId] = useState<string | null>(null)

  const currentTab = activeTab ?? internalTab
  const setTab = (next: ReaderNavigationTab) => {
    setEditingBookmarkId(null)
    if (onActiveTabChange) {
      onActiveTabChange(next)
    } else {
      setInternalTab(next)
    }
  }

  const { bookmarks, highlights } = useBookAnnotations(bookId)

  const commitBookmarkLabel = async (bookmarkId: string) => {
    if (savingBookmarkId) return
    setSavingBookmarkId(bookmarkId)
    try {
      await bookAnnotationStore.updateBookmarkLabel(
        bookId,
        bookmarkId,
        editingDraft
      )
      setEditingBookmarkId(null)
    } finally {
      setSavingBookmarkId(null)
    }
  }

  const navItems: readonly {
    readonly id: ReaderNavigationTab
    readonly label: string
    readonly icon: typeof List
  }[] = [
    { id: "toc", label: t("local.reader.toc.title"), icon: List },
    { id: "bookmarks", label: t("local.reader.bookmark.title"), icon: Bookmark },
    { id: "highlights", label: t("local.reader.highlight.title"), icon: Highlighter },
  ]
  const navOptions: readonly ToggleGroupOption<ReaderNavigationTab>[] =
    navItems.map(({ id, label, icon: Icon }) => ({
      value: id,
      label: (
        <>
          <Icon className="size-3.5 shrink-0" aria-hidden="true" />
          <span className="truncate">{label}</span>
        </>
      ),
    }))

  return (
    <div className={cn("flex min-h-0 flex-1 flex-col overflow-hidden", className)}>
      <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
        {currentTab === "toc" && (
          <TocTree
            toc={toc}
            activeTocIndex={activeTocIndex}
            onSelectNode={onSelectTocNode}
            onExternalLink={onExternalLink}
            className="min-h-0 flex-1"
          />
        )}

        {currentTab === "bookmarks" && (
          <div
            data-testid="reader-bookmarks-list"
            className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto p-2"
          >
            {bookmarks.length === 0 ? (
              <div className="p-4 text-center text-xs text-muted-foreground">
                {t("local.reader.bookmark.empty")}
              </div>
            ) : (
              bookmarks.map((bookmark) => {
                const chapterTitle = resolveChapterTitleForLocator(
                  navigation,
                  bookmark.locator
                )
                const progressText = formatProgressionLabel(bookmark.progression)
                const isEditing = editingBookmarkId === bookmark.id
                const displayTitle =
                  bookmark.label ?? chapterTitle ?? t("local.reader.bookmark.unnamed")

                return (
                  <div
                    key={bookmark.id}
                    data-bookmark-id={bookmark.id}
                    className="group rounded-lg px-2.5 py-2 transition-colors hover:bg-foreground/5"
                  >
                    {isEditing ? (
                      <div className="flex items-center gap-1">
                        <Input
                          value={editingDraft}
                          aria-label={t("local.reader.bookmark.edit_label")}
                          placeholder={t("local.reader.bookmark.label_placeholder")}
                          onChange={(event) => setEditingDraft(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.key === "Enter") {
                              event.preventDefault()
                              void commitBookmarkLabel(bookmark.id)
                            } else if (event.key === "Escape") {
                              event.preventDefault()
                              setEditingBookmarkId(null)
                            }
                          }}
                          className="h-7 min-w-0 flex-1 text-xs"
                          autoFocus
                        />
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-xs"
                          disabled={savingBookmarkId === bookmark.id}
                          aria-label={t("local.reader.bookmark.save_label")}
                          onClick={() => void commitBookmarkLabel(bookmark.id)}
                        >
                          <Check className="size-3.5" aria-hidden="true" />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-xs"
                          aria-label={t("local.reader.bookmark.cancel_edit")}
                          onClick={() => setEditingBookmarkId(null)}
                        >
                          <X className="size-3.5" aria-hidden="true" />
                        </Button>
                      </div>
                    ) : (
                      <div className="flex items-start gap-1.5">
                        <Button
                          type="button"
                          variant="ghost"
                          onClick={() => onSelectBookmark(bookmark)}
                          className={cn(ROW_BUTTON_CLASS, "flex-col items-stretch")}
                        >
                          <span className="truncate text-xs font-medium">
                            {displayTitle}
                          </span>
                          {(bookmark.label !== null || progressText !== null) && (
                            <span className="flex items-center gap-1.5 truncate text-2xs text-muted-foreground">
                              {bookmark.label !== null && chapterTitle && (
                                <span className="truncate">{chapterTitle}</span>
                              )}
                              {progressText !== null && (
                                <span className="shrink-0 tabular-nums">
                                  {progressText}
                                </span>
                              )}
                            </span>
                          )}
                        </Button>
                        <div className="flex shrink-0 items-center gap-0.5">
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-xs"
                            aria-label={t("local.reader.bookmark.edit_label")}
                            onClick={() => {
                              setEditingBookmarkId(bookmark.id)
                              setEditingDraft(bookmark.label ?? "")
                            }}
                          >
                            <Pencil className="size-3" aria-hidden="true" />
                          </Button>
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon-xs"
                            aria-label={t("local.reader.bookmark.delete")}
                            onClick={() => {
                              void bookAnnotationStore.removeBookmark(
                                bookId,
                                bookmark.id
                              )
                            }}
                            className="text-destructive hover:bg-destructive/10 hover:text-destructive"
                          >
                            <Trash2 className="size-3" aria-hidden="true" />
                          </Button>
                        </div>
                      </div>
                    )}
                  </div>
                )
              })
            )}
          </div>
        )}

        {currentTab === "highlights" && (
          <div
            data-testid="reader-highlights-list"
            className="flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto p-2"
          >
            {highlights.length === 0 ? (
              <div className="p-4 text-center text-xs text-muted-foreground">
                {t("local.reader.highlight.empty")}
              </div>
            ) : (
              highlights.map((highlight) => {
                const chapterTitle = resolveChapterTitleForLocator(
                  navigation,
                  highlight.locator
                )
                const progressText = formatProgressionLabel(highlight.progression)

                return (
                  <div
                    key={highlight.id}
                    data-highlight-id={highlight.id}
                    className="group flex items-start gap-1.5 rounded-lg px-2.5 py-2 transition-colors hover:bg-foreground/5"
                  >
                    <Button
                      type="button"
                      variant="ghost"
                      onClick={() => onSelectHighlight(highlight)}
                      className={cn(ROW_BUTTON_CLASS, "items-start gap-2")}
                    >
                      <span className="mt-0.5 shrink-0">
                        <HighlightStyleIcon
                          style={highlight.appearance.style}
                          color={highlight.appearance.color}
                        />
                      </span>
                      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                        <span className="line-clamp-3 text-xs leading-relaxed">
                          {highlight.quote}
                        </span>
                        {(chapterTitle || progressText !== null) && (
                          <span className="flex items-center gap-1.5 truncate text-2xs text-muted-foreground">
                            {chapterTitle && (
                              <span className="truncate">{chapterTitle}</span>
                            )}
                            {progressText !== null && (
                              <span className="shrink-0 tabular-nums">
                                {progressText}
                              </span>
                            )}
                          </span>
                        )}
                      </span>
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon-xs"
                      aria-label={t("local.reader.highlight.delete")}
                      onClick={() => {
                        void bookAnnotationStore.removeHighlight(
                          bookId,
                          highlight.id
                        )
                      }}
                      className="shrink-0 text-destructive hover:bg-destructive/10 hover:text-destructive"
                    >
                      <Trash2 className="size-3" aria-hidden="true" />
                    </Button>
                  </div>
                )
              })
            )}
          </div>
        )}
      </div>

      <nav
        aria-label={t("local.reader.nav.switcher_label")}
        data-testid="reader-nav-bottom-switcher"
        className="shrink-0 border-t border-sidebar-border p-1.5"
      >
        <ToggleGroup
          value={currentTab}
          onValueChange={setTab}
          options={navOptions}
          size="default"
          itemClassName="text-xs"
        />
      </nav>
    </div>
  )
}
