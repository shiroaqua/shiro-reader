import type { ReactNode } from "react"
import { useCallback, useState } from "react"
import {
  ChartNoAxesCombined,
  ChevronsUpDown,
  Clock,
  HardDrive,
  LibraryBig,
  NotebookPen,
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
import { SettingsDialog } from "@shiro/ui-shared/features/settings/settings-dialog"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { Book } from "@shiro/ui-shared/lib/types"

export function DesktopDashboardScreen() {
  const { t } = useTranslation()
  const { bootstrap } = useAppRuntime()
  const [activeMenu, setActiveMenu] = useState<string>("bookshelf")
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [bookSearch, setBookSearch] = useState("")
  const [currentGroupId, setCurrentGroupId] = useState<string | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)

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
            title={t("local.dashboard.local_library")}
            pendingRestart={bootstrap?.pendingRestart}
            onOpenSettings={() => setSettingsOpen(true)}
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
      <SettingsDialog open={settingsOpen} onOpenChange={setSettingsOpen} />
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
  pendingRestart,
  onOpenSettings,
}: {
  title: string
  pendingRestart?: boolean | undefined
  onOpenSettings: () => void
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
              <HardDrive className="size-4" />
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
              <DropdownMenuItem onClick={onOpenSettings}>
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
