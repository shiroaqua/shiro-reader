import { Check, Layers, Tag as TagIcon } from "lucide-react"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import type { TagTreeNode } from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

type TargetRow = { node: TagTreeNode; depth: number }

function flattenTargets(
  nodes: readonly TagTreeNode[],
  excluded: ReadonlySet<string>,
  depth = 0,
  rows: TargetRow[] = []
): TargetRow[] {
  for (const node of nodes) {
    if (excluded.has(node.id)) continue
    rows.push({ node, depth })
    flattenTargets(node.children, excluded, depth + 1, rows)
  }
  return rows
}

/** A ghost row; the current parent is shown selected (and is not a valid target). */
function targetClassName(current: boolean) {
  return cn(
    "h-10 w-full justify-start gap-2.5 rounded-md px-3 text-left font-normal pointer-coarse:h-11",
    current &&
      "bg-accent font-medium text-accent-foreground disabled:opacity-100"
  )
}

/**
 * Touch-friendly alternative to dragging: pick the new parent from a list.
 * `excluded` holds tags that cannot be a target (the tag's own subtree and
 * tags that are being deleted).
 */
export function MoveTagDialog({
  node,
  tree,
  excluded,
  labelFor,
  onSelect,
  onClose,
}: {
  node: TagTreeNode
  tree: readonly TagTreeNode[]
  excluded: ReadonlySet<string>
  labelFor: (tag: TagTreeNode) => string
  onSelect: (parentId: string | null) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const rows = flattenTargets(tree, excluded)

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
    >
      <DialogContent className="max-h-[min(32rem,calc(100dvh-2rem))] sm:max-w-sm">
        <DialogHeader>
          <DialogTitle className="wrap-break-word">
            {t("local.tag.move_title").replace("{name}", labelFor(node))}
          </DialogTitle>
        </DialogHeader>
        <ul className="-mx-1 flex min-h-0 flex-col gap-0.5 overflow-y-auto overscroll-contain px-1">
          <li>
            <Button
              type="button"
              variant="ghost"
              disabled={node.parent_id === null}
              className={targetClassName(node.parent_id === null)}
              onClick={() => onSelect(null)}
            >
              <Layers aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate">
                {t("local.tag.move_root")}
              </span>
              {node.parent_id === null && <Check aria-hidden="true" />}
            </Button>
          </li>
          {rows.map(({ node: target, depth }) => (
            <li key={target.id}>
              <Button
                type="button"
                variant="ghost"
                disabled={target.id === node.parent_id}
                style={{ paddingLeft: `${depth * 1.25 + 0.75}rem` }}
                className={targetClassName(target.id === node.parent_id)}
                onClick={() => onSelect(target.id)}
              >
                <TagIcon aria-hidden="true" />
                <span className="min-w-0 flex-1 truncate">
                  {labelFor(target)}
                </span>
                {target.id === node.parent_id && <Check aria-hidden="true" />}
              </Button>
            </li>
          ))}
        </ul>
        <DialogClose render={<Button variant="soft" />}>
          {t("local.common.cancel")}
        </DialogClose>
      </DialogContent>
    </Dialog>
  )
}
