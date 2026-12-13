import {
  useMemo,
  useState,
  type PointerEventHandler,
  type ReactNode,
} from "react"
import {
  ChevronRight,
  Hash,
  LoaderCircle,
  Plus,
  Search,
  Tags,
} from "lucide-react"
import { library } from "@shiro/ui-shared/api/library"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { Input } from "@shiro/ui-shared/components/ui/input"
import {
  Field,
  FieldDescription,
  Label,
} from "@shiro/ui-shared/components/ui/label"
import { NativeSelect } from "@shiro/ui-shared/components/ui/native-select"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { translateTagName, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { collectBranchIds, collectSubtreeIds } from "@shiro/ui-shared/lib/tag-tree"
import { filterTagTree } from "@shiro/ui-shared/lib/tag-filter"
import {
  VALUE_TYPES,
  isValidTagName,
  presetTagValueRule,
  valueTypeLabelKey,
  type ValueType,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type TagDefinitionInput,
  type TagTreeNode,
} from "@shiro/ui-shared/lib/types"
import { useLibraryRegion } from "@shiro/ui-shared/region"
import { cn } from "cn"
import {
  DEFAULT_TAG_COLOR,
  TagColorPopover,
} from "@shiro/ui-shared/features/tags/tag-color-picker"

/** The dialog grows with the tag list up to a cap; past that the list, not the dialog, scrolls. */
export const TAG_DIALOG_CONTENT_CLASS_NAME =
  "max-h-[min(32rem,calc(100dvh-2rem))] sm:max-w-lg"

/** Search and expand state over a visible tag tree. */
export function useTagTreeExpansion(visibleTree: TagTreeNode[]) {
  const branchIds = useMemo(() => collectBranchIds(visibleTree), [visibleTree])
  const [expandedIds, setExpanded] = useState<ReadonlySet<string> | null>(null)
  const expanded = useMemo(
    () => expandedIds ?? new Set(branchIds),
    [expandedIds, branchIds]
  )

  const resetExpanded = () => setExpanded(null)

  const toggleExpand = (id: string) =>
    setExpanded((current) => {
      const next = new Set(current ?? branchIds)
      if (!next.delete(id)) next.add(id)
      return next
    })

  const expand = (id: string) =>
    setExpanded((current) => new Set([...(current ?? branchIds), id]))

  return { expanded, toggleExpand, expand, resetExpanded }
}

const EMPTY_TAG_TREE: TagTreeNode[] = []

function mergePendingCreatedTags(
  nodes: readonly TagTreeNode[],
  pendingCreatedTags: ReadonlyMap<string, TagTreeNode>
): TagTreeNode[] {
  if (pendingCreatedTags.size === 0) {
    return nodes as TagTreeNode[]
  }
  const existingIds = new Set(nodes.flatMap(collectSubtreeIds))
  const pendingToInsert = [...pendingCreatedTags.values()].filter(
    (node) => !existingIds.has(node.id)
  )
  if (pendingToInsert.length === 0) {
    return nodes as TagTreeNode[]
  }
  const byId = new Map<string, TagTreeNode>()
  const cloneNodes = (items: readonly TagTreeNode[]): TagTreeNode[] =>
    items.map((node) => {
      const clone: TagTreeNode = { ...node, children: [] }
      byId.set(clone.id, clone)
      clone.children = cloneNodes(node.children)
      return clone
    })
  const cloned = cloneNodes(nodes)
  for (const pending of pendingToInsert) {
    const clone: TagTreeNode = { ...pending, children: [] }
    const parent = pending.parent_id ? byId.get(pending.parent_id) : undefined
    if (parent) {
      parent.children.push(clone)
    } else {
      cloned.push(clone)
    }
    byId.set(clone.id, clone)
  }
  return cloned
}

function applyOptimisticColors(
  nodes: readonly TagTreeNode[],
  optimisticColors: ReadonlyMap<string, string>
): TagTreeNode[] {
  if (optimisticColors.size === 0) {
    return nodes as TagTreeNode[]
  }
  return nodes.map((node) => {
    const override = optimisticColors.get(node.id)
    const children = applyOptimisticColors(node.children, optimisticColors)
    if (override === undefined && children === node.children) {
      return node
    }
    return {
      ...node,
      color: override ?? node.color,
      children,
    }
  })
}

/** Tag tree region subscription plus the search and expand state shared by the bind dialogs. */
export function useTagTreeView(
  optimisticColors?: ReadonlyMap<string, string> | undefined,
  pendingCreatedTags?: ReadonlyMap<string, TagTreeNode> | undefined
) {
  const { locale } = useTranslation()
  const tagTreeRegion = useLibraryRegion({ kind: "tag_tree" })
  const rawTree = tagTreeRegion.data ?? EMPTY_TAG_TREE
  const tree = useMemo(() => {
    const withPending =
      pendingCreatedTags && pendingCreatedTags.size > 0
        ? mergePendingCreatedTags(rawTree, pendingCreatedTags)
        : rawTree
    return optimisticColors && optimisticColors.size > 0
      ? applyOptimisticColors(withPending, optimisticColors)
      : withPending
  }, [rawTree, pendingCreatedTags, optimisticColors])
  const [query, setQueryState] = useState("")
  const visibleTree = useMemo(
    () => filterTagTree(tree, query, locale),
    [tree, query, locale]
  )
  const { expanded, toggleExpand, expand, resetExpanded } =
    useTagTreeExpansion(visibleTree)

  const setQuery = (next: string) => {
    setQueryState(next)
    // Re-expand every branch that still matches the new filter.
    resetExpanded()
  }

  return {
    tagTreeRegion,
    tree,
    isLoading: tagTreeRegion.isLoading,
    isReady: tagTreeRegion.isReady,
    query,
    setQuery,
    visibleTree,
    expanded,
    toggleExpand,
    expand,
  }
}

/** Three-column header: action on the left, centered title, action on the right. */
export function TagDialogHeader({
  title,
  start,
  end,
}: {
  title: string
  start?: ReactNode
  end?: ReactNode
}) {
  return (
    <DialogHeader className="grid-cols-[1fr_auto_1fr] items-center">
      <div className="justify-self-start">{start}</div>
      <DialogTitle className="text-center">{title}</DialogTitle>
      <div className="justify-self-end">{end}</div>
    </DialogHeader>
  )
}

/** Search field with the "define tag" button on its right. */
export function TagSearchBar({
  query,
  disabled,
  onQueryChange,
  onDefine,
}: {
  query: string
  disabled: boolean
  onQueryChange: (query: string) => void
  onDefine: () => void
}) {
  const { t } = useTranslation()
  return (
    <div className="flex items-center gap-2">
      <div className="relative min-w-0 flex-1">
        <Search
          aria-hidden="true"
          className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
        />
        <Input
          type="search"
          value={query}
          disabled={disabled}
          aria-label={t("local.tag.filter")}
          placeholder={t("local.tag.filter")}
          className="pl-8"
          onChange={(event) => onQueryChange(event.target.value)}
        />
      </div>
      <Button
        type="button"
        variant="soft"
        disabled={disabled}
        className="shrink-0"
        onClick={onDefine}
      >
        <Plus aria-hidden="true" />
        {t("local.tag.new")}
      </Button>
    </div>
  )
}

/**
 * The box that shows the tag tree, with loading, error, empty and no-match states.
 * `renderRow` draws one top-level node; rows render their own children via `TagTreeItem`.
 */
export function TagTreeBox({
  tree,
  visibleTree,
  isLoading,
  multiselectable,
  renderRow,
}: {
  tree: TagTreeNode[]
  visibleTree: TagTreeNode[]
  isLoading: boolean
  multiselectable: boolean
  renderRow: (node: TagTreeNode) => ReactNode
}) {
  const { t } = useTranslation()
  const boxClassName =
    "min-h-40 overflow-y-auto rounded-xl bg-muted/50 p-1.5"

  if (isLoading)
    return (
      <div
        role="status"
        aria-busy="true"
        className={cn(
          boxClassName,
          "flex items-center justify-center gap-2 text-sm text-muted-foreground"
        )}
      >
        <LoaderCircle aria-hidden="true" className="size-4 animate-spin" />
        {t("local.tag.loading")}
      </div>
    )

  if (tree.length === 0)
    return (
      <div
        role="status"
        className={cn(
          boxClassName,
          "flex flex-col items-center justify-center gap-2 px-6 py-8 text-center text-muted-foreground"
        )}
      >
        <span className="mb-1 flex size-14 items-center justify-center rounded-full bg-secondary text-secondary-foreground">
          <Tags aria-hidden="true" className="size-7" />
        </span>
        <p className="text-sm font-semibold text-foreground">
          {t("local.tag.empty")}
        </p>
        <p className="text-xs">{t("local.tag.empty_hint")}</p>
      </div>
    )

  return (
    <div className={boxClassName} data-tag-tree-root>
      {visibleTree.length === 0 && (
        <p
          role="status"
          className="py-6 text-center text-sm text-muted-foreground"
        >
          {t("local.tag.no_match")}
        </p>
      )}
      <ul
        role="tree"
        aria-multiselectable={multiselectable || undefined}
        aria-label={t("local.tag.list")}
      >
        {visibleTree.map(renderRow)}
      </ul>
    </div>
  )
}

/** One tree item: indent, expand toggle, the row content, then its children when expanded. */
export function TagTreeItem({
  node,
  depth,
  expanded,
  disabled,
  selected,
  onToggleExpand,
  onPointerDown,
  children,
  renderChild,
}: {
  node: TagTreeNode
  depth: number
  expanded: ReadonlySet<string>
  disabled: boolean
  selected?: boolean
  onToggleExpand: (id: string) => void
  onPointerDown?: PointerEventHandler<HTMLDivElement>
  children: ReactNode
  renderChild: (child: TagTreeNode) => ReactNode
}) {
  const { t } = useTranslation()
  const hasChildren = node.children.length > 0
  const isOpen = hasChildren && expanded.has(node.id)

  return (
    <li
      role="treeitem"
      aria-selected={selected}
      aria-expanded={hasChildren ? isOpen : undefined}
    >
      <div
        data-tag-id={node.id}
        onPointerDown={onPointerDown}
        style={{ paddingLeft: `${depth * 1.25 + 0.25}rem` }}
        className="group/row flex min-h-9 items-center gap-1 rounded-md pr-1 transition-colors focus-within:bg-accent/60 hover:bg-accent/60"
      >
        {hasChildren ? (
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={t(isOpen ? "local.tag.collapse" : "local.tag.expand")}
            disabled={disabled}
            onClick={() => onToggleExpand(node.id)}
          >
            <ChevronRight
              aria-hidden="true"
              className={cn("transition-transform", isOpen && "rotate-90")}
            />
          </Button>
        ) : (
          <span aria-hidden="true" className="size-6 shrink-0" />
        )}
        {children}
      </div>
      {isOpen && <ul role="group">{node.children.map(renderChild)}</ul>}
    </li>
  )
}

export function CreateTagDialog({
  parentId,
  onClose,
  onStage,
  onCreated,
}: {
  parentId: string | null
  onClose: () => void
  onStage?: ((definition: TagDefinitionInput) => void) | undefined
  onCreated?: ((tagId: string, definition: TagDefinitionInput) => void) | undefined
}) {
  const { locale, t } = useTranslation()
  const [name, setName] = useState("")
  const [valueType, setValueType] = useState<ValueType>("none")
  const [color, setColor] = useState(DEFAULT_TAG_COLOR)
  const [isCreating, setIsCreating] = useState(false)
  const trimmedName = name.trim()
  const isReservedPrefix = trimmedName.startsWith(RESERVED_TEMP_NAME_PREFIX)
  const isNameInvalid = trimmedName !== "" && !isValidTagName(trimmedName)
  const canSubmit = trimmedName !== "" && !isNameInvalid && !isCreating

  const submit = async () => {
    if (!canSubmit) return
    const tagId = createCommandId()
    const definition: TagDefinitionInput = {
      id: tagId,
      name: trimmedName,
      parent_id: parentId,
      color,
      value_rule: presetTagValueRule(valueType),
    }
    if (onStage) {
      onStage(definition)
      onClose()
      return
    }
    setIsCreating(true)
    try {
      const commandId = createCommandId()
      await library.tag.define(definition, commandId)
      onCreated?.(tagId, definition)
      onClose()
    } catch {
      // Error notification handled by global shiro://error stream.
    } finally {
      setIsCreating(false)
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open && !isCreating) onClose()
      }}
    >
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {t(parentId ? "local.tag.new_child" : "local.tag.new")}
          </DialogTitle>
        </DialogHeader>
        <div className="grid gap-4">
          <Label className="grid items-stretch gap-1.5">
            {t("local.tag.name")}
            <Input
              autoFocus
              value={name}
              disabled={isCreating}
              aria-invalid={isNameInvalid || undefined}
              placeholder={t("local.tag.name_placeholder")}
              onChange={(event) => setName(event.target.value)}
              onKeyDown={(event) => {
                if (event.nativeEvent.isComposing) return
                if (event.key === "Enter") {
                  event.preventDefault()
                  void submit()
                }
              }}
            />
            {isNameInvalid && (
              <span className="text-xs font-normal text-destructive">
                {isReservedPrefix
                  ? translateTagName(
                      "tags.validation.reserved_prefix",
                      locale
                    ).replace("{prefix}", RESERVED_TEMP_NAME_PREFIX)
                  : t("local.tag.name_format")}
              </span>
            )}
          </Label>
          <Field>
            <span className="text-sm font-medium">{t("local.tag.color")}</span>
            <TagColorPopover
              color={color}
              disabled={isCreating}
              onSelect={setColor}
              trigger={
                <Button
                  type="button"
                  variant="soft"
                  aria-label={t("local.tag.color.choose")}
                  disabled={isCreating}
                  className="w-full justify-start gap-2 px-3 font-normal"
                >
                  {/* The icon is drawn in the tag's own (user data) color. */}
                  <Hash aria-hidden="true" style={{ color }} />
                  <span className="font-mono text-xs tracking-wide text-muted-foreground uppercase">
                    {color}
                  </span>
                </Button>
              }
            />
          </Field>
          <Field>
            <span className="text-sm font-medium">
              {t("local.tag.value")}
            </span>
            <NativeSelect
              value={valueType}
              aria-label={t("local.tag.value")}
              disabled={isCreating}
              onChange={(event) =>
                setValueType(event.target.value as ValueType)
              }
            >
              {VALUE_TYPES.map((type) => (
                <option key={type} value={type}>
                  {t(valueTypeLabelKey(type))}
                </option>
              ))}
            </NativeSelect>
            <FieldDescription>
              {translateTagName("tags.rule.immutable_hint", locale)}
            </FieldDescription>
          </Field>
        </div>
        <DialogFooter>
          <DialogClose
            disabled={isCreating}
            render={<Button variant="soft" />}
          >
            {t("local.common.cancel")}
          </DialogClose>
          <Button
            disabled={!canSubmit}
            aria-busy={isCreating}
            onClick={() => {
              void submit()
            }}
          >
            {isCreating && (
              <LoaderCircle aria-hidden="true" className="animate-spin" />
            )}
            {t("local.tag.create")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
