import { useState, type PointerEvent as ReactPointerEvent } from "react"
import {
  Check,
  FolderInput,
  FolderOutput,
  GitMerge,
  Pencil,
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
import type { SelectionPreview } from "@shiro/ui-shared/features/books/book-card"
import { GroupCover } from "@shiro/ui-shared/features/books/group-cover"
import { useLongPress } from "@shiro/ui-shared/hooks/use-long-press"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  validateGroupName,
  type GroupSummary,
} from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type GroupTreeNode,
} from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

export function GroupCard({
  group,
  summary,
  selected = false,
  isSelectionMode,
  selectionPreview = null,
  isDragged = false,
  enableDropTarget = false,
  onToggleSelect,
  onHoverChange,
  onOpenGroup,
  onRequestMove,
  onRequestDissolve,
  onRequestArchive,
  onRequestMerge,
  onDragPointerDown,
  consumeDragClick,
}: {
  group: GroupTreeNode
  summary: GroupSummary
  selected?: boolean | undefined
  isSelectionMode: boolean
  selectionPreview?: SelectionPreview
  isDragged?: boolean | undefined
  enableDropTarget?: boolean | undefined
  onToggleSelect?: ((shiftKey: boolean) => void) | undefined
  onHoverChange?: ((hovering: boolean) => void) | undefined
  onOpenGroup: (groupId: string) => void
  onRequestMove: (group: GroupTreeNode) => void
  onRequestDissolve: (group: GroupTreeNode) => void
  onRequestArchive: (group: GroupTreeNode) => void
  onRequestMerge?: ((group: GroupTreeNode) => void) | undefined
  onDragPointerDown?: ((event: ReactPointerEvent<HTMLElement>) => void) | undefined
  consumeDragClick?: (() => boolean) | undefined
}) {
  const { t } = useTranslation()
  const [renaming, setRenaming] = useState(false)
  const [renameValue, setRenameValue] = useState(group.name)
  const [isRenamingPending, setIsRenamingPending] = useState(false)
  const [actionsOpen, setActionsOpen] = useState(false)
  const isTouch = useIsTouch()
  const isTouchMenu = isTouch || isMobilePlatform()
  const [prevSelectionMode, setPrevSelectionMode] = useState(isSelectionMode)
  if (isSelectionMode !== prevSelectionMode) {
    setPrevSelectionMode(isSelectionMode)
    if (isSelectionMode) {
      setRenaming(false)
      setActionsOpen(false)
    }
  }

  const isRenaming = renaming && !isSelectionMode
  const trimmedRename = renameValue.trim()
  const renameValidationError = validateGroupName(trimmedRename)
  const isRenameReservedPrefix = renameValidationError === "reserved_prefix"
  const isRenameInvalidFormat = renameValidationError === "invalid_format"
  const canSubmitRename =
    !isRenamingPending &&
    trimmedRename.length > 0 &&
    trimmedRename !== group.name &&
    renameValidationError === null

  const startRename = () => {
    setRenameValue(group.name)
    setRenaming(true)
  }

  const longPress = useLongPress(() => {
    setActionsOpen(true)
  }, isTouchMenu && !isSelectionMode && !isRenaming)
  const willSelect = !selected && selectionPreview === "select"
  const willDeselect = selected && selectionPreview === "deselect"

  const submitRename = async (value: string) => {
    const trimmed = value.trim()
    if (trimmed === "" || trimmed === group.name) {
      setRenaming(false)
      return
    }
    if (validateGroupName(trimmed) !== null) {
      return
    }
    if (isRenamingPending) return
    setIsRenamingPending(true)
    try {
      await library.group.rename(group.id, trimmed, createCommandId())
      setRenaming(false)
    } catch (error) {
      if (
        error instanceof CommandError &&
        error.payload.key === "library.group.not_found"
      ) {
        setRenaming(false)
      }
    } finally {
      setIsRenamingPending(false)
    }
  }

  const handleRenameSubmit = () => {
    if (trimmedRename === "" || trimmedRename === group.name) {
      setRenaming(false)
      return
    }
    if (!canSubmitRename) return
    void submitRename(renameValue)
  }

  const dropTargetProps = enableDropTarget
    ? {
        "data-drop-group-target": "true",
        "data-drop-group-id": group.id,
        "data-drop-group-name": group.name,
        "data-drop-kind": "card",
      }
    : {}

  return (
    <>
      <ContextMenu disabled={isRenaming || isSelectionMode || isTouchMenu}>
        <ContextMenuTrigger
          render={<li />}
          data-group-card-id={group.id}
          data-bookshelf-item-key={`group:${group.id}`}
          data-selected={selected || undefined}
          {...dropTargetProps}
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
              onToggleSelect?.(event.shiftKey)
              return
            }
            onOpenGroup(group.id)
          }}
          className={cn(
            "group/card flex min-w-0 flex-col gap-1 transition-[opacity,transform] duration-200 ease-out",
            !isRenaming && "cursor-pointer",
            !isRenaming &&
              (isSelectionMode || Boolean(onDragPointerDown) || isTouchMenu) &&
              "select-none",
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
            <GroupCover
              previewBookIds={summary.previewBookIds}
              className={cn(
                "aspect-[5/7] w-full transition-[background-color,box-shadow,transform] duration-200 ease-[cubic-bezier(0.22,1,0.36,1)]",
                !isSelectionMode && "group-hover/card:bg-accent",
                "group-data-[drop-active=true]/card:scale-[1.04] group-data-[drop-active=true]/card:bg-accent group-data-[drop-active=true]/card:shadow-raised group-data-[drop-active=true]/card:ring-2 group-data-[drop-active=true]/card:ring-primary group-data-[drop-active=true]/card:ring-offset-2 group-data-[drop-active=true]/card:ring-offset-background",
                "group-data-[drop-invalid=true]/card:ring-2 group-data-[drop-invalid=true]/card:ring-destructive/60 group-data-[drop-invalid=true]/card:ring-offset-2 group-data-[drop-invalid=true]/card:ring-offset-background"
              )}
              gridClassName="transition-transform duration-200 group-data-[drop-active=true]/card:scale-[1.03]"
            />
            {!isRenaming && onToggleSelect && (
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
                  aria-label={t("local.group.select_item").replace(
                    "{name}",
                    group.name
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
            <form
              className="mt-1.5 flex flex-col gap-1"
              onSubmit={(event) => {
                event.preventDefault()
                handleRenameSubmit()
              }}
              onClick={(event) => event.stopPropagation()}
            >
              <Input
                autoFocus
                value={renameValue}
                onChange={(event) => setRenameValue(event.currentTarget.value)}
                aria-label={t("local.group.name")}
                aria-invalid={isRenameReservedPrefix || isRenameInvalidFormat}
                disabled={isRenamingPending}
                enterKeyHint="done"
                className="h-7 text-center"
                onFocus={(event) => event.currentTarget.select()}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing) return
                  if (event.key === "Enter") {
                    event.preventDefault()
                    handleRenameSubmit()
                  } else if (event.key === "Escape") {
                    event.preventDefault()
                    setRenaming(false)
                  }
                }}
                onBlur={() => {
                  if (!isRenamingPending) setRenaming(false)
                }}
              />
              {(isRenameReservedPrefix || isRenameInvalidFormat) && (
                <p role="alert" className="text-center text-xs text-destructive">
                  {isRenameReservedPrefix
                    ? t("local.common.validation.reserved_prefix").replace(
                        "{prefix}",
                        RESERVED_TEMP_NAME_PREFIX
                      )
                    : t("local.group.name_invalid")}
                </p>
              )}
            </form>
          ) : (
            <h2
              title={group.name}
              className="mt-1.5 line-clamp-3 text-center text-sm leading-snug font-medium wrap-break-word"
            >
              {group.name}
            </h2>
          )}
        </ContextMenuTrigger>
        <ContextMenuContent finalFocus={false}>
          <ContextMenuItem onClick={startRename}>
            <Pencil aria-hidden="true" />
            {t("local.group.rename")}
          </ContextMenuItem>
          <ContextMenuItem onClick={() => onRequestMove(group)}>
            <FolderInput aria-hidden="true" />
            {t("local.group.move")}
          </ContextMenuItem>
          {onRequestMerge && (
            <ContextMenuItem onClick={() => onRequestMerge(group)}>
              <GitMerge aria-hidden="true" />
              {t("local.group.merge.action")}
            </ContextMenuItem>
          )}
          <ContextMenuItem onClick={() => onRequestDissolve(group)}>
            <FolderOutput aria-hidden="true" />
            {t("local.group.dissolve")}
          </ContextMenuItem>
          <Separator className="my-1" />
          <ContextMenuItem
            variant="destructive"
            onClick={() => onRequestArchive(group)}
          >
            <Trash2 aria-hidden="true" />
            {t("local.group.delete")}
          </ContextMenuItem>
        </ContextMenuContent>
      </ContextMenu>
      <ActionSheet
        open={actionsOpen && isTouchMenu && !isSelectionMode}
        onOpenChange={setActionsOpen}
        title={group.name}
        items={[
          {
            key: "rename",
            label: t("local.group.rename"),
            icon: <Pencil aria-hidden="true" />,
            onSelect: startRename,
          },
          {
            key: "move",
            label: t("local.group.move"),
            icon: <FolderInput aria-hidden="true" />,
            onSelect: () => onRequestMove(group),
          },
          ...(onRequestMerge
            ? [
                {
                  key: "merge",
                  label: t("local.group.merge.action"),
                  icon: <GitMerge aria-hidden="true" />,
                  onSelect: () => onRequestMerge(group),
                },
              ]
            : []),
          {
            key: "dissolve",
            label: t("local.group.dissolve"),
            icon: <FolderOutput aria-hidden="true" />,
            onSelect: () => onRequestDissolve(group),
          },
          {
            key: "delete",
            label: t("local.group.delete"),
            icon: <Trash2 aria-hidden="true" />,
            destructive: true,
            onSelect: () => onRequestArchive(group),
          },
        ]}
      />
    </>
  )
}
