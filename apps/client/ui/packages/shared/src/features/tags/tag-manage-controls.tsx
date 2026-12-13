import {
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react"
import { FolderInput, Lock, Pencil, Plus, Trash2, Undo2 } from "lucide-react"
import { TagColorName } from "@shiro/ui-shared/features/tags/tag-color-picker"
import { TagTreeItem } from "@shiro/ui-shared/features/tags/tag-dialog-parts"
import { extractTagSplitSuffix } from "@shiro/ui-shared/features/tags/tag-manage-model"
import {
  AlertDialog,
  AlertDialogClose,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@shiro/ui-shared/components/ui/alert-dialog"
import { Badge } from "@shiro/ui-shared/components/ui/badge"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Checkbox } from "@shiro/ui-shared/components/ui/checkbox"
import { Input } from "@shiro/ui-shared/components/ui/input"
import { Label } from "@shiro/ui-shared/components/ui/label"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import { notifyLocalError } from "@shiro/ui-shared/lib/error-notifications"
import { translateTagName, useTranslation } from "@shiro/ui-shared/lib/i18n"
import {
  inferTagValueType,
  isValidTagName,
  resolveTagValueRule,
  valueTypeLabelKey,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type TagTreeNode,
  type TagValueRule,
  type UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"
import { cn } from "cn"

function formatTagValueRuleLabel(
  rule: TagValueRule,
  locale: ReturnType<typeof useTranslation>["locale"],
  t: ReturnType<typeof useTranslation>["t"]
): string {
  if (rule.kind === "flag_only") {
    return translateTagName("tags.rule.none", locale)
  }
  if (rule.kind === "free_text") {
    return translateTagName("tags.rule.free_text", locale)
  }
  const inferred = inferTagValueType(rule)
  if (inferred === "number") {
    return translateTagName("tags.rule.numeric", locale)
  }
  return t(valueTypeLabelKey(inferred))
}

export function ManageTreeRow({
  node,
  depth,
  expanded,
  selected,
  pendingRename,
  pendingRecolor,
  pendingMove,
  pendingDelete,
  pendingCreate,
  coveredByCascade,
  disabled,
  dragging,
  onToggleExpand,
  onToggleSelect,
  onStageRename,
  onStageRecolor,
  onPointerDown,
  onRestoreDelete,
  onAddChild,
  onMove,
  onDelete,
  renderChild,
}: {
  node: TagTreeNode
  depth: number
  expanded: ReadonlySet<string>
  selected: ReadonlySet<string>
  pendingRename: string | undefined
  pendingRecolor: string | undefined
  pendingMove: boolean
  pendingDelete: boolean
  pendingCreate: boolean
  coveredByCascade: boolean
  disabled: boolean
  dragging: boolean
  onToggleExpand: (id: string) => void
  onToggleSelect: (node: TagTreeNode, checked: boolean) => void
  onStageRename: (id: string, name: string) => void
  onStageRecolor: (id: string, color: string) => void
  onPointerDown: (event: ReactPointerEvent<HTMLDivElement>) => void
  onRestoreDelete: (id: string) => void
  onAddChild: (node: TagTreeNode) => void
  onMove: (node: TagTreeNode) => void
  onDelete: (node: TagTreeNode) => void
  renderChild: (child: TagTreeNode) => ReactNode
}) {
  const { locale, t } = useTranslation()
  const [renaming, setRenaming] = useState(false)
  // Dragging needs a mouse; on touch screens a "move to" picker replaces it.
  const isTouch = useIsTouch()
  const checked = selected.has(node.id)
  const isPendingDeletion = pendingDelete || coveredByCascade
  const effectiveName = pendingRename ?? node.name
  const displayName = translateTagName(effectiveName, locale)
  const splitSuffix = extractTagSplitSuffix(effectiveName)
  const splitSuffixHint =
    splitSuffix !== null
      ? translateTagName("tags.split_suffix_hint", locale).replace(
          "{suffix}",
          splitSuffix
        )
      : null
  const valueRule = resolveTagValueRule(node)
  const valueRuleLabel = formatTagValueRuleLabel(valueRule, locale, t)
  const ruleImmutableHint = translateTagName(
    "tags.rule.immutable_hint",
    locale
  )

  return (
    <TagTreeItem
      node={node}
      depth={depth}
      expanded={expanded}
      disabled={disabled}
      selected={checked}
      onToggleExpand={onToggleExpand}
      onPointerDown={onPointerDown}
      renderChild={renderChild}
    >
      {renaming ? (
        <RenameTagInput
          initialName={effectiveName}
          disabled={disabled}
          onStage={(name) => onStageRename(node.id, name)}
          onDone={() => setRenaming(false)}
        />
      ) : (
        <>
          <div
            className={cn(
              "flex min-w-0 flex-1 flex-col justify-center gap-0.5 py-1.5 text-sm",
              !disabled && !isPendingDeletion && "cursor-grab"
            )}
          >
            <div className="flex min-w-0 flex-wrap items-center gap-2">
              <Checkbox
                className="relative before:absolute before:-inset-1 before:content-['']"
                checked={checked}
                disabled={disabled || coveredByCascade}
                aria-label={t("local.tag.select").replace(
                  "{name}",
                  displayName
                )}
                onCheckedChange={(next) => onToggleSelect(node, next === true)}
              />
              <TagColorName
                name={effectiveName}
                color={pendingRecolor ?? node.color}
                disabled={disabled || isPendingDeletion}
                label={t("local.tag.color.change").replace(
                  "{name}",
                  displayName
                )}
                className={isPendingDeletion ? "line-through opacity-60" : ""}
                onSelect={(color) => onStageRecolor(node.id, color)}
              />
              <Badge
                variant="muted"
                size="sm"
                title={ruleImmutableHint}
                aria-label={`${valueRuleLabel} — ${ruleImmutableHint}`}
              >
                <Lock aria-hidden="true" className="mr-1 size-3 opacity-70" />
                {valueRuleLabel}
              </Badge>
              {pendingCreate && !isPendingDeletion && (
                <Badge variant="info" size="sm">
                  {t("local.tag.pending_create")}
                </Badge>
              )}
              {pendingRename !== undefined &&
                !isPendingDeletion &&
                !pendingCreate && (
                  <Badge variant="muted" size="sm">
                    {t("local.tag.pending")}
                  </Badge>
                )}
              {pendingRecolor !== undefined &&
                !isPendingDeletion &&
                !pendingCreate &&
                pendingRename === undefined && (
                  <Badge variant="muted" size="sm">
                    {t("local.tag.pending")}
                  </Badge>
                )}
              {pendingMove && !isPendingDeletion && (
                <Badge variant="muted" size="sm">
                  {t("local.tag.pending_move")}
                </Badge>
              )}
              {isPendingDeletion && (
                <Badge variant="destructive" size="sm">
                  {t("local.tag.pending_delete")}
                </Badge>
              )}
            </div>
            {splitSuffixHint !== null && !isPendingDeletion && (
              <p className="pl-6 text-2xs leading-snug text-muted-foreground">
                {splitSuffixHint}
              </p>
            )}
          </div>
          <div
            className={cn(
              "flex shrink-0 items-center gap-0.5",
              dragging && "invisible"
            )}
          >
            {pendingDelete ? (
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t("local.tag.undo_pending_delete")}
                title={t("local.tag.undo_pending_delete")}
                disabled={disabled}
                onClick={() => onRestoreDelete(node.id)}
              >
                <Undo2 aria-hidden="true" />
              </Button>
            ) : coveredByCascade ? null : (
              <>
                {isTouch && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon-xs"
                    aria-label={t("local.tag.move")}
                    title={t("local.tag.move")}
                    disabled={disabled}
                    onClick={() => onMove(node)}
                  >
                    <FolderInput aria-hidden="true" />
                  </Button>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("local.tag.new_child")}
                  title={t("local.tag.new_child")}
                  disabled={disabled}
                  onClick={() => onAddChild(node)}
                >
                  <Plus aria-hidden="true" />
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("local.tag.rename")}
                  title={t("local.tag.rename")}
                  disabled={disabled}
                  onClick={() => setRenaming(true)}
                >
                  <Pencil aria-hidden="true" />
                </Button>
                <Button
                  type="button"
                  variant="ghost"
                  size="icon-xs"
                  aria-label={t("local.tag.delete")}
                  title={t("local.tag.delete")}
                  className="text-destructive hover:bg-destructive/10 hover:text-destructive"
                  disabled={disabled}
                  onClick={() => onDelete(node)}
                >
                  <Trash2 aria-hidden="true" />
                </Button>
              </>
            )}
          </div>
        </>
      )}
    </TagTreeItem>
  )
}

