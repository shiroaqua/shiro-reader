import type { ReactNode } from "react"
import { useCallback, useState } from "react"
import {
  AlertTriangle,
  ChartNoAxesCombined,
  ChevronsUpDown,
  Clock,
  Cloud,
  HardDrive,
  LibraryBig,
  NotebookPen,
  RefreshCw,
  Settings,
  Trash,
} from "lucide-react"
import { readerBridge } from "@shiro/ui-shared/api/reader-bridge"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@shiro/ui-shared/components/ui/dropdown-menu"
import { StatusDot } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Separator } from "@shiro/ui-shared/components/ui/separator"
import {
  Sidebar,
  SidebarContent,
  SidebarFooter,
  SidebarGroup,
  SidebarHeader,
  SidebarMenu,
  SidebarMenuButton,
  SidebarMenuItem,
  SidebarProvider,
  SidebarTrigger,
} from "@shiro/ui-shared/components/ui/sidebar"
import { BrandMark } from "@shiro/ui-shared/components/brand-mark"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { BookshelfHeaderTitle } from "@shiro/ui-shared/features/books/bookshelf-header-title"
import { DesktopDropImportOverlay } from "../components/desktop-drop-import-overlay"
import { WindowControls } from "../components/window-controls"
import { ArchivedBookList } from "@shiro/ui-shared/features/books/archived-book-list"
import { assertBookSupportedInReader } from "@shiro/ui-shared/features/reader/workspace/book-launch"
import {
  SettingsDialog,
  type SettingsSection,
} from "@shiro/ui-shared/features/settings/settings-dialog"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type {
  Book,
  SyncConnectionState,
  WorkspaceBindingInfo,
} from "@shiro/ui-shared/lib/types"
import { useConflictInbox, useSyncStatus } from "@shiro/ui-shared/region"

function formatWorkspaceLabel(
  binding: WorkspaceBindingInfo,
  localOnlyLabel: string
): string {
  if (binding.mode === "unbound_local") return localOnlyLabel
  try {
    return new URL(binding.server_url).host || binding.server_url
  } catch {
    return binding.server_url
  }
}

function describeSyncConnection(connection: SyncConnectionState) {
  switch (connection.state) {
    case "offline_local_only":
      return {
        kind: "offline" as const,
        labelKey: "local.sync.status.offline_local_only" as const,
        dotClass: "bg-muted-foreground/60",
      }
    case "connecting":
    case "authenticating":
    case "catching_up":
    case "local_rebasing":
      return {
        kind: "replaying" as const,
        labelKey: `local.sync.status.${connection.state}` as const,
        dotClass:
          connection.state === "catching_up"
            ? "bg-info animate-pulse"
            : "bg-warning animate-pulse",
      }
    case "online_full_duplex":
      return connection.clock_drift_paused
        ? {
            kind: "clock_drift_paused" as const,
            labelKey: "local.sync.clock_drift_paused" as const,
            dotClass: "bg-destructive",
          }
        : {
            kind: "online" as const,
            labelKey: "local.sync.status.online_full_duplex" as const,
            dotClass: "bg-success",
          }
  }
}

