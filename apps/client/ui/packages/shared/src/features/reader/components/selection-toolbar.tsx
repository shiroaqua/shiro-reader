import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
} from "react"
import { createPortal } from "react-dom"
import { Check, Trash2 } from "lucide-react"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Toggle } from "@shiro/ui-shared/components/ui/toggle"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import {
  bookAnnotationStore,
  useBookAnnotations,
} from "../annotations/book-annotation-store"
import {
  highlightColorMemory,
  useTabHighlightStyleColors,
  type HighlightStyleColorMap,
} from "../annotations/highlight-color-memory"
import {
  HIGHLIGHT_PALETTE,
  HIGHLIGHT_STYLES,
  colorsMatchHex,
  getDefaultHighlightStyleColor,
  getHighlightStyleLabelKey,
  toOpaqueHexColor,
} from "../annotations/palette"
import type {
  HighlightAppearance,
  HighlightItem,
  HighlightStyle,
} from "../contracts/annotations"
import type { EngineCapabilities } from "../contracts/engine"
import type {
  SelectionActionPlugin,
  SelectionContext,
} from "../contracts/selection"
import {
  SelectionActionRegistry,
  selectionActionRegistry,
} from "../selection/action-registry"
import {
  computeToolbarPosition,
  type SafeViewportInsets,
} from "../selection/geometry"
import {
  BUILTIN_HIGHLIGHT_ACTION_ID,
  DEFAULT_HIGHLIGHT_APPEARANCE,
} from "../selection/plugins/highlight-actions"
import { HighlightStyleIcon } from "./highlight-style-icons"

/** Ghost action on the reader chrome: neutral scrim hover that works on any reader surface. */
const ACTION_BUTTON_CLASS =
  "text-xs hover:bg-foreground/5 hover:text-current aria-expanded:bg-transparent aria-expanded:text-current aria-expanded:hover:bg-foreground/5 [&_svg:not([class*='size-'])]:size-4"

export interface SelectionToolbarViewportBounds {
  readonly left: number
  readonly top: number
  readonly width: number
  readonly height: number
}

export interface SelectionToolbarProps {
  readonly selection: SelectionContext | null
  readonly initialHighlight?: HighlightItem | null | undefined
  readonly capabilities: EngineCapabilities
  readonly registry?: SelectionActionRegistry | undefined
  readonly safeInsets?: SafeViewportInsets | undefined
  readonly viewportBounds?: SelectionToolbarViewportBounds | null | undefined
  readonly viewportCssVars?: Readonly<Record<string, string>> | undefined
  readonly isDarkSurface?: boolean | undefined
  readonly onDismiss?: (() => void) | undefined
}

interface HighlightUiState {
  readonly active: boolean
  readonly appearance: HighlightAppearance
}

interface MeasuredToolbarLayout {
  readonly width: number
  readonly height: number
  readonly actionRowWidth: number
  readonly borderX: number
}

interface HighlightSessionQueue {
  readonly selection: SelectionContext
  readonly initialHighlight: HighlightItem | null
  committed: HighlightItem | null
  desiredActive: boolean
  desiredAppearance: HighlightAppearance
  running: boolean
}

function normalizeAppearance(
  appearance: HighlightAppearance
): HighlightAppearance {
  return {
    style: appearance.style,
    color: toOpaqueHexColor(
      appearance.color,
      getDefaultHighlightStyleColor(appearance.style)
    ),
  }
}

function resolveDefaultHighlightAppearance(tabId: string): HighlightAppearance {
  return {
    style: DEFAULT_HIGHLIGHT_APPEARANCE.style,
    color: highlightColorMemory.resolveColor(
      tabId,
      DEFAULT_HIGHLIGHT_APPEARANCE.style
    ),
  }
}

function buildInitialHighlightUi(
  initialHighlight: HighlightItem | null | undefined,
  styleColors: HighlightStyleColorMap
): HighlightUiState {
  if (!initialHighlight) {
    return {
      active: false,
      appearance: {
        style: DEFAULT_HIGHLIGHT_APPEARANCE.style,
        color: styleColors[DEFAULT_HIGHLIGHT_APPEARANCE.style],
      },
    }
  }
  return {
    active: true,
    appearance: normalizeAppearance(initialHighlight.appearance),
  }
}