export function RenameTagInput({
  initialName,
  disabled,
  onStage,
  onDone,
}: {
  initialName: string
  disabled: boolean
  onStage: (name: string) => void
  onDone: () => void
}) {
  const { locale, t } = useTranslation()
  const [draft, setDraft] = useState(initialName)
  const finished = useRef(false)
  const trimmed = draft.trim()
  const isReservedPrefix = trimmed.startsWith(RESERVED_TEMP_NAME_PREFIX)
  const isInvalid = trimmed !== "" && !isValidTagName(trimmed)
  const errorMessage = isInvalid
    ? isReservedPrefix
      ? translateTagName("tags.validation.reserved_prefix", locale).replace(
          "{prefix}",
          RESERVED_TEMP_NAME_PREFIX
        )
      : t("local.tag.name_format")
    : null

  // Enter or leaving the field stages the name; Done sends it to the server.
  const finish = (shouldStage: boolean, warnOnInvalid = false) => {
    if (finished.current || disabled) return
    if (shouldStage && isInvalid) {
      if (warnOnInvalid) {
        if (!isReservedPrefix) {
          notifyLocalError("local.tag.name_format")
        }
        return
      }
      finished.current = true
      onDone()
      return
    }
    finished.current = true
    if (shouldStage && trimmed !== "" && trimmed !== initialName) {
      onStage(trimmed)
    }
    onDone()
  }

  return (
    <div className="flex min-w-0 flex-1 flex-col gap-1 py-0.5">
      <Input
        autoFocus
        value={draft}
        aria-label={t("local.tag.rename")}
        aria-invalid={isInvalid || undefined}
        aria-busy={disabled}
        disabled={disabled}
        className="h-7 min-w-0 flex-1 text-sm"
        onFocus={(event) => event.currentTarget.select()}
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return
          if (event.key === "Enter") {
            event.preventDefault()
            finish(true, true)
          } else if (event.key === "Escape") {
            // Only leave edit mode; the dialog itself stays open.
            event.preventDefault()
            event.stopPropagation()
            finish(false)
          }
        }}
        onBlur={() => finish(true)}
      />
      {errorMessage !== null && (
        <span role="alert" className="text-xs font-normal text-destructive">
          {errorMessage}
        </span>
      )}
    </div>
  )
}

