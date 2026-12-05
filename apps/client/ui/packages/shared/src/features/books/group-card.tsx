import { useState, type PointerEvent as ReactPointerEvent } from "react"
import {
  FolderInput,
  FolderOutput,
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
import { GroupCover } from "@shiro/ui-shared/features/books/group-cover"
import { useLongPress } from "@shiro/ui-shared/hooks/use-long-press"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import type { GroupSummary } from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { GroupTreeNode } from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

export function GroupCard({
  group,
  summary,
  isSelectionMode,
  isDragged = false,
  onOpenGroup,
  onRequestMove,
  onRequestDissolve,
  onRequestArchive,
  onDragPointerDown,
  consumeDragClick,
}: {
  group: GroupTreeNode
  summary: GroupSummary
  isSelectionMode: boolean
  isDragged?: boolean | undefined
  onOpenGroup: (groupId: string) => void
  onRequestMove: (group: GroupTreeNode) => void
  onRequestDissolve: (group: GroupTreeNode) => void
  onRequestArchive: (group: GroupTreeNode) => void
  onDragPointerDown?: ((event: ReactPointerEvent<HTMLElement>) => void) | undefined
  consumeDragClick?: (() => boolean) | undefined
}) {
  const { t } = useTranslation()
  const [renaming, setRenaming] = useState(false)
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
  const longPress = useLongPress(() => {
    setActionsOpen(true)
  }, isTouchMenu && !isSelectionMode && !isRenaming)

  const submitRename = async (value: string) => {
    const nextName = value.trim()
    if (nextName === "" || nextName === group.name) {
      setRenaming(false)
      return
    }
    if (isRenamingPending) return
    setIsRenamingPending(true)
    try {
      await library.group.rename(group.id, nextName)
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

  return (
    <>
      <ContextMenu disabled={isRenaming || isSelectionMode || isTouchMenu}>
        <ContextMenuTrigger
          render={<li />}
          data-group-card-id={group.id}
          data-drop-group-target="true"
          data-drop-group-id={group.id}
          onContextMenu={(event) => {
            if (isTouchMenu) event.preventDefault()
          }}
          {...longPress.handlers}
          onPointerDown={(event) => {
            longPress.handlers.onPointerDown(event)
            onDragPointerDown?.(event)
          }}
          onClick={() => {
            if (longPress.consumeClick()) return
            if (consumeDragClick?.()) return
            if (isRenaming || isSelectionMode) return
            onOpenGroup(group.id)
          }}
          className={cn(
            "group/card flex min-w-0 flex-col gap-1 transition-opacity",
            !isSelectionMode && !isRenaming && "cursor-pointer",
            isTouchMenu && "[-webkit-touch-callout:none] select-none",
            isDragged && "opacity-40"
          )}
        >
          <GroupCover
            previewBookIds={summary.previewBookIds}
            className={cn(
              "aspect-[5/7] w-full shadow-sm transition-all duration-200",
              !isSelectionMode &&
                "group-hover/card:shadow-lg group-hover/card:shadow-black/[0.08]",
              "group-data-[drop-active=true]/card:scale-[1.02] group-data-[drop-active=true]/card:border-primary group-data-[drop-active=true]/card:bg-primary/10 group-data-[drop-active=true]/card:ring-2 group-data-[drop-active=true]/card:ring-primary group-data-[drop-active=true]/card:ring-offset-2 group-data-[drop-active=true]/card:ring-offset-background"
            )}
          />
          {isRenaming ? (
            <Input
              autoFocus
              defaultValue={group.name}
              aria-label={t("local.group.name")}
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
              title={group.name}
              className="mt-1.5 line-clamp-3 text-center text-sm leading-snug font-medium wrap-break-word"
            >
              {group.name}
            </h2>
          )}
        </ContextMenuTrigger>
        <ContextMenuContent finalFocus={false}>
          <ContextMenuItem onClick={() => setRenaming(true)}>
            <Pencil aria-hidden="true" />
            {t("local.group.rename")}
          </ContextMenuItem>
          <ContextMenuItem onClick={() => onRequestMove(group)}>
            <FolderInput aria-hidden="true" />
            {t("local.group.move")}
          </ContextMenuItem>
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
            onSelect: () => setRenaming(true),
          },
          {
            key: "move",
            label: t("local.group.move"),
            icon: <FolderInput aria-hidden="true" />,
            onSelect: () => onRequestMove(group),
          },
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
