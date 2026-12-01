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
import { Check } from "lucide-react"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { cn } from "cn"
import { bookAnnotationStore } from "../annotations/book-annotation-store"
import {
  HIGHLIGHT_PALETTE,
  HIGHLIGHT_STYLES,
  colorsMatchHex,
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

interface HighlightSessionQueue {
  readonly selection: SelectionContext
  readonly initialHighlight: HighlightItem | null
  committed: HighlightItem | null
  desiredActive: boolean
  desiredAppearance: HighlightAppearance
  running: boolean
}

const INITIAL_HIGHLIGHT_UI_STATE: HighlightUiState = {
  active: false,
  appearance: DEFAULT_HIGHLIGHT_APPEARANCE,
}

function normalizeAppearance(
  appearance: HighlightAppearance
): HighlightAppearance {
  return {
    style: appearance.style,
    color: toOpaqueHexColor(appearance.color),
  }
}

function buildInitialHighlightUi(
  initialHighlight: HighlightItem | null | undefined
): HighlightUiState {
  if (!initialHighlight) return INITIAL_HIGHLIGHT_UI_STATE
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
  const copiedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const mountedRef = useRef(true)
  const queueRef = useRef<HighlightSessionQueue | null>(null)
  const [toolbarSize, setToolbarSize] = useState<{
    readonly width: number
    readonly height: number
  }>({ width: 120, height: 40 })
  const [activeSubpanelId, setActiveSubpanelId] = useState<string | null>(null)
  const [executingId, setExecutingId] = useState<string | null>(null)
  const [highlightUi, setHighlightUi] = useState<HighlightUiState>(() =>
    buildInitialHighlightUi(initialHighlight)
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
    setHighlightUi(buildInitialHighlightUi(initialHighlight))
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
      setToolbarSize((prev) =>
        prev.width === width && prev.height === height
          ? prev
          : { width, height }
      )
    }

    measure()
    if (typeof ResizeObserver === "undefined") return
    const observer = new ResizeObserver(measure)
    observer.observe(el)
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
            backgroundColor: "var(--reader-chrome-bg, var(--popover))",
            color: "var(--reader-fg, var(--popover-foreground))",
            borderColor: "var(--reader-chrome-border, var(--border))",
          }}
          className="pointer-events-none inline-flex items-center gap-1.5 rounded-xl border px-2.5 py-1.5 text-xs font-medium shadow-lg backdrop-blur-sm select-none"
        >
          <Check className="size-3.5 text-primary" aria-hidden="true" />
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
    toolbarSize,
    resolvedBounds,
    safeInsets,
    { width: viewportWidth, height: viewportHeight }
  )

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
        : DEFAULT_HIGHLIGHT_APPEARANCE,
      running: false,
    }
    queueRef.current = created
    return created
  }

  const runReconcile = async (q: HighlightSessionQueue): Promise<void> => {
    while (true) {
      if (q.desiredActive && q.committed === null) {
        const locator = q.selection.locator
        if (!locator) {
          q.desiredActive = false
          q.desiredAppearance = DEFAULT_HIGHLIGHT_APPEARANCE
          if (isQueueCurrent(q)) {
            setHighlightUi(INITIAL_HIGHLIGHT_UI_STATE)
          }
          break
        }
        const targetAppearance = normalizeAppearance(q.desiredAppearance)
        try {
          const created = await bookAnnotationStore.createHighlight({
            bookId: q.selection.bookId,
            locator,
            progression: q.selection.progression ?? null,
            quote: q.selection.text,
            appearance: targetAppearance,
          })
          q.committed = created
          if (isQueueCurrent(q) && q.desiredActive) {
            q.selection.clearNativeSelection?.()
          }
          continue
        } catch {
          q.desiredActive = false
          q.desiredAppearance = DEFAULT_HIGHLIGHT_APPEARANCE
          if (isQueueCurrent(q)) {
            setHighlightUi(INITIAL_HIGHLIGHT_UI_STATE)
          }
          break
        }
      }

      if (!q.desiredActive && q.committed !== null) {
        const toDelete = q.committed
        try {
          await bookAnnotationStore.deleteHighlight(
            q.selection.bookId,
            toDelete.id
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
        const current = q.committed
        const nextAppearance = normalizeAppearance(q.desiredAppearance)
        try {
          const updated = await bookAnnotationStore.changeHighlightAppearance(
            q.selection.bookId,
            current.id,
            nextAppearance
          )
          const resolved = updated ?? {
            ...current,
            appearance: nextAppearance,
          }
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
    if (!q.desiredActive) {
      setActiveSubpanelId(null)
      q.desiredActive = true
      q.desiredAppearance = DEFAULT_HIGHLIGHT_APPEARANCE
      setHighlightUi({
        active: true,
        appearance: DEFAULT_HIGHLIGHT_APPEARANCE,
      })
      ensureReconciling(q)
      return
    }
    q.desiredActive = false
    q.desiredAppearance = DEFAULT_HIGHLIGHT_APPEARANCE
    setHighlightUi(INITIAL_HIGHLIGHT_UI_STATE)
    ensureReconciling(q)
  }

  const handleColorSelect = (hex: string) => {
    const q = getOrCreateQueue(selection)
    if (!q.desiredActive) return
    const nextAppearance: HighlightAppearance = {
      style: q.desiredAppearance.style,
      color: toOpaqueHexColor(hex),
    }
    if (sameAppearance(q.desiredAppearance, nextAppearance)) return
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
    const nextAppearance: HighlightAppearance = {
      style,
      color: toOpaqueHexColor(q.desiredAppearance.color),
    }
    if (sameAppearance(q.desiredAppearance, nextAppearance)) return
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
        backgroundColor: "var(--reader-chrome-bg, var(--popover))",
        color: "var(--reader-fg, var(--popover-foreground))",
        borderColor: "var(--reader-chrome-border, var(--border))",
      }}
      className={cn(
        "relative flex flex-col rounded-xl border shadow-lg backdrop-blur-sm select-none"
      )}
    >
      <div className="flex items-center justify-center gap-1 p-1">
        {actions.map((plugin, idx) => {
          const prevPlugin = idx > 0 ? actions[idx - 1] : undefined
          const showGroupDivider =
            prevPlugin !== undefined && prevPlugin.group !== plugin.group
          const isHighlightAction = plugin.id === BUILTIN_HIGHLIGHT_ACTION_ID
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
          const isActiveButton = isHighlightAction
            ? highlightUi.active
            : activeSubpanelId === plugin.id

          return (
            <Fragment key={plugin.id}>
              {showGroupDivider && (
                <span
                  aria-hidden="true"
                  style={{
                    backgroundColor:
                      "var(--reader-chrome-border, var(--border))",
                  }}
                  className="mx-0.5 h-4 w-px"
                />
              )}
              <button
                type="button"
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
                  "inline-flex items-center justify-center gap-1.5 rounded-lg py-1.5 text-xs font-medium transition-colors",
                  plugin.iconOnly ? "px-2" : "px-2.5",
                  "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                  isDarkSurface ? "hover:bg-white/10" : "hover:bg-black/5",
                  isActiveButton &&
                    (isDarkSurface ? "bg-white/15" : "bg-black/10")
                )}
              >
                {isHighlightAction ? (
                  <HighlightStyleIcon
                    style={
                      highlightUi.active
                        ? highlightUi.appearance.style
                        : DEFAULT_HIGHLIGHT_APPEARANCE.style
                    }
                    color={
                      highlightUi.active
                        ? highlightUi.appearance.color
                        : DEFAULT_HIGHLIGHT_APPEARANCE.color
                    }
                  />
                ) : (
                  plugin.renderIcon()
                )}
                {!plugin.iconOnly && <span>{label}</span>}
              </button>
            </Fragment>
          )
        })}
      </div>

      {showHighlightPanel && (
        <div
          data-testid="selection-toolbar-highlight-panel"
          style={{
            borderColor: "var(--reader-chrome-border, var(--border))",
          }}
          className="flex flex-nowrap items-center justify-center gap-1.5 border-t px-2.5 py-1.5"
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
                <button
                  key={preset.id}
                  type="button"
                  aria-label={t(preset.labelKey)}
                  aria-pressed={selected}
                  title={t(preset.labelKey)}
                  style={{ backgroundColor: preset.hex }}
                  onMouseDown={(event) => {
                    event.preventDefault()
                  }}
                  onClick={() => handleColorSelect(preset.hex)}
                  className={cn(
                    "flex size-5 shrink-0 items-center justify-center rounded-full ring-1 ring-black/15 transition-transform hover:scale-110 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    selected &&
                      "ring-2 ring-foreground ring-offset-2 ring-offset-background"
                  )}
                >
                  {selected && (
                    <Check
                      className="size-3 text-white drop-shadow-xs"
                      aria-hidden="true"
                    />
                  )}
                </button>
              )
            })}
          </div>

          <span
            aria-hidden="true"
            style={{
              backgroundColor: "var(--reader-chrome-border, var(--border))",
            }}
            className="mx-1 h-4 w-px shrink-0"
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
                <button
                  key={style}
                  type="button"
                  aria-label={t(getHighlightStyleLabelKey(style))}
                  aria-pressed={selected}
                  title={t(getHighlightStyleLabelKey(style))}
                  onMouseDown={(event) => {
                    event.preventDefault()
                  }}
                  onClick={() => handleStyleSelect(style)}
                  className={cn(
                    "inline-flex size-7 shrink-0 items-center justify-center rounded-lg transition-colors",
                    "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                    isDarkSurface ? "hover:bg-white/10" : "hover:bg-black/5",
                    selected && (isDarkSurface ? "bg-white/15" : "bg-black/10")
                  )}
                >
                  <HighlightStyleIcon
                    style={style}
                    color={highlightUi.appearance.color}
                  />
                </button>
              )
            })}
          </div>
        </div>
      )}

      {activeSubpanelPlugin?.renderSubpanel && (
        <div
          data-testid="selection-toolbar-subpanel"
          style={{
            borderColor: "var(--reader-chrome-border, var(--border))",
          }}
          className="border-t p-2 text-xs"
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
      )}

      {position.placement !== "inside-top" && (
        <span
          aria-hidden="true"
          style={{
            left: `${position.arrowOffsetX}px`,
            backgroundColor: "var(--reader-chrome-bg, var(--popover))",
            borderColor: "var(--reader-chrome-border, var(--border))",
          }}
          className={cn(
            "pointer-events-none absolute size-2.5 -translate-x-1/2 rotate-45 border",
            position.placement === "top"
              ? "-bottom-1.5 border-t-0 border-l-0"
              : "-top-1.5 border-r-0 border-b-0"
          )}
        />
      )}
    </div>,
    document.body
  )
}