export function DesktopDashboardScreen() {
  const { t } = useTranslation()
  const {
    bootstrap,
    workspaceBinding,
    syncStatus: runtimeSyncStatus,
    conflictInboxCount,
  } = useAppRuntime()
  const liveSyncStatus = useSyncStatus()
  const liveConflicts = useConflictInbox()
  const [activeMenu, setActiveMenu] = useState<string>("bookshelf")
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [bookSearch, setBookSearch] = useState("")
  const [currentGroupId, setCurrentGroupId] = useState<string | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [settingsSection, setSettingsSection] =
    useState<SettingsSection>("general")

  const openSettings = useCallback((section: SettingsSection = "general") => {
    setSettingsSection(section)
    setSettingsOpen(true)
  }, [])

  const syncMeta = describeSyncConnection(
    liveSyncStatus.connection.state !== "offline_local_only"
      ? liveSyncStatus.connection
      : runtimeSyncStatus.connection
  )
  const syncStatusLabel = t(syncMeta.labelKey)
  const effectiveConflictCount =
    liveConflicts.length > 0 ? liveConflicts.length : conflictInboxCount
  const workspaceLabel = formatWorkspaceLabel(
    workspaceBinding,
    t("local.sync.workspace.local_only")
  )
  const workspaceTitle = t("local.sync.workspace.current").replace(
    "{workspace}",
    workspaceLabel
  )
  const conflictLabel = t("local.conflict_inbox.count").replace(
    "{count}",
    String(effectiveConflictCount)
  )

  const openDesktopBook = useCallback(
    async (book: Book, newWindow: boolean) => {
      if (!assertBookSupportedInReader(book)) return
      try {
        await readerBridge.readerOpenBook({
          bookId: book.id,
          bookHash: book.file_hash,
          title: book.title,
          format: "EPUB",
          newWindow,
        })
      } catch {
        // Error notification handled by bridge / global error stream.
      }
    },
    []
  )

  const menus: DashboardMenu[] = [
    {
      id: "bookshelf",
      icon: <LibraryBig />,
      name: t("local.dashboard.bookshelf"),
      isActive: activeMenu === "bookshelf",
      dropRootTarget: activeMenu === "bookshelf",
      onSelect: () => {
        setActiveMenu("bookshelf")
        setCurrentGroupId(null)
      },
    },
    {
      id: "recent",
      icon: <Clock />,
      name: t("local.dashboard.recent"),
    },
    {
      id: "notes",
      icon: <NotebookPen />,
      name: t("local.dashboard.notes"),
    },
    {
      id: "statistics",
      icon: <ChartNoAxesCombined />,
      name: t("local.dashboard.statistics"),
    },
    {
      id: "archive",
      icon: <Trash />,
      name: t("local.dashboard.trash"),
      isActive: activeMenu === "archive",
      onSelect: () => {
        setActiveMenu("archive")
      },
    },
  ]

  const activeTitle =
    menus.find((item) => item.id === activeMenu)?.name ??
    t("local.dashboard.bookshelf")

  return (
    <SidebarProvider className="h-dvh overflow-hidden">
      <Sidebar collapsible="icon">
        <SidebarHeader>
          <div
            data-tauri-drag-region="deep"
            className="flex h-12 items-center gap-2.5 px-2 select-none group-data-[collapsible=icon]:px-0"
          >
            <BrandMark />
            <span className="truncate text-base font-semibold tracking-tight group-data-[collapsible=icon]:hidden">
              ShiroReader
            </span>
          </div>
        </SidebarHeader>
        <SidebarContent>
          <SidebarGroup>
            <SidebarMenu className="gap-1">
              {menus.map((item) => (
                <DashboardMenuItem key={item.id} item={item} />
              ))}
            </SidebarMenu>
          </SidebarGroup>
        </SidebarContent>

        <SidebarFooter className="pb-2">
          <UserProfileMenu
            title={workspaceLabel}
            isBoundRemote={workspaceBinding.mode === "bound_remote"}
            conflictCount={effectiveConflictCount}
            pendingRestart={bootstrap?.pendingRestart}
            onOpenSettings={openSettings}
          />
        </SidebarFooter>
      </Sidebar>
      <main className="flex min-h-0 min-w-0 flex-1 flex-col bg-background">
        <header
          data-tauri-drag-region="deep"
          className="group/header box-content flex h-14 shrink-0 items-center gap-3 border-b pr-2 pl-4 transition-colors select-none has-data-[slot=selection-bar]:bg-secondary"
        >
          <div className="flex min-w-0 items-center gap-2 group-has-data-[slot=selection-bar]/header:hidden">
            <SidebarTrigger />
            <Separator
              orientation="vertical"
              className="mx-1 data-vertical:h-4 data-vertical:self-center"
            />
            {activeMenu === "bookshelf" ? (
              <BookshelfHeaderTitle
                currentGroupId={currentGroupId}
                onSelectGroup={setCurrentGroupId}
                enableDropTarget
              />
            ) : (
              <h1 className="truncate text-lg font-semibold tracking-tight">
                {activeTitle}
              </h1>
            )}
          </div>
          <div
            ref={setHeaderOverlay}
            className="hidden min-w-0 flex-1 items-center group-has-data-[slot=selection-bar]/header:flex"
          />
          {activeMenu === "bookshelf" && (
            <BookSearch
              value={bookSearch}
              onChange={setBookSearch}
              groupId={currentGroupId}
            />
          )}
          {activeMenu !== "bookshelf" && (
            <div className="flex-1 group-has-data-[slot=selection-bar]/header:hidden" />
          )}
          <div className="flex shrink-0 items-center gap-1.5 group-has-data-[slot=selection-bar]/header:hidden">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              data-sync-state={syncMeta.kind}
              title={syncStatusLabel}
              aria-label={`${t("local.sync.status.label")}: ${syncStatusLabel}`}
              onClick={() => openSettings("sync")}
              className="h-8 gap-1.5 px-2 text-xs font-normal text-muted-foreground hover:text-foreground"
            >
              <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${syncMeta.dotClass}`} />
              {syncMeta.kind === "replaying" && (
                <RefreshCw aria-hidden="true" className="size-3 shrink-0 animate-spin" />
              )}
              {syncMeta.kind === "clock_drift_paused" && (
                <AlertTriangle aria-hidden="true" className="size-3 shrink-0 text-destructive" />
              )}
              <span className="hidden max-w-36 truncate lg:inline">{syncStatusLabel}</span>
            </Button>
            <Button
              type="button"
              variant="secondary"
              size="sm"
              title={workspaceTitle}
              aria-label={workspaceTitle}
              onClick={() => openSettings("sync")}
              className="h-8 gap-1.5 px-2.5 text-xs font-normal"
            >
              {workspaceBinding.mode === "bound_remote" ? (
                <Cloud aria-hidden="true" className="size-3.5 shrink-0" />
              ) : (
                <HardDrive aria-hidden="true" className="size-3.5 shrink-0" />
              )}
              <span className="max-w-28 truncate">{workspaceLabel}</span>
            </Button>
            {effectiveConflictCount > 0 && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                title={conflictLabel}
                aria-label={conflictLabel}
                onClick={() => openSettings("conflicts")}
                className="h-8 gap-1.5 border border-destructive/40 px-2 text-xs text-destructive hover:bg-destructive/10 hover:text-destructive"
              >
                <AlertTriangle aria-hidden="true" className="size-3.5 shrink-0" />
                <span className="inline-flex min-w-4 items-center justify-center rounded-full bg-destructive/15 px-1 text-2xs font-semibold text-destructive">
                  {effectiveConflictCount}
                </span>
              </Button>
            )}
          </div>
          <Separator
            orientation="vertical"
            className="data-vertical:h-4 data-vertical:self-center"
          />
          <WindowControls />
        </header>
        <div className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto overscroll-y-contain">
          {activeMenu === "bookshelf" && (
            <BookshelfBooks
              headerOverlay={headerOverlay}
              search={bookSearch}
              enableDrag
              onSearchChange={setBookSearch}
              currentGroupId={currentGroupId}
              onCurrentGroupIdChange={setCurrentGroupId}
              onOpenBook={(book) => {
                void openDesktopBook(book, false)
              }}
              onOpenBookInNewWindow={(book) => {
                void openDesktopBook(book, true)
              }}
            />
          )}
          {activeMenu === "archive" && <ArchivedBookList />}
        </div>
      </main>
      <SettingsDialog
        open={settingsOpen}
        onOpenChange={setSettingsOpen}
        initialSection={settingsSection}
      />
      <DesktopDropImportOverlay
        enabled={
          bootstrap?.canImportBooks === true && activeMenu === "bookshelf"
        }
      />
    </SidebarProvider>
  )
}

type DashboardMenu = {
  id: string
  name: string
  icon: ReactNode
  isActive?: boolean | undefined
  dropRootTarget?: boolean | undefined
  onSelect?: () => void
}

function DashboardMenuItem({ item }: { item: DashboardMenu }) {
  return (
    <SidebarMenuItem>
      <SidebarMenuButton
        tooltip={item.name}
        isActive={item.isActive}
        aria-current={item.isActive ? "page" : undefined}
        {...(item.dropRootTarget
          ? {
              "data-drop-group-target": "true",
              "data-drop-group-id": "",
              "data-drop-group-name": item.name,
              "data-drop-kind": "sidebar",
            }
          : {})}
        className={
          item.dropRootTarget
            ? "transition-[transform,background-color,box-shadow,color] duration-150 data-[drop-active=true]:bg-accent data-[drop-active=true]:text-accent-foreground data-[drop-active=true]:ring-2 data-[drop-active=true]:ring-primary"
            : undefined
        }
        onClick={item.onSelect}
      >
        {item.icon}
        <span>{item.name}</span>
      </SidebarMenuButton>
    </SidebarMenuItem>
  )
}

function UserProfileMenu({
  title,
  isBoundRemote,
  conflictCount,
  pendingRestart,
  onOpenSettings,
}: {
  title: string
  isBoundRemote: boolean
  conflictCount: number
  pendingRestart?: boolean | undefined
  onOpenSettings: (section?: SettingsSection) => void
}) {
  const { t } = useTranslation()

  return (
    <SidebarMenu>
      <SidebarMenuItem>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <SidebarMenuButton
                size="lg"
                className="data-popup-open:bg-sidebar-accent data-popup-open:text-sidebar-accent-foreground"
              />
            }
          >
            <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-secondary text-secondary-foreground">
              {isBoundRemote ? <Cloud className="size-4" /> : <HardDrive className="size-4" />}
            </div>
            <div className="grid flex-1 text-left text-sm leading-tight">
              <span className="truncate font-medium">{title}</span>
            </div>
            {pendingRestart && (
              <StatusDot
                tone="warning"
                title={t("local.dashboard.restart_pending")}
              />
            )}
            <ChevronsUpDown className="ml-auto size-4 text-muted-foreground" />
          </DropdownMenuTrigger>
          <DropdownMenuContent
            className="min-w-56"
            side="right"
            align="end"
            sideOffset={8}
          >
            <DropdownMenuGroup>
              <DropdownMenuItem onClick={() => onOpenSettings("sync")}>
                <Cloud />
                <span>{t("local.sync.workspace.title")}</span>
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => onOpenSettings("conflicts")}>
                <AlertTriangle />
                <span className="flex-1">{t("local.conflict_inbox.title")}</span>
                {conflictCount > 0 && (
                  <span className="inline-flex min-w-4 items-center justify-center rounded-full bg-destructive/15 px-1 text-2xs font-semibold text-destructive">
                    {conflictCount}
                  </span>
                )}
              </DropdownMenuItem>
              <DropdownMenuItem onClick={() => onOpenSettings("general")}>
                <Settings />
                <span>{t("local.dashboard.settings")}</span>
              </DropdownMenuItem>
            </DropdownMenuGroup>
          </DropdownMenuContent>
        </DropdownMenu>
      </SidebarMenuItem>
    </SidebarMenu>
  )
}
