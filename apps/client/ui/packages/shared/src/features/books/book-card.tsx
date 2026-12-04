import { useState, type PointerEvent as ReactPointerEvent } from "react"
import {
  Check,
  ExternalLink,
  FolderInput,
  Info,
  Pencil,
  Tag,
  Trash2,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { CommandError } from "@shiro/ui-shared/api/tauri-bridge"
import { ActionSheet } from "@shiro/ui-shared/components/action-sheet"
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@shiro/ui-shared/components/ui/context-menu"
import { Input } from "@shiro/ui-shared/components/ui/input"
import { Separator } from "@shiro/ui-shared/components/ui/separator"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { BookPropertiesDialog } from "@shiro/ui-shared/features/books/book-properties-dialog"
import {
  assertBookSupportedInReader,
  isUndownloadedCloudBook,
} from "@shiro/ui-shared/features/reader/workspace/book-launch"
import { useLongPress } from "@shiro/ui-shared/hooks/use-long-press"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import { BookTagDialog } from "@shiro/ui-shared/features/tags/book-tag-dialog"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book } from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

export type SelectionPreview = "select" | "deselect" | null

export function BookCard({
  book,
  selected,
  isSelectionMode,
  selectionPreview = null,
  isDragged = false,
  onToggleSelect,
  onHoverChange,
  onOpenBook,
  onOpenBookInNewWindow,
  onBooksArchived,
  onSearchTag,
  onMoveToGroup,
  onNavigateGroup,
  onDragPointerDown,
  consumeDragClick,
}: {
  book: Book
  selected: boolean
  isSelectionMode: boolean
  selectionPreview?: SelectionPreview
  isDragged?: boolean | undefined
  onToggleSelect: (shiftKey: boolean) => void
  onHoverChange?: ((hovering: boolean) => void) | undefined
  onOpenBook?: ((book: Book) => void) | undefined
  onOpenBookInNewWindow?: ((book: Book) => void) | undefined
  onBooksArchived?: ((bookIds: readonly string[]) => void) | undefined
  onSearchTag?: ((query: string) => void) | undefined
  onMoveToGroup?: ((book: Book) => void) | undefined
  onNavigateGroup?: ((groupId: string | null) => void) | undefined
  onDragPointerDown?: ((event: ReactPointerEvent<HTMLElement>) => void) | undefined
  consumeDragClick?: (() => boolean) | undefined
}) {
  const { t } = useTranslation()
  const [renaming, setRenaming] = useState(false)
  const [isRenamingPending, setIsRenamingPending] = useState(false)
  const [isDeletingPending, setIsDeletingPending] = useState(false)
  const [tagsOpen, setTagsOpen] = useState(false)
  const [propertiesOpen, setPropertiesOpen] = useState(false)
  const [actionsOpen, setActionsOpen] = useState(false)
  const isTouch = useIsTouch()
  const isTouchMenu = isTouch || isMobilePlatform()
  const [prevSelectionMode, setPrevSelectionMode] = useState(isSelectionMode)
  if (isSelectionMode !== prevSelectionMode) {
    setPrevSelectionMode(isSelectionMode)
    if (isSelectionMode) {
      setRenaming(false)
      setTagsOpen(false)
      setPropertiesOpen(false)
      setActionsOpen(false)
    }
  }
  const isRenaming = renaming && !isSelectionMode
  const isUndownloaded = isUndownloadedCloudBook(book)
  // Touch / mobile: long press opens the book action menu when not in selection mode.
  const longPress = useLongPress(() => {
    setActionsOpen(true)
  }, isTouchMenu && !isSelectionMode && !isRenaming)
  const willSelect = !selected && selectionPreview === "select"
  const willDeselect = selected && selectionPreview === "deselect"

  const handleMutationError = (error: unknown) => {
    if (
      error instanceof CommandError &&
      error.payload.key === "library.book.not_found"
    ) {
      setRenaming(false)
      onBooksArchived?.([book.id])
    }
  }

  const submitRename = async (value: string) => {
    const title = value.trim()
    // Nothing to send for an empty or unchanged title; just leave edit mode.
    if (title === "" || title === book.title) {
      setRenaming(false)
      return
    }
    if (isRenamingPending) return
    setIsRenamingPending(true)
    try {
      await library.bookshelf.book.rename(book.id, title)
      setRenaming(false)
    } catch (error) {
      handleMutationError(error)
    } finally {
      setIsRenamingPending(false)
    }
  }

  const handleDelete = async () => {
    if (isDeletingPending) return
    setIsDeletingPending(true)
    try {
      await library.bookshelf.book.archive(book.id)
      onBooksArchived?.([book.id])
    } catch (error) {
      handleMutationError(error)
    } finally {
      setIsDeletingPending(false)
    }
  }

  return (
    <>
      <ContextMenu disabled={isRenaming || isSelectionMode || isTouchMenu}>
      <ContextMenuTrigger
        render={<li />}
        data-selected={selected || undefined}
        onMouseEnter={() => onHoverChange?.(true)}
        onMouseLeave={() => onHoverChange?.(false)}
        onMouseDown={(event) => {
          if (isSelectionMode && event.shiftKey) event.preventDefault()
        }}
        onContextMenu={(event) => {
          if (isTouchMenu) event.preventDefault()
        }}
        {...longPress.handlers}
        onPointerDown={(event) => {
          longPress.handlers.onPointerDown(event)
          onDragPointerDown?.(event)
        }}
        onClick={(event) => {
          if (longPress.consumeClick()) return
          if (consumeDragClick?.()) return
          if (isRenaming) return
          if (isSelectionMode) {
            onToggleSelect(event.shiftKey)
            return
          }
          if (isUndownloaded) return
          if (onOpenBook && assertBookSupportedInReader(book)) {
            onOpenBook(book)
          }
        }}
        className={cn(
          "group/card flex min-w-0 flex-col gap-1 transition-opacity",
          Boolean(onOpenBook) &&
            !isUndownloaded &&
            !isSelectionMode &&
            !isRenaming &&
            "cursor-pointer",
          isSelectionMode && "cursor-pointer select-none",
          isTouchMenu && "[-webkit-touch-callout:none] select-none",
          isDragged && "opacity-40"
        )}
      >
        <div
          className={cn(
            "relative rounded-xl",
            selected && !willDeselect
              ? "ring-2 ring-primary ring-offset-2 ring-offset-background"
              : willDeselect
                ? "ring-2 ring-primary/30 ring-offset-2 ring-offset-background"
                : willSelect
                  ? "ring-2 ring-primary/45 ring-offset-2 ring-offset-background"
                  : undefined
          )}
        >
          <BookCover
            bookId={book.id}
            hasLocalFile={book.has_local_file}
            className={cn(
              "aspect-[5/7] w-full rounded-xl shadow-sm transition-shadow duration-200",
              !selected &&
                !willSelect &&
                !willDeselect &&
                "group-hover/card:shadow-lg group-hover/card:shadow-black/[0.08]"
            )}
          />
          {isUndownloaded && (
            <span
              data-slot="book-not-downloaded"
              className="pointer-events-none absolute right-2 bottom-2 z-10 rounded-md bg-background/90 px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground shadow-xs ring-1 ring-border/60 backdrop-blur-[2px]"
            >
              {t("local.book.not_downloaded")}
            </span>
          )}
          {!isRenaming && (
            <>
              <button
                type="button"
                aria-pressed={selected}
                aria-label={t("local.book.select_item").replace(
                  "{title}",
                  book.title
                )}
                onPointerDown={(event) => {
                  event.stopPropagation()
                }}
                onMouseDown={(event) => {
                  if (event.shiftKey) event.preventDefault()
                }}
                onClick={(event) => {
                  event.stopPropagation()
                  if (longPress.consumeClick()) return
                  if (event.detail > 0) event.currentTarget.blur()
                  onToggleSelect(event.shiftKey)
                }}
                className={cn(
                  "group/check peer/check absolute top-2 left-2 z-10 flex size-6 pointer-coarse:size-7 cursor-pointer items-center justify-center rounded-full transition-all duration-150 outline-none before:absolute before:-inset-1.5 before:content-[''] focus-visible:opacity-100 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-1",
                  selected && !willDeselect
                    ? "bg-primary text-primary-foreground opacity-100 shadow-sm ring-2 ring-background/80"
                    : willDeselect
                      ? "bg-primary/50 text-primary-foreground opacity-100 shadow-sm ring-2 ring-background/60"
                      : willSelect
                        ? "border-2 border-primary bg-primary/20 text-primary opacity-100 shadow-xs backdrop-blur-[2px]"
                        : isSelectionMode
                          ? "border-2 border-white/90 bg-black/25 text-white opacity-85 shadow-xs backdrop-blur-[2px] hover:border-white hover:bg-black/45 hover:opacity-100"
                          : "border-2 border-white/85 bg-black/25 text-white opacity-0 shadow-xs backdrop-blur-[2px] group-hover/card:opacity-90 hover:border-white hover:bg-black/45 hover:opacity-100"
                )}
              >
                <Check
                  aria-hidden="true"
                  className={cn(
                    "size-3.5 stroke-[2.75] transition-all duration-150",
                    selected && !willDeselect
                      ? "scale-100 opacity-100"
                      : willDeselect
                        ? "scale-90 opacity-80"
                        : willSelect
                          ? "scale-95 opacity-90"
                          : "scale-90 opacity-0 group-hover/check:scale-100 group-hover/check:opacity-100"
                  )}
                />
              </button>
              <div
                aria-hidden="true"
                className={cn(
                  "pointer-events-none absolute inset-x-0 top-0 h-14 rounded-t-xl bg-gradient-to-b from-black/45 via-black/15 to-transparent transition-opacity duration-150",
                  selected
                    ? "opacity-0"
                    : isSelectionMode
                      ? "opacity-70 group-hover/card:opacity-100"
                      : "opacity-0 peer-focus-visible/check:opacity-100 group-hover/card:opacity-100"
                )}
              />
            </>
          )}
        </div>
        {isRenaming ? (
          <Input
            autoFocus
            defaultValue={book.title}
            aria-label={t("local.book.title")}
            disabled={isRenamingPending}
            enterKeyHint="done"
            className="mt-1.5 h-7 text-center"
            onFocus={(event) => event.currentTarget.select()}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return
              if (event.key === "Enter") {
                event.preventDefault()
                void submitRename(event.currentTarget.value)
              } else if (event.key === "Escape") {
                event.preventDefault()
                setRenaming(false)
              }
            }}
            onBlur={() => {
              if (!isRenamingPending) setRenaming(false)
            }}
          />
        ) : (
          <h2
            title={book.title}
            className="mt-1.5 line-clamp-3 text-center text-sm leading-snug font-medium wrap-break-word"
          >
            {book.title}
          </h2>
        )}
      </ContextMenuTrigger>
      <ContextMenuContent finalFocus={false}>
        {onOpenBookInNewWindow && (
          <ContextMenuItem
            disabled={isUndownloaded}
            onClick={() => {
              if (!isUndownloaded && assertBookSupportedInReader(book)) {
                onOpenBookInNewWindow(book)
              }
            }}
          >
            <ExternalLink aria-hidden="true" />
            {t("local.reader.action.open_new_window")}
          </ContextMenuItem>
        )}
        {onOpenBookInNewWindow && (
          <Separator className="my-1" />
        )}
        <ContextMenuItem onClick={() => setRenaming(true)}>
          <Pencil aria-hidden="true" />
          {t("local.book.rename")}
        </ContextMenuItem>
        <ContextMenuItem onClick={() => setTagsOpen(true)}>
          <Tag aria-hidden="true" />
          {t("local.book.tags")}
        </ContextMenuItem>
        {onMoveToGroup && (
          <ContextMenuItem onClick={() => onMoveToGroup(book)}>
            <FolderInput aria-hidden="true" />
            {t("local.book.move_to_group")}
          </ContextMenuItem>
        )}
        <ContextMenuItem onClick={() => setPropertiesOpen(true)}>
          <Info aria-hidden="true" />
          {t("local.book.properties")}
        </ContextMenuItem>
        <ContextMenuItem
          variant="destructive"
          disabled={isDeletingPending}
          onClick={() => {
            void handleDelete()
          }}
        >
          <Trash2 aria-hidden="true" />
          {t("local.book.delete")}
        </ContextMenuItem>
      </ContextMenuContent>
      </ContextMenu>
      <ActionSheet
        open={actionsOpen && isTouchMenu && !isSelectionMode}
        onOpenChange={setActionsOpen}
        title={book.title}
        items={[
          ...(onOpenBookInNewWindow
            ? [
                {
                  key: "open-new-window",
                  label: t("local.reader.action.open_new_window"),
                  icon: <ExternalLink aria-hidden="true" />,
                  disabled: isUndownloaded,
                  onSelect: () => {
                    if (!isUndownloaded && assertBookSupportedInReader(book)) {
                      onOpenBookInNewWindow(book)
                    }
                  },
                },
              ]
            : []),
          {
            key: "rename",
            label: t("local.book.rename"),
            icon: <Pencil aria-hidden="true" />,
            onSelect: () => setRenaming(true),
          },
          {
            key: "tags",
            label: t("local.book.tags"),
            icon: <Tag aria-hidden="true" />,
            onSelect: () => setTagsOpen(true),
          },
          ...(onMoveToGroup
            ? [
                {
                  key: "move-to-group",
                  label: t("local.book.move_to_group"),
                  icon: <FolderInput aria-hidden="true" />,
                  onSelect: () => onMoveToGroup(book),
                },
              ]
            : []),
          {
            key: "properties",
            label: t("local.book.properties"),
            icon: <Info aria-hidden="true" />,
            onSelect: () => setPropertiesOpen(true),
          },
          {
            key: "delete",
            label: t("local.book.delete"),
            icon: <Trash2 aria-hidden="true" />,
            destructive: true,
            disabled: isDeletingPending,
            onSelect: () => {
              void handleDelete()
            },
          },
        ]}
      />
      <BookTagDialog
        book={book}
        open={tagsOpen && !isSelectionMode}
        onOpenChange={setTagsOpen}
      />
      <BookPropertiesDialog
        book={book}
        open={propertiesOpen && !isSelectionMode}
        onOpenChange={setPropertiesOpen}
        onBookArchived={() => onBooksArchived?.([book.id])}
        onSearchTag={onSearchTag}
        onNavigateGroup={onNavigateGroup}
      />
    </>
  )
}
