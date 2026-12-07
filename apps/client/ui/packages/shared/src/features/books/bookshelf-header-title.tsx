import { useMemo } from "react"
import { ChevronRight } from "lucide-react"
import { cn } from "cn"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { getGroupPath } from "@shiro/ui-shared/lib/group-tree"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { useLibraryRegion } from "@shiro/ui-shared/region"

const BREADCRUMB_BUTTON_CLASS_NAME =
  "h-8 shrink-0 px-1.5 text-base text-muted-foreground pointer-coarse:h-8"

const BREADCRUMB_DROP_CLASS_NAME =
  "transition-[transform,background-color,box-shadow,color] duration-150 data-[drop-active=true]:scale-105 data-[drop-active=true]:bg-accent data-[drop-active=true]:text-accent-foreground data-[drop-active=true]:ring-2 data-[drop-active=true]:ring-primary data-[drop-invalid=true]:ring-2 data-[drop-invalid=true]:ring-destructive/60"

export function BookshelfHeaderTitle({
  currentGroupId,
  onSelectGroup,
  enableDropTarget = false,
}: {
  currentGroupId: string | null
  onSelectGroup: (groupId: string | null) => void
  enableDropTarget?: boolean | undefined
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

  const rootTitle = t("local.dashboard.bookshelf")

  return (
    <nav
      aria-label={t("local.group.breadcrumb_label")}
      className="flex min-w-0 items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
    >
      <Button
        type="button"
        variant="ghost"
        {...(enableDropTarget
          ? {
              "data-drop-group-target": "true",
              "data-drop-group-id": "",
              "data-drop-group-name": rootTitle,
              "data-drop-kind": "breadcrumb",
            }
          : {})}
        onClick={() => onSelectGroup(null)}
        className={cn(
          BREADCRUMB_BUTTON_CLASS_NAME,
          enableDropTarget && BREADCRUMB_DROP_CLASS_NAME
        )}
      >
        {rootTitle}
      </Button>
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
              <Button
                type="button"
                variant="ghost"
                {...(enableDropTarget
                  ? {
                      "data-drop-group-target": "true",
                      "data-drop-group-id": node.id,
                      "data-drop-group-name": node.name,
                      "data-drop-kind": "breadcrumb",
                    }
                  : {})}
                onClick={() => onSelectGroup(node.id)}
                className={cn(
                  BREADCRUMB_BUTTON_CLASS_NAME,
                  enableDropTarget && BREADCRUMB_DROP_CLASS_NAME,
                  "max-w-36"
                )}
              >
                <span className="truncate">{node.name}</span>
              </Button>
            )}
          </span>
        )
      })}
    </nav>
  )
}
