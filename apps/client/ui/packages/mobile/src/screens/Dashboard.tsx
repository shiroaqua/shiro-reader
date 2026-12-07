import type { ReactNode } from "react"
import { useState } from "react"
import {
  ArrowLeft,
  ChartNoAxesCombined,
  Clock,
  EllipsisVertical,
  LibraryBig,
  ListTodo,
  NotebookPen,
  Search,
  Settings,
  Trash,
} from "lucide-react"
import { Badge, StatusDot } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@shiro/ui-shared/components/ui/dropdown-menu"
import { Separator } from "@shiro/ui-shared/components/ui/separator"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { BookSearch } from "@shiro/ui-shared/features/books/book-search"
import {
  openMobileImportPanel,
  useBookImportState,
} from "@shiro/ui-shared/features/books/book-import-store"
import { BookshelfBooks } from "@shiro/ui-shared/features/books/bookshelf-books"
import { BookshelfHeaderTitle } from "@shiro/ui-shared/features/books/bookshelf-header-title"
import { ArchivedBookList } from "@shiro/ui-shared/features/books/archived-book-list"
import { SettingsDialog } from "@shiro/ui-shared/features/settings/settings-dialog"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import { BACK_PRIORITY } from "@shiro/ui-shared/lib/back-navigation"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { mobileReaderStore } from "../reader/mobile-reader-store"
import { cn } from "cn"

export function MobileDashboardScreen() {
  const { t } = useTranslation()
  const { bootstrap } = useAppRuntime()
  const { importQueue } = useBookImportState()
  const [activeMenu, setActiveMenu] = useState<string>("bookshelf")
  const [headerOverlay, setHeaderOverlay] = useState<HTMLDivElement | null>(
    null
  )
  const [bookSearch, setBookSearch] = useState("")
  const [currentGroupId, setCurrentGroupId] = useState<string | null>(null)
  const [settingsOpen, setSettingsOpen] = useState(false)
  const [searchOpen, setSearchOpen] = useState(false)

  const searching = searchOpen && activeMenu === "bookshelf"
  useBackHandler(searching, BACK_PRIORITY.search, () => setSearchOpen(false))
  useBackHandler(activeMenu !== "bookshelf", BACK_PRIORITY.navigation, () =>
    setActiveMenu("bookshelf")
  )

  const menus: MobileMenu[] = [
    {
      id: "bookshelf",
      icon: <LibraryBig />,
      name: t("local.dashboard.bookshelf"),
      isActive: activeMenu === "bookshelf",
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
    <div className="flex h-dvh flex-col overflow-hidden bg-background">
      <header className="group/header box-content flex h-14 shrink-0 items-center gap-2 border-b pt-[env(safe-area-inset-top)] pr-[max(1rem,env(safe-area-inset-right))] pl-[max(1rem,env(safe-area-inset-left))] transition-colors has-data-[slot=selection-bar]:bg-secondary">
        {searching ? (
          <div className="flex min-w-0 flex-1 items-center gap-1 group-has-data-[slot=selection-bar]/header:hidden">
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("local.common.back")}
              onClick={() => setSearchOpen(false)}
            >
              <ArrowLeft aria-hidden="true" />
            </Button>
            <BookSearch
              value={bookSearch}
              onChange={setBookSearch}
              groupId={currentGroupId}
              autoFocus
              fullWidth
            />
          </div>
        ) : (
          <div className="flex min-w-0 flex-1 items-center gap-2 group-has-data-[slot=selection-bar]/header:hidden">
            {activeMenu === "bookshelf" ? (
              <BookshelfHeaderTitle
                currentGroupId={currentGroupId}
                onSelectGroup={setCurrentGroupId}
                enableDropTarget={false}
              />
            ) : (
              <h1 className="truncate text-base font-semibold tracking-tight">
                {activeTitle}
              </h1>
            )}
          </div>
        )}
        <div
          ref={setHeaderOverlay}
          className="hidden min-w-0 flex-1 items-center group-has-data-[slot=selection-bar]/header:flex"
        />
        {!searching && (
          <div className="flex shrink-0 items-center gap-1 group-has-data-[slot=selection-bar]/header:hidden">
            {activeMenu === "bookshelf" && (
              <Button
                type="button"
                variant="ghost"
                size="icon"
                className="relative"
                aria-label={t("local.dashboard.search")}
                onClick={() => setSearchOpen(true)}
              >
                <Search aria-hidden="true" />
                {bookSearch !== "" && (
                  <StatusDot
                    aria-hidden="true"
                    tone="primary"
                    className="absolute top-2 right-2"
                  />
                )}
              </Button>
            )}
            <MobileAccountMenu
              title={t("local.dashboard.local_library")}
              pendingRestart={bootstrap?.pendingRestart}
              canImportBooks={bootstrap?.canImportBooks === true}
              importRemaining={importQueue.stats.remaining}
              importFailed={importQueue.stats.failed}
              onOpenTasks={openMobileImportPanel}
              onOpenSettings={() => setSettingsOpen(true)}
            />
          </div>
        )}
      </header>
      <div className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto overscroll-y-contain pl-[env(safe-area-inset-left)] pr-[env(safe-area-inset-right)]">
        {activeMenu === "bookshelf" && (
          <BookshelfBooks
            headerOverlay={headerOverlay}
            search={bookSearch}
            enableDrag={false}
            onSearchChange={setBookSearch}
            currentGroupId={currentGroupId}
            onCurrentGroupIdChange={setCurrentGroupId}
            onSearchTag={(query) => {
              setBookSearch(query)
              setSearchOpen(true)
            }}
            onOpenBook={(book) => {
              mobileReaderStore.openBook(book)
            }}
            onBooksArchived={(ids) => {
              mobileReaderStore.evictBookIds(ids)
            }}
          />
        )}
        {activeMenu === "archive" && (
          <ArchivedBookList
            onBooksPurged={(ids) => {
              mobileReaderStore.evictBookIds(ids)
            }}
          />
        )}
      </div>
      <MobileNav menus={menus} label={t("local.dashboard.navigation")} />
      <SettingsDialog open={settingsOpen} onOpenChange={setSettingsOpen} />
    </div>
  )
}

