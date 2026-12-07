import type { CSSProperties } from "react"
import { Fragment, useEffect, useRef } from "react"
import {
  Bookmark,
  BookOpen,
  Copy,
  List,
  Maximize2,
  Minimize2,
  SlidersHorizontal,
  X,
} from "lucide-react"
import type {
  OtherReaderWindowSummary,
  ReaderWindowTabDto,
  TabDropPreviewEvent,
} from "@shiro/ui-shared/api/reader-bridge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@shiro/ui-shared/components/ui/context-menu"
import { Separator } from "@shiro/ui-shared/components/ui/separator"
import { Toggle } from "@shiro/ui-shared/components/ui/toggle"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import { WindowControls } from "../components/window-controls"
import { useTabDrag } from "./use-tab-drag"

export interface ReaderTabStripProps {
  readonly windowId: string
  readonly tabs: readonly ReaderWindowTabDto[]
  readonly activeTabId: string | null
  readonly otherWindows: readonly OtherReaderWindowSummary[]
  readonly canCrossWindowPointerHitTest: boolean
  readonly dropPreview: TabDropPreviewEvent | null
  readonly tocOpen: boolean
  readonly settingsOpen: boolean
  readonly zenMode: boolean
  readonly isBookmarked?: boolean | undefined
  readonly bookmarkDisabled?: boolean | undefined
  readonly onActivateTab: (tabId: string) => void
  readonly onReorderTabs: (tabIds: string[]) => void
  readonly onCloseTab: (tabId: string) => void
  readonly onCloseOtherTabs: (tabId: string) => void
  readonly onCloseRightTabs: (tabId: string) => void
  readonly onMoveTabToWindow: (tabId: string, targetWindowId: string) => void
  readonly onTearOffTab: (tabId: string) => void
  readonly onDragStart: (windowId: string, tabId: string) => void
  readonly onDragOver: (windowId: string, clientX: number, clientY: number) => void
  readonly onDragCommit: (windowId: string, clientX: number, clientY: number) => void
  readonly onDragCancel: (windowId: string) => void
  readonly onReportMetrics: (heightPx: number, dragWidthPx: number) => void
  readonly onToggleToc: () => void
  readonly onToggleBookmark?: (() => void) | undefined
  readonly onToggleSettings: () => void
  readonly onToggleZen: () => void
  readonly surfaceCssVars?: Readonly<Record<string, string>> | undefined
  readonly isDarkSurface?: boolean | undefined
  readonly onContextMenuOpenChange?: ((open: boolean) => void) | undefined
  readonly onCloseWindow?: (() => void) | undefined
}