function DeleteStrategyRadioGroup({
  name,
  strategy,
  onChange,
}: {
  name: string
  strategy: UndefineTagStrategy
  onChange: (strategy: UndefineTagStrategy) => void
}) {
  const { locale, t } = useTranslation()
  const options: { value: UndefineTagStrategy; label: string; hint: string }[] =
    [
      {
        value: "PROMOTE",
        label: t("local.tag.delete_strategy.promote"),
        hint: translateTagName("tags.delete.promote_children_hint", locale),
      },
      {
        value: "CASCADE",
        label: t("local.tag.delete_strategy.cascade"),
        hint: t("local.tag.delete_strategy.cascade_hint"),
      },
    ]

  return (
    <div role="radiogroup" className="grid gap-2">
      {options.map((option) => (
        <Label
          key={option.value}
          className="cursor-pointer items-start gap-3 rounded-xl bg-muted p-3 text-left font-normal transition-colors select-auto hover:bg-accent/60 has-checked:bg-secondary has-checked:text-secondary-foreground has-checked:ring-2 has-checked:ring-primary/40 has-focus-visible:ring-2 has-focus-visible:ring-ring/50"
        >
          <input
            type="radio"
            name={name}
            value={option.value}
            checked={strategy === option.value}
            onChange={() => onChange(option.value)}
            className="mt-0.5 accent-primary outline-none"
          />
          <span className="grid gap-0.5">
            <span className="text-sm font-medium">{option.label}</span>
            <span className="text-xs text-muted-foreground">{option.hint}</span>
          </span>
        </Label>
      ))}
    </div>
  )
}

export function DeleteTagDialog({
  tag,
  displayName,
  onConfirm,
  onClose,
}: {
  tag: TagTreeNode
  displayName?: string
  onConfirm: (strategy: UndefineTagStrategy) => void
  onClose: () => void
}) {
  const { locale, t } = useTranslation()
  const resolvedName = displayName ?? translateTagName(tag.name, locale)
  const hasChildren = tag.children.length > 0
  // Promoting children is the non-destructive default.
  const [strategy, setStrategy] = useState<UndefineTagStrategy>("PROMOTE")

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t("local.tag.delete_confirm_title")}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {t("local.tag.delete_confirm_description").replace(
              "{name}",
              resolvedName
            )}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {hasChildren && (
          <DeleteStrategyRadioGroup
            name="delete-strategy"
            strategy={strategy}
            onChange={setStrategy}
          />
        )}
        <AlertDialogFooter>
          <AlertDialogClose render={<Button variant="soft" />}>
            {t("local.common.cancel")}
          </AlertDialogClose>
          <Button variant="destructive" onClick={() => onConfirm(strategy)}>
            {t("local.tag.delete")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}

export function BatchDeleteTagDialog({
  count,
  hasChildren = true,
  onConfirm,
  onClose,
}: {
  count: number
  hasChildren?: boolean
  onConfirm: (strategy: UndefineTagStrategy) => void
  onClose: () => void
}) {
  const { t } = useTranslation()
  const [strategy, setStrategy] = useState<UndefineTagStrategy>("PROMOTE")

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open) onClose()
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>
            {t("local.tag.batch_delete_confirm_title")}
          </AlertDialogTitle>
          <AlertDialogDescription>
            {t("local.tag.batch_delete_confirm_description").replace(
              "{count}",
              String(count)
            )}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {hasChildren && (
          <DeleteStrategyRadioGroup
            name="batch-delete-strategy"
            strategy={strategy}
            onChange={setStrategy}
          />
        )}
        <AlertDialogFooter>
          <AlertDialogClose render={<Button variant="soft" />}>
            {t("local.common.cancel")}
          </AlertDialogClose>
          <Button variant="destructive" onClick={() => onConfirm(strategy)}>
            {t("local.tag.delete")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  )
}