type MobileMenu = {
  id: string
  name: string
  icon: ReactNode
  isActive?: boolean | undefined
  onSelect?: () => void
}

function MobileAccountMenu({
  title,
  pendingRestart,
  canImportBooks,
  importRemaining,
  importFailed,
  onOpenTasks,
  onOpenSettings,
}: {
  title: string
  pendingRestart?: boolean | undefined
  canImportBooks: boolean
  importRemaining: number
  importFailed: number
  onOpenTasks: () => void
  onOpenSettings: () => void
}) {
  const { t } = useTranslation()

  const triggerDotTone = pendingRestart
    ? "warning"
    : importFailed > 0
      ? "destructive"
      : importRemaining > 0
        ? "primary"
        : null

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            variant="ghost"
            size="icon"
            className="relative"
            aria-label={t("local.dashboard.more")}
          />
        }
      >
        <EllipsisVertical aria-hidden="true" />
        {triggerDotTone && (
          <StatusDot
            aria-hidden="true"
            tone={triggerDotTone}
            className="absolute top-2 right-2"
          />
        )}
      </DropdownMenuTrigger>
      <DropdownMenuContent className="min-w-56" align="end" sideOffset={4}>
        <div className="grid gap-0.5 px-2 py-1.5">
          <span className="truncate text-sm font-medium">{title}</span>
          {pendingRestart && (
            <span className="text-xs text-warning">
              {t("local.dashboard.restart_pending")}
            </span>
          )}
        </div>
        <Separator className="my-1" />
        <DropdownMenuGroup>
          {canImportBooks && (
            <DropdownMenuItem onClick={onOpenTasks}>
              <ListTodo />
              <span className="flex-1">{t("local.dashboard.tasks")}</span>
              {importRemaining > 0 && (
                <Badge
                  data-import-menu-remaining=""
                  variant="solid"
                  size="sm"
                >
                  {importRemaining}
                </Badge>
              )}
              {importFailed > 0 && (
                <Badge
                  data-import-menu-failed=""
                  variant="destructive"
                  size="sm"
                >
                  {importFailed}
                </Badge>
              )}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onClick={onOpenSettings}>
            <Settings />
            <span>{t("local.dashboard.settings")}</span>
          </DropdownMenuItem>
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

function MobileNav({
  menus,
  label,
}: {
  menus: MobileMenu[]
  label: string
}) {
  return (
    <nav
      aria-label={label}
      className="flex shrink-0 bg-sidebar pr-[env(safe-area-inset-right)] pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)]"
    >
      {menus.map((item) => (
        <Button
          key={item.id}
          type="button"
          variant="ghost"
          aria-current={item.isActive ? "page" : undefined}
          onClick={item.onSelect}
          className={cn(
            "h-16 min-w-0 flex-1 flex-col gap-1 rounded-none px-1 text-2xs font-medium hover:bg-transparent pointer-coarse:h-16 [&_svg:not([class*='size-'])]:size-5",
            item.isActive
              ? "text-accent-foreground hover:text-accent-foreground"
              : "text-muted-foreground hover:text-foreground"
          )}
        >
          <span
            className={cn(
              "flex h-7 w-14 items-center justify-center rounded-full transition-colors",
              item.isActive && "bg-accent"
            )}
          >
            {item.icon}
          </span>
          <span className="max-w-full truncate">{item.name}</span>
        </Button>
      ))}
    </nav>
  )
}
