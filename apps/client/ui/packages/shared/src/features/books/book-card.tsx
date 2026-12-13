import { useState, type PointerEvent as ReactPointerEvent } from "react"
import {
  Check,
  ExternalLink,
  FolderInput,
  GitMerge,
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
import { Toggle } from "@shiro/ui-shared/components/ui/toggle"
import { BookCover } from "@shiro/ui-shared/features/books/book-cover"
import { BookPropertiesDialog } from "@shiro/ui-shared/features/books/book-properties-dialog"
import { assertBookSupportedInReader } from "@shiro/ui-shared/features/reader/workspace/book-launch"
import { useLongPress } from "@shiro/ui-shared/hooks/use-long-press"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import { BookTagDialog } from "@shiro/ui-shared/features/tags/book-tag-dialog"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { RESERVED_TEMP_NAME_PREFIX, type Book } from "@shiro/ui-shared/lib/types"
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
  onRequestMerge,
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
  onRequestMerge?: ((book: Book) => void) | undefined
  onNavigateGroup?: ((groupId: string | null) => void) | undefined
  onDragPointerDown?: ((event: ReactPointerEvent<HTMLElement>) => void) | undefined
  consumeDragClick?: (() => boolean) | undefined
}) {
  const { t } = useTranslation()
  const [renaming, setRenaming] = useState(false)
  const [renameValue, setRenameValue] = useState(book.title)
  const [renameError, setRenameError] = useState<string | null>(null)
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
      setRenameError(null)
      setTagsOpen(false)
      setPropertiesOpen(false)
      setActionsOpen(false)
    }
  }
  const isRenaming = renaming && !isSelectionMode
  // Touch / mobile: long press opens the book action menu when not in selection mode.
  const longPress = useLongPress(() => {
    setActionsOpen(true)
  }, isTouchMenu && !isSelectionMode && !isRenaming)
  const willSelect = !selected && selectionPreview === "select"
  const willDeselect = selected && selectionPreview === "deselect"

  const startRenaming = () => {
    setRenameValue(book.title)
    setRenameError(null)
    setRenaming(true)
  }

  const cancelRenaming = () => {
    setRenaming(false)
    setRenameError(null)
  }

  const handleMutationError = (error: unknown) => {
    if (
      error instanceof CommandError &&
      error.payload.key === "library.book.not_found"
    ) {
      cancelRenaming()
      onBooksArchived?.([book.id])
    }
  }

  const submitRename = async (value: string) => {
    const title = value.trim()
    // Nothing to send for an empty or unchanged title; just leave edit mode.
    if (title === "" || title === book.title) {
      cancelRenaming()
      return
    }
    if (title.startsWith(RESERVED_TEMP_NAME_PREFIX)) {
      setRenameError(
        t("local.common.validation.reserved_prefix").replace(
          "{prefix}",
          RESERVED_TEMP_NAME_PREFIX
        )
      )
      return
    }
    if (isRenamingPending) return
    setRenameError(null)
    setIsRenamingPending(true)
    try {
      await library.bookshelf.book.rename(book.id, title, createCommandId())
      cancelRenaming()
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
      await library.bookshelf.book.archive(book.id, createCommandId())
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
        data-bookshelf-item-key={`book:${book.id}`}
        data-selected={selected || undefined}
        onMouseEnter={() => onHoverChange?.(true)}
        onMouseLeave={() => onHoverChange?.(false)}
        onMouseDown={(event) => {
          if (isSelectionMode && event.shiftKey) event.preventDefault()
        }}
        onDragStart={(event) => {
          if (onDragPointerDown) event.preventDefault()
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
          if (onOpenBook && assertBookSupportedInReader(book)) {
            onOpenBook(book)
          }
        }}
        className={cn(
          "group/card flex min-w-0 flex-col gap-1 transition-[opacity,transform] duration-200 ease-out",
          Boolean(onOpenBook) &&
            !isSelectionMode &&
            !isRenaming &&
            "cursor-pointer",
          !isRenaming &&
            (isSelectionMode || Boolean(onDragPointerDown) || isTouchMenu) &&
            "select-none",
          isSelectionMode && "cursor-pointer",
          isTouchMenu && "[-webkit-touch-callout:none]",
          isDragged && "scale-[0.96] opacity-35"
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
            className="aspect-[5/7] w-full rounded-xl"
          />
          {!isRenaming && (
            <>
              <div
                aria-hidden="true"
                className={cn(
                  "pointer-events-none absolute inset-0 rounded-xl transition-colors duration-150",
                  selected && !willDeselect
                    ? "bg-primary/20"
                    : willSelect
                      ? "bg-primary/10"
                      : willDeselect
                        ? "bg-primary/5"
                        : "group-hover/card:bg-foreground/5"
                )}
              />
              <Toggle
                type="button"
                variant={null}
                size={null}
                pressed={selected}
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
                  "group/check absolute top-2 left-2 z-10 size-6 cursor-pointer rounded-full transition-all duration-150 before:absolute before:-inset-1.5 before:content-[''] focus-visible:opacity-100 focus-visible:ring-ring pointer-coarse:size-7",
                  selected && !willDeselect
                    ? "bg-primary text-primary-foreground opacity-100 ring-2 ring-background"
                    : willDeselect
                      ? "bg-primary/50 text-primary-foreground opacity-100 ring-2 ring-background/70"
                      : willSelect
                        ? "bg-card/90 text-accent-foreground opacity-100 ring-2 ring-primary"
                        : isSelectionMode
                          ? "bg-foreground/25 text-background opacity-90 ring-2 ring-background/90 hover:bg-foreground/45 hover:opacity-100"
                          : "bg-foreground/25 text-background opacity-0 ring-2 ring-background/85 group-hover/card:opacity-90 hover:bg-foreground/45 hover:opacity-100"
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
              </Toggle>
            </>
          )}
        </div>
        {isRenaming ? (
          <div className="mt-1.5 flex flex-col gap-1">
            <Input
              autoFocus
              value={renameValue}
              aria-label={t("local.book.title")}
              aria-invalid={renameError !== null}
              disabled={isRenamingPending}
              enterKeyHint="done"
              className="h-7 text-center"
              onFocus={(event) => event.currentTarget.select()}
              onChange={(event) => {
                const nextValue = event.target.value
                setRenameValue(nextValue)
                if (nextValue.trim().startsWith(RESERVED_TEMP_NAME_PREFIX)) {
                  setRenameError(
                    t("local.common.validation.reserved_prefix").replace(
                      "{prefix}",
                      RESERVED_TEMP_NAME_PREFIX
                    )
                  )
                } else if (renameError !== null) {
                  setRenameError(null)
                }
              }}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return
                if (event.key === "Enter") {
                  event.preventDefault()
                  void submitRename(event.currentTarget.value)
                } else if (event.key === "Escape") {
                  event.preventDefault()
                  cancelRenaming()
                }
              }}
              onBlur={() => {
                if (!isRenamingPending) cancelRenaming()
              }}
            />
            {renameError !== null && (
              <p
                role="alert"
                className="text-center text-xs leading-tight text-destructive"
              >
                {renameError}
              </p>
            )}
          </div>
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
            onClick={() => {
              if (assertBookSupportedInReader(book)) {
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
        <ContextMenuItem onClick={startRenaming}>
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
        {onRequestMerge && (
          <ContextMenuItem onClick={() => onRequestMerge(book)}>
            <GitMerge aria-hidden="true" />
            {t("local.bookshelf.merge.action")}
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
                  onSelect: () => {
                    if (assertBookSupportedInReader(book)) {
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
            onSelect: startRenaming,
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
          ...(onRequestMerge
            ? [
                {
                  key: "merge",
                  label: t("local.bookshelf.merge.action"),
                  icon: <GitMerge aria-hidden="true" />,
                  onSelect: () => onRequestMerge(book),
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