export function ReaderTabStrip({
  windowId,
  tabs,
  activeTabId,
  otherWindows,
  canCrossWindowPointerHitTest,
  dropPreview,
  tocOpen,
  settingsOpen,
  zenMode,
  isBookmarked = false,
  bookmarkDisabled = false,
  onActivateTab,
  onReorderTabs,
  onCloseTab,
  onCloseOtherTabs,
  onCloseRightTabs,
  onMoveTabToWindow,
  onTearOffTab,
  onDragStart,
  onDragOver,
  onDragCommit,
  onDragCancel,
  onReportMetrics,
  onToggleToc,
  onToggleBookmark,
  onToggleSettings,
  onToggleZen,
  surfaceCssVars,
  isDarkSurface,
  onContextMenuOpenChange,
  onCloseWindow,
}: ReaderTabStripProps) {
  const { t } = useTranslation()
  const stripRef = useRef<HTMLDivElement | null>(null)
  const controlsRef = useRef<HTMLDivElement | null>(null)
  const tabsScrollRef = useRef<HTMLDivElement | null>(null)

  const {
    dragPhase,
    draggingTabId,
    orderedTabs,
    handleTabPointerDown,
    handlePointerMove,
    handlePointerUp,
    handlePointerCancel,
  } = useTabDrag({
    windowId,
    tabs,
    canCrossWindowPointerHitTest,
    stripRef,
    onActivateTab,
    onReorderTabs,
    onDragStart,
    onDragOver,
    onDragCommit,
    onDragCancel,
    onTearOffTab: (_wid, tabId) => onTearOffTab(tabId),
  })

  useEffect(() => {
    const stripEl = stripRef.current
    if (!stripEl) return

    const report = () => {
      const rect = stripEl.getBoundingClientRect()
      const tabsRect = tabsScrollRef.current?.getBoundingClientRect()
      const controlsWidth =
        controlsRef.current?.getBoundingClientRect().width ?? 0
      const height = rect.height > 0 ? rect.height : 42
      const rawDragWidth =
        tabsRect && tabsRect.width > 0 && tabsRect.right > rect.left
          ? tabsRect.right - rect.left
          : rect.width - controlsWidth - 16
      const dragWidth = Math.max(120, rawDragWidth)
      onReportMetrics(height, dragWidth)
    }

    report()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(report)
    observer.observe(stripEl)
    if (tabsScrollRef.current) observer.observe(tabsScrollRef.current)
    if (controlsRef.current) observer.observe(controlsRef.current)
    return () => observer.disconnect()
  }, [onReportMetrics])

  const previewInsertIndex =
    dropPreview && dropPreview.windowId === windowId
      ? dropPreview.insertIndex
      : null

  return (
    <header
      ref={stripRef}
      data-tauri-drag-region=""
      className="relative flex h-10 shrink-0 items-center justify-between gap-2 border-b border-sidebar-border bg-sidebar px-2 text-sidebar-foreground select-none"
    >
      <div
        ref={tabsScrollRef}
        role="tablist"
        aria-label={t("local.reader.tabs.label")}
        data-tauri-drag-region=""
        onWheel={(event) => {
          const el = tabsScrollRef.current
          if (!el || Math.abs(event.deltaY) < 1) return
          el.scrollLeft += event.deltaY
        }}
        className="flex h-full min-w-0 flex-1 items-center gap-1 overflow-x-auto [scrollbar-width:none]"
      >
        {orderedTabs.map((tab, index) => {
          const isActive = tab.tabId === activeTabId
          const isDragging = tab.tabId === draggingTabId
          const showPreviewBefore = previewInsertIndex === index

          return (
            <Fragment key={tab.tabId}>
              {showPreviewBefore && (
                <div
                  data-testid="reader-tab-drop-slot"
                  className="h-7 w-1 shrink-0 rounded-full bg-primary transition-all"
                />
              )}

              <ContextMenu onOpenChange={onContextMenuOpenChange}>
                <ContextMenuTrigger
                  render={
                    <div
                      role="tab"
                      tabIndex={0}
                      aria-selected={isActive}
                      data-reader-tab-id={tab.tabId}
                      onPointerDown={(event) =>
                        handleTabPointerDown(tab.tabId, event)
                      }
                      onMouseDown={(event) => {
                        // Suppress Windows WebView2 middle-click autoscroll icon before auxclick closes the tab.
                        if (event.button === 1) {
                          event.preventDefault()
                        }
                      }}
                      onPointerMove={handlePointerMove}
                      onPointerUp={handlePointerUp}
                      onPointerCancel={handlePointerCancel}
                      onAuxClick={(event) => {
                        if (event.button === 1) {
                          event.preventDefault()
                          onCloseTab(tab.tabId)
                        }
                      }}
                      onKeyDown={(event) => {
                        if (event.key === "Enter" || event.key === " ") {
                          event.preventDefault()
                          onActivateTab(tab.tabId)
                        }
                      }}
                      className={cn(
                        "group flex h-7 max-w-48 min-w-28 shrink-0 cursor-pointer items-center gap-1.5 rounded-md px-2 text-xs outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring/50",
                        isActive
                          ? "bg-accent font-medium text-accent-foreground"
                          : "text-muted-foreground hover:bg-foreground/5 hover:text-foreground",
                        isDragging &&
                          dragPhase !== "pending" &&
                          "opacity-60 ring-2 ring-primary/40"
                      )}
                    />
                  }
                >
                  <BookOpen
                    className="size-3.5 shrink-0 opacity-70"
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1 truncate">{tab.title}</span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    aria-label={`${t("local.reader.tabs.close")}: ${tab.title}`}
                    onPointerDown={(event) => event.stopPropagation()}
                    onClick={(event) => {
                      event.stopPropagation()
                      onCloseTab(tab.tabId)
                    }}
                    className="size-5 rounded-sm opacity-60 hover:bg-foreground/10 hover:text-current hover:opacity-100 pointer-coarse:size-5"
                  >
                    <X className="size-3" aria-hidden="true" />
                  </Button>
                </ContextMenuTrigger>

                <ContextMenuContent
                  style={
                    surfaceCssVars
                      ? {
                          ...(surfaceCssVars as CSSProperties),
                          colorScheme: isDarkSurface ? "dark" : "light",
                        }
                      : undefined
                  }
                  data-dark-surface={
                    isDarkSurface === undefined
                      ? undefined
                      : isDarkSurface
                        ? "true"
                        : "false"
                  }
                >
                  <ContextMenuItem
                    disabled={tabs.length <= 1}
                    onClick={() => onTearOffTab(tab.tabId)}
                  >
                    <Copy aria-hidden="true" />
                    {t("local.reader.tabs.move_new_window")}
                  </ContextMenuItem>
                  <Separator className="my-1" />
                  {otherWindows.length === 0 ? (
                    <ContextMenuItem disabled>
                      {t("local.reader.tabs.no_other_windows")}
                    </ContextMenuItem>
                  ) : (
                    otherWindows.map((other) => (
                      <ContextMenuItem
                        key={other.windowId}
                        onClick={() =>
                          onMoveTabToWindow(tab.tabId, other.windowId)
                        }
                      >
                        <span className="truncate">
                          {`${t("local.reader.tabs.move_to_window")}: ${other.activeTitle || other.windowId} (${other.tabCount})`}
                        </span>
                      </ContextMenuItem>
                    ))
                  )}
                  <Separator className="my-1" />
                  <ContextMenuItem onClick={() => onCloseTab(tab.tabId)}>
                    {t("local.reader.tabs.close")}
                  </ContextMenuItem>
                  <ContextMenuItem
                    disabled={tabs.length <= 1}
                    onClick={() => onCloseOtherTabs(tab.tabId)}
                  >
                    {t("local.reader.tabs.close_others")}
                  </ContextMenuItem>
                  <ContextMenuItem
                    disabled={index >= tabs.length - 1}
                    onClick={() => onCloseRightTabs(tab.tabId)}
                  >
                    {t("local.reader.tabs.close_right")}
                  </ContextMenuItem>
                </ContextMenuContent>
              </ContextMenu>
            </Fragment>
          )
        })}

        {previewInsertIndex !== null &&
          previewInsertIndex >= orderedTabs.length && (
            <div
              data-testid="reader-tab-drop-slot"
              className="h-7 w-1 shrink-0 rounded-full bg-primary transition-all"
            />
          )}

        <div
          data-tauri-drag-region=""
          data-testid="reader-tab-drag-spacer"
          className="h-full min-w-8 flex-1"
        />
      </div>

      {dragPhase === "tear_off_preview" && tabs.length > 1 && (
        <div
          data-testid="reader-tear-off-preview-banner"
          className="pointer-events-none absolute top-11 left-1/2 z-50 -translate-x-1/2 rounded-full bg-popover px-3 py-1 text-xs font-medium text-popover-foreground shadow-overlay"
        >
          {t("local.reader.tabs.tear_off_hint")}
        </div>
      )}

      <div
        ref={controlsRef}
        className="flex shrink-0 items-center gap-1"
      >
        <Toggle
          size="icon-sm"
          aria-label={t("local.reader.toc.title")}
          pressed={tocOpen}
          onPressedChange={onToggleToc}
        >
          <List aria-hidden="true" />
        </Toggle>
        <Toggle
          size="icon-sm"
          disabled={bookmarkDisabled}
          aria-label={
            isBookmarked
              ? t("local.reader.bookmark.remove")
              : t("local.reader.bookmark.add")
          }
          pressed={isBookmarked}
          onPressedChange={() => onToggleBookmark?.()}
        >
          <Bookmark
            aria-hidden="true"
            className={cn(isBookmarked && "fill-current")}
          />
        </Toggle>
        <Toggle
          size="icon-sm"
          aria-label={t("local.reader.settings.title")}
          pressed={settingsOpen}
          onPressedChange={onToggleSettings}
        >
          <SlidersHorizontal aria-hidden="true" />
        </Toggle>
        <Toggle
          size="icon-sm"
          aria-label={
            zenMode
              ? t("local.reader.chrome.zen_exit")
              : t("local.reader.chrome.zen_enter")
          }
          pressed={zenMode}
          onPressedChange={onToggleZen}
        >
          {zenMode ? (
            <Minimize2 aria-hidden="true" />
          ) : (
            <Maximize2 aria-hidden="true" />
          )}
        </Toggle>

        <Separator
          orientation="vertical"
          className="mx-1 bg-sidebar-border data-vertical:h-4 data-vertical:self-center"
        />

        <WindowControls onClose={onCloseWindow} />
      </div>
    </header>
  )
}
