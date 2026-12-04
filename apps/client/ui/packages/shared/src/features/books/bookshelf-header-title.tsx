import { useMemo } from "react"
import { ChevronRight } from "lucide-react"
import { getGroupPath } from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { useLibraryRegion } from "@shiro/ui-shared/region"

export function BookshelfHeaderTitle({
  currentGroupId,
  onSelectGroup,
}: {
  currentGroupId: string | null
  onSelectGroup: (groupId: string | null) => void
}) {
  const { t } = useTranslation()
  const groupTreeRegion = useLibraryRegion(
    currentGroupId !== null ? { kind: "group_tree" } : null
  )

  const path = useMemo(() => {
    if (currentGroupId === null || !groupTreeRegion.data) return []
    return getGroupPath(groupTreeRegion.data, currentGroupId)
  }, [currentGroupId, groupTreeRegion.data])

  if (path.length === 0) {
    return (
      <h1 className="truncate text-base font-semibold tracking-tight">
        {t("local.dashboard.bookshelf")}
      </h1>
    )
  }

  return (
    <nav
      aria-label={t("local.group.breadcrumb_label")}
      className="flex min-w-0 items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
    >
      <button
        type="button"
        data-drop-group-target="true"
        data-drop-group-id=""
        onClick={() => onSelectGroup(null)}
        className="inline-flex h-8 shrink-0 cursor-pointer items-center rounded-md px-1.5 text-base font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none data-[drop-active=true]:bg-primary/10 data-[drop-active=true]:text-primary data-[drop-active=true]:ring-2 data-[drop-active=true]:ring-primary"
      >
        {t("local.dashboard.bookshelf")}
      </button>
      {path.map((node, index) => {
        const isLast = index === path.length - 1
        return (
          <span key={node.id} className="inline-flex min-w-0 items-center gap-1">
            <ChevronRight
              aria-hidden="true"
              className="size-4 shrink-0 text-muted-foreground/70"
            />
            {isLast ? (
              <h1
                aria-current="page"
                title={node.name}
                className="min-w-0 truncate px-1 text-base font-semibold tracking-tight text-foreground"
              >
                {node.name}
              </h1>
            ) : (
              <button
                type="button"
                data-drop-group-target="true"
                data-drop-group-id={node.id}
                onClick={() => onSelectGroup(node.id)}
                className="inline-flex h-8 max-w-36 shrink-0 cursor-pointer items-center rounded-md px-1.5 text-base font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none data-[drop-active=true]:bg-primary/10 data-[drop-active=true]:text-primary data-[drop-active=true]:ring-2 data-[drop-active=true]:ring-primary"
              >
                <span className="truncate">{node.name}</span>
              </button>
            )}
          </span>
        )
      })}
    </nav>
  )
}