function sameAppearance(
  a: HighlightAppearance,
  b: HighlightAppearance
): boolean {
  return a.style === b.style && colorsMatchHex(a.color, b.color)
}

function needsReconcile(q: HighlightSessionQueue): boolean {
  if (q.desiredActive && q.committed === null) return true
  if (!q.desiredActive && q.committed !== null) return true
  if (
    q.desiredActive &&
    q.committed !== null &&
    !sameAppearance(q.committed.appearance, q.desiredAppearance)
  ) {
    return true
  }
  return false
}

export function SelectionToolbar({
  selection,
  initialHighlight = null,
  capabilities,
  registry = selectionActionRegistry,
  safeInsets,
  viewportBounds,
  viewportCssVars,
  isDarkSurface = false,
  onDismiss,
}: SelectionToolbarProps) {
  const { t } = useTranslation()
  const toolbarRef = useRef<HTMLDivElement | null>(null)
  const actionRowRef = useRef<HTMLDivElement | null>(null)
  const copiedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const mountedRef = useRef(true)
  const queueRef = useRef<HighlightSessionQueue | null>(null)
  const [measuredLayout, setMeasuredLayout] = useState<MeasuredToolbarLayout>({
    width: 120,
    height: 40,
    actionRowWidth: 0,
    borderX: 0,
  })
  const styleColors = useTabHighlightStyleColors(selection?.tabId)
  const annotations = useBookAnnotations(selection?.bookId)
  const [activeSubpanelId, setActiveSubpanelId] = useState<string | null>(null)
  const [executingId, setExecutingId] = useState<string | null>(null)
  const [highlightUi, setHighlightUi] = useState<HighlightUiState>(() =>
    buildInitialHighlightUi(initialHighlight, styleColors)
  )
  const [copiedToastPos, setCopiedToastPos] = useState<{
    readonly left: number
    readonly top: number
  } | null>(null)

  const [prevSelection, setPrevSelection] = useState<SelectionContext | null>(
    selection
  )
  const [prevInitialHighlight, setPrevInitialHighlight] =
    useState<HighlightItem | null>(initialHighlight)
  if (selection !== prevSelection || initialHighlight !== prevInitialHighlight) {
    setPrevSelection(selection)
    setPrevInitialHighlight(initialHighlight)
    setActiveSubpanelId(null)
    setExecutingId(null)
    setHighlightUi(buildInitialHighlightUi(initialHighlight, styleColors))
    if (selection !== null) {
      setCopiedToastPos(null)
    }
  }

  useEffect(() => {
    mountedRef.current = true
    return () => {
      mountedRef.current = false
      queueRef.current = null
      if (copiedTimerRef.current !== null) {
        clearTimeout(copiedTimerRef.current)
        copiedTimerRef.current = null
      }
    }
  }, [])

  useEffect(() => {
    if (
      queueRef.current &&
      (queueRef.current.selection !== selection ||
        queueRef.current.initialHighlight !== (initialHighlight ?? null))
    ) {
      queueRef.current = null
    }
  }, [selection, initialHighlight])

  useEffect(() => {
    const q = queueRef.current
    if (!q || q.running || q.committed === null) return
    const exactMatch = annotations.highlights.find(
      (item) => item.id === q.committed?.id
    )
    if (exactMatch) {
      q.committed = exactMatch
    }
  }, [annotations.highlights])

  const actions = useMemo(() => {
    if (!selection) return []
    return registry.getAvailableActions(selection, capabilities)
  }, [selection, registry, capabilities])

  const activeSubpanelPlugin = useMemo(() => {
    if (!activeSubpanelId) return null
    return actions.find((plugin) => plugin.id === activeSubpanelId) ?? null
  }, [actions, activeSubpanelId])

  const hasHighlightAction = useMemo(
    () => actions.some((plugin) => plugin.id === BUILTIN_HIGHLIGHT_ACTION_ID),
    [actions]
  )

  const showHighlightPanel =
    hasHighlightAction && highlightUi.active && !activeSubpanelPlugin

  useLayoutEffect(() => {
    const el = toolbarRef.current
    if (!el || !selection) return

    const measure = () => {
      const rect = el.getBoundingClientRect()
      const width = rect.width > 0 ? rect.width : el.offsetWidth || 120
      const height = rect.height > 0 ? rect.height : el.offsetHeight || 40
      const borderX =
        el.clientWidth > 0 && rect.width >= el.clientWidth
          ? rect.width - el.clientWidth
          : 0
      const actionEl = actionRowRef.current
      const actionRect = actionEl?.getBoundingClientRect()
      const actionRowWidth =
        actionRect && actionRect.width > 0
          ? actionRect.width
          : actionEl?.offsetWidth ?? 0
      setMeasuredLayout((prev) =>
        prev.width === width &&
        prev.height === height &&
        prev.actionRowWidth === actionRowWidth &&
        prev.borderX === borderX
          ? prev
          : { width, height, actionRowWidth, borderX }
      )
    }

    measure()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(measure)
    observer.observe(el)
    if (actionRowRef.current) {
      observer.observe(actionRowRef.current)
    }
    return () => {
      observer.disconnect()
    }
  }, [selection, actions.length, activeSubpanelId, showHighlightPanel])

  useEffect(() => {
    if (!selection || typeof document === "undefined") return
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault()
        setActiveSubpanelId(null)
        selection.clearSelection()
        onDismiss?.()
      }
    }
    const handlePointerDownOutside = (event: PointerEvent) => {
      const el = toolbarRef.current
      if (!el) return
      if (event.target instanceof Node && el.contains(event.target)) {
        return
      }
      setActiveSubpanelId(null)
      selection.clearSelection()
      onDismiss?.()
    }
    document.addEventListener("keydown", handleKeyDown)
    document.addEventListener("pointerdown", handlePointerDownOutside)
    return () => {
      document.removeEventListener("keydown", handleKeyDown)
      document.removeEventListener("pointerdown", handlePointerDownOutside)
    }
  }, [selection, onDismiss])

  const surfaceVarsStyle = (viewportCssVars ?? {}) as CSSProperties

  if (!selection || actions.length === 0 || typeof document === "undefined") {
    if (copiedToastPos && typeof document !== "undefined") {
      return createPortal(
        <div
          role="status"
          data-dark-surface={isDarkSurface ? "true" : "false"}
          style={{
            ...surfaceVarsStyle,
            colorScheme: isDarkSurface ? "dark" : "light",
            position: "fixed",
            left: `${copiedToastPos.left}px`,
            top: `${copiedToastPos.top}px`,
            zIndex: 120,
          }}
          className="pointer-events-none inline-flex items-center gap-1.5 rounded-xl bg-sidebar px-3 py-1.5 text-xs font-medium text-sidebar-foreground shadow-overlay select-none"
        >
          <Check className="size-3.5 text-success" aria-hidden="true" />
          <span>{t("local.reader.selection.copied")}</span>
        </div>,
        document.body
      )
    }
    return null
  }

  const viewportWidth =
    typeof window !== "undefined" ? window.innerWidth : 1024
  const viewportHeight =
    typeof window !== "undefined" ? window.innerHeight : 768
  const resolvedBounds =
    viewportBounds && viewportBounds.width > 0 && viewportBounds.height > 0
      ? viewportBounds
      : { left: 0, top: 0, width: viewportWidth, height: viewportHeight }

  const position = computeToolbarPosition(
    selection.anchor,
    { width: measuredLayout.width, height: measuredLayout.height },
    resolvedBounds,
    safeInsets,
    { width: viewportWidth, height: viewportHeight }
  )

  const hasSubpanel = Boolean(activeSubpanelPlugin?.renderSubpanel)
  const hasSecondaryPanel = showHighlightPanel || hasSubpanel
  let actionRowOffsetLeft: number | null = null
  if (
    hasSecondaryPanel &&
    measuredLayout.actionRowWidth > 0 &&
    measuredLayout.width >
      measuredLayout.actionRowWidth + measuredLayout.borderX + 0.5
  ) {
    const compactPosition = computeToolbarPosition(
      selection.anchor,
      {
        width: measuredLayout.actionRowWidth + measuredLayout.borderX,
        height: measuredLayout.height,
      },
      resolvedBounds,
      safeInsets,
      { width: viewportWidth, height: viewportHeight }
    )
    const innerWidth = Math.max(0, measuredLayout.width - measuredLayout.borderX)
    const maxOffset = Math.max(0, innerWidth - measuredLayout.actionRowWidth)
    actionRowOffsetLeft = Math.min(
      maxOffset,
      Math.max(0, compactPosition.left - position.left)
    )
  }
  const expandPanelAbove = position.placement === "top"

  const isQueueCurrent = (q: HighlightSessionQueue): boolean =>
    mountedRef.current && queueRef.current === q

  const getOrCreateQueue = (
    currentSelection: SelectionContext
  ): HighlightSessionQueue => {
    const resolvedInitial = initialHighlight ?? null
    if (
      queueRef.current &&
      queueRef.current.selection === currentSelection &&
      queueRef.current.initialHighlight === resolvedInitial
    ) {
      return queueRef.current
    }
    const created: HighlightSessionQueue = {
      selection: currentSelection,
      initialHighlight: resolvedInitial,
      committed: resolvedInitial,
      desiredActive: resolvedInitial !== null,
      desiredAppearance: resolvedInitial
        ? normalizeAppearance(resolvedInitial.appearance)
        : resolveDefaultHighlightAppearance(currentSelection.tabId),
      running: false,
    }
    queueRef.current = created
    return created
  }

  const resolveLiveCommitted = (
    q: HighlightSessionQueue,
    current: HighlightItem
  ): HighlightItem => {
    const liveHighlights = bookAnnotationStore.getSnapshot(
      q.selection.bookId
    ).highlights
    return liveHighlights.find((item) => item.id === current.id) ?? current
  }

  const runReconcile = async (q: HighlightSessionQueue): Promise<void> => {
    while (true) {
      if (q.desiredActive && q.committed === null) {
        const locator = q.selection.locator
        if (!locator) {
          const resetAppearance = resolveDefaultHighlightAppearance(
            q.selection.tabId
          )
          q.desiredActive = false
          q.desiredAppearance = resetAppearance
          if (isQueueCurrent(q)) {
            setHighlightUi({
              active: false,
              appearance: resetAppearance,
            })
          }
          break
        }
        const targetAppearance = normalizeAppearance(q.desiredAppearance)
        const spanId = createCommandId()
        const commandId = createCommandId()
        try {
          const created = await bookAnnotationStore.addHighlight(
            {
              id: spanId,
              bookId: q.selection.bookId,
              locator,
              progression: q.selection.progression ?? null,
              quote: q.selection.text,
              appearance: targetAppearance,
            },
            undefined,
            commandId
          )
          q.committed = resolveLiveCommitted(q, created)
          if (isQueueCurrent(q) && q.desiredActive) {
            q.selection.clearNativeSelection?.()
          }
          continue
        } catch {
          const resetAppearance = resolveDefaultHighlightAppearance(
            q.selection.tabId
          )
          q.desiredActive = false
          q.desiredAppearance = resetAppearance
          if (isQueueCurrent(q)) {
            setHighlightUi({
              active: false,
              appearance: resetAppearance,
            })
          }
          break
        }
      }

      if (!q.desiredActive && q.committed !== null) {
        const toDelete = resolveLiveCommitted(q, q.committed)
        q.committed = toDelete
        const commandId = createCommandId()
        try {
          await bookAnnotationStore.removeHighlight(
            q.selection.bookId,
            toDelete.id,
            undefined,
            commandId
          )
          q.committed = null
          continue
        } catch {
          const fallbackAppearance = normalizeAppearance(toDelete.appearance)
          q.desiredActive = true
          q.desiredAppearance = fallbackAppearance
          if (isQueueCurrent(q)) {
            setHighlightUi({
              active: true,
              appearance: fallbackAppearance,
            })
          }
          break
        }
      }

      if (
        q.desiredActive &&
        q.committed !== null &&
        !sameAppearance(q.committed.appearance, q.desiredAppearance)
      ) {
        const current = resolveLiveCommitted(q, q.committed)
        q.committed = current
        const nextAppearance = normalizeAppearance(q.desiredAppearance)
        const commandId = createCommandId()
        try {
          const updated = await bookAnnotationStore.restyleHighlight(
            q.selection.bookId,
            current.id,
            nextAppearance,
            undefined,
            commandId
          )
          const resolved = resolveLiveCommitted(
            q,
            updated ?? {
              ...current,
              appearance: nextAppearance,
            }
          )
          q.committed = resolved
          if (
            updated &&
            !sameAppearance(updated.appearance, nextAppearance) &&
            sameAppearance(q.desiredAppearance, nextAppearance)
          ) {
            const serverAppearance = normalizeAppearance(updated.appearance)
            q.desiredAppearance = serverAppearance
            if (isQueueCurrent(q)) {
              setHighlightUi({
                active: true,
                appearance: serverAppearance,
              })
            }
          }
          continue
        } catch {
          const rollbackAppearance = normalizeAppearance(current.appearance)
          q.desiredAppearance = rollbackAppearance
          if (isQueueCurrent(q)) {
            setHighlightUi({
              active: true,
              appearance: rollbackAppearance,
            })
          }
          break
        }
      }

      break
    }
  }

  const ensureReconciling = (q: HighlightSessionQueue): void => {
    if (q.running || !needsReconcile(q)) return
    q.running = true
    void runReconcile(q).finally(() => {
      q.running = false
      if (needsReconcile(q) && isQueueCurrent(q)) {
        ensureReconciling(q)
      }
    })
  }

  const handleHighlightToggle = () => {
    const q = getOrCreateQueue(selection)
    const defaultHighlightAppearance = resolveDefaultHighlightAppearance(
      selection.tabId
    )
    if (!q.desiredActive) {
      setActiveSubpanelId(null)
      q.desiredActive = true
      q.desiredAppearance = defaultHighlightAppearance
      setHighlightUi({
        active: true,
        appearance: defaultHighlightAppearance,
      })
      ensureReconciling(q)
      return
    }
    q.desiredActive = false
    q.desiredAppearance = defaultHighlightAppearance
    setHighlightUi({
      active: false,
      appearance: defaultHighlightAppearance,
    })
    ensureReconciling(q)
  }

  const handleColorSelect = (hex: string) => {
    const q = getOrCreateQueue(selection)
    if (!q.desiredActive) return
    const style = q.desiredAppearance.style
    const nextColor = toOpaqueHexColor(hex, getDefaultHighlightStyleColor(style))
    const nextAppearance: HighlightAppearance = {
      style,
      color: nextColor,
    }
    if (sameAppearance(q.desiredAppearance, nextAppearance)) return
    highlightColorMemory.rememberColor(selection.tabId, style, nextColor)
    q.desiredAppearance = nextAppearance
    setHighlightUi({
      active: true,
      appearance: nextAppearance,
    })
    ensureReconciling(q)
  }

  const handleStyleSelect = (style: HighlightStyle) => {
    const q = getOrCreateQueue(selection)
    if (!q.desiredActive) return
    if (q.desiredAppearance.style === style) return
    const nextAppearance: HighlightAppearance = {
      style,
      color: highlightColorMemory.resolveColor(selection.tabId, style),
    }
    q.desiredAppearance = nextAppearance
    setHighlightUi({
      active: true,
      appearance: nextAppearance,
    })
    ensureReconciling(q)
  }

  const handleActionClick = async (plugin: SelectionActionPlugin) => {
    if (plugin.id === BUILTIN_HIGHLIGHT_ACTION_ID) {
      handleHighlightToggle()
      return
    }
    if (executingId) return
    setExecutingId(plugin.id)
    try {
      const result = await plugin.execute(selection)
      switch (result.outcome) {
        case "dismiss":
          if (plugin.id === "builtin.copy") {
            setCopiedToastPos({ left: position.left, top: position.top })
            if (copiedTimerRef.current !== null) {
              clearTimeout(copiedTimerRef.current)
            }
            copiedTimerRef.current = setTimeout(() => {
              copiedTimerRef.current = null
              setCopiedToastPos(null)
            }, 1200)
          }
          setActiveSubpanelId(null)
          selection.clearSelection()
          onDismiss?.()
          break
        case "keep_open":
          break
        case "open_subpanel":
          setActiveSubpanelId((prev) => (prev === plugin.id ? null : plugin.id))
          break
      }
    } catch {
      setActiveSubpanelId(null)
    } finally {
      setExecutingId(null)
    }
  }

  const panelBorderClass = expandPanelAbove ? "border-b" : "border-t"

  const secondaryPanel = showHighlightPanel ? (
    <div
      data-testid="selection-toolbar-highlight-panel"
      className={cn(
        "flex flex-nowrap items-center justify-center gap-1.5 border-sidebar-border px-2.5 py-1.5",
        panelBorderClass
      )}
    >
      <div
        role="group"
        aria-label={t("local.reader.highlight.color.picker")}
        data-testid="selection-toolbar-color-row"
        className="flex items-center gap-2"
      >
        {HIGHLIGHT_PALETTE.map((preset) => {
          const selected = colorsMatchHex(
            highlightUi.appearance.color,
            preset.hex
          )
          return (
            <Toggle
              key={preset.id}
              type="button"
              size="icon-sm"
              aria-label={t(preset.labelKey)}
              title={t(preset.labelKey)}
              pressed={selected}
              style={{ backgroundColor: preset.hex }}
              onMouseDown={(event) => {
                event.preventDefault()
              }}
              onPressedChange={() => handleColorSelect(preset.hex)}
              className={cn(
                "size-5 rounded-full ring-1 transition-transform hover:scale-110 pointer-coarse:size-7",
                isDarkSurface ? "ring-foreground/30" : "ring-foreground/15",
                selected &&
                  "ring-2 ring-foreground ring-offset-2 ring-offset-sidebar"
              )}
            />
          )
        })}
      </div>

      <span
        aria-hidden="true"
        className="mx-1 h-4 w-px shrink-0 bg-sidebar-border"
      />

      <div
        role="group"
        aria-label={t("local.reader.highlight.style.picker")}
        data-testid="selection-toolbar-style-row"
        className="flex items-center gap-0.5"
      >
        {HIGHLIGHT_STYLES.map((style) => {
          const selected = highlightUi.appearance.style === style
          return (
            <Toggle
              key={style}
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={t(getHighlightStyleLabelKey(style))}
              title={t(getHighlightStyleLabelKey(style))}
              pressed={selected}
              onMouseDown={(event) => {
                event.preventDefault()
              }}
              onPressedChange={() => handleStyleSelect(style)}
              className="rounded-lg hover:bg-foreground/5"
            >
              <HighlightStyleIcon
                style={style}
                color={
                  selected
                    ? highlightUi.appearance.color
                    : styleColors[style]
                }
              />
            </Toggle>
          )
        })}
      </div>
    </div>
  ) : activeSubpanelPlugin?.renderSubpanel ? (
    <div
      data-testid="selection-toolbar-subpanel"
      className={cn("border-sidebar-border p-2 text-xs", panelBorderClass)}
    >
      {activeSubpanelPlugin.renderSubpanel(selection, {
        closeToolbar: () => {
          setActiveSubpanelId(null)
          selection.clearSelection()
          onDismiss?.()
        },
        collapseSubpanel: () => {
          setActiveSubpanelId(null)
        },
      })}
    </div>
  ) : null

  const actionRow = (
    <div
      data-testid="selection-toolbar-actions"
      className={cn(
        "flex w-full items-center",
        actionRowOffsetLeft === null && "justify-center"
      )}
    >
      <div
        ref={actionRowRef}
        style={
          actionRowOffsetLeft !== null
            ? { marginLeft: `${actionRowOffsetLeft}px` }
            : undefined
        }
        className="flex w-fit items-center gap-1 p-1"
      >
        {actions.map((plugin, idx) => {
          const prevPlugin = idx > 0 ? actions[idx - 1] : undefined
          const showGroupDivider =
            prevPlugin !== undefined && prevPlugin.group !== plugin.group
          const isHighlightAction = plugin.id === BUILTIN_HIGHLIGHT_ACTION_ID
          const isRemoveHighlightAction =
            isHighlightAction && highlightUi.active
          const label = isHighlightAction
            ? highlightUi.active
              ? t("local.reader.highlight.remove")
              : t(plugin.labelKey)
            : t(plugin.labelKey)
          const title = isHighlightAction
            ? label
            : plugin.shortcutHint
              ? `${label} (${plugin.shortcutHint})`
              : label
          const isPressed = isHighlightAction ? highlightUi.active : undefined
          const isActiveButton =
            !isHighlightAction && activeSubpanelId === plugin.id

          return (
            <Fragment key={plugin.id}>
              {showGroupDivider && (
                <span
                  aria-hidden="true"
                  className="mx-0.5 h-4 w-px bg-sidebar-border"
                />
              )}
              <Button
                type="button"
                variant="ghost"
                size={plugin.iconOnly ? "icon-sm" : "sm"}
                disabled={!isHighlightAction && executingId === plugin.id}
                title={title}
                aria-label={label}
                aria-pressed={isPressed}
                aria-expanded={
                  isHighlightAction ? showHighlightPanel : undefined
                }
                onMouseDown={(event) => {
                  // Preserve the active selection inside the chapter iframe when clicking.
                  event.preventDefault()
                }}
                onClick={() => {
                  void handleActionClick(plugin)
                }}
                className={cn(
                  ACTION_BUTTON_CLASS,
                  !plugin.iconOnly && "gap-1.5 px-2.5",
                  isRemoveHighlightAction &&
                    "text-destructive hover:text-destructive aria-expanded:text-destructive",
                  isActiveButton &&
                    "bg-accent text-accent-foreground hover:bg-accent hover:text-accent-foreground"
                )}
              >
                {isHighlightAction ? (
                  highlightUi.active ? (
                    <Trash2 className="size-4 shrink-0" aria-hidden="true" />
                  ) : (
                    <HighlightStyleIcon
                      style={DEFAULT_HIGHLIGHT_APPEARANCE.style}
                      color={styleColors[DEFAULT_HIGHLIGHT_APPEARANCE.style]}
                    />
                  )
                ) : (
                  plugin.renderIcon()
                )}
                {!plugin.iconOnly && <span>{label}</span>}
              </Button>
            </Fragment>
          )
        })}
      </div>
    </div>
  )

  return createPortal(
    <div
      ref={toolbarRef}
      role="toolbar"
      aria-label={t("local.reader.selection.toolbar_label")}
      data-testid="selection-toolbar"
      data-placement={position.placement}
      data-dark-surface={isDarkSurface ? "true" : "false"}
      style={{
        ...surfaceVarsStyle,
        colorScheme: isDarkSurface ? "dark" : "light",
        position: "fixed",
        left: `${position.left}px`,
        top: `${position.top}px`,
        zIndex: 120,
      }}
      className="relative flex flex-col rounded-xl bg-sidebar text-sidebar-foreground shadow-overlay select-none"
    >
      {expandPanelAbove && secondaryPanel}
      {actionRow}
      {!expandPanelAbove && secondaryPanel}

      {position.placement !== "inside-top" && (
        <span
          aria-hidden="true"
          style={{
            left: `${position.arrowOffsetX}px`,
          }}
          className={cn(
            "pointer-events-none absolute size-2.5 -translate-x-1/2 rotate-45 bg-sidebar",
            position.placement === "top" ? "-bottom-1.5" : "-top-1.5"
          )}
        />
      )}
    </div>,
    document.body
  )
}
