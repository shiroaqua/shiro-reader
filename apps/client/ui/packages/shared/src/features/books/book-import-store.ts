import { useEffect, useRef, useSyncExternalStore } from "react"
import {
  tauriBridge,
  type ImportPanelSnapshot,
} from "@shiro/ui-shared/api/tauri-bridge"

export const INITIAL_IMPORT_SNAPSHOT: ImportPanelSnapshot = {
  revision: 0,
  visible: false,
  concurrency: 4,
  completedCounter: 0,
  stats: {
    total: 0,
    remaining: 0,
    active: 0,
    succeeded: 0,
    failed: 0,
  },
  hasDismissibleErrors: false,
  tasks: [],
}

export interface BookImportViewState {
  importQueue: ImportPanelSnapshot
  expanded: boolean
  mobileOpen: boolean
  optionsOpen: boolean
  pickerOpening: boolean
}

const INITIAL_VIEW_STATE: BookImportViewState = {
  importQueue: INITIAL_IMPORT_SNAPSHOT,
  expanded: true,
  mobileOpen: false,
  optionsOpen: false,
  pickerOpening: false,
}

let state: BookImportViewState = INITIAL_VIEW_STATE
let hydrated = false
const listeners = new Set<() => void>()

function emitChange() {
  listeners.forEach((listener) => listener())
}

function updateView(patch: Partial<BookImportViewState>) {
  state = { ...state, ...patch }
  emitChange()
}

export function applyImportSnapshot(next: ImportPanelSnapshot) {
  if (next.revision < state.importQueue.revision) return
  if (next.revision === state.importQueue.revision && hydrated) return
  hydrated = true
  const wasVisible = state.importQueue.visible
  updateView({
    importQueue: next,
    expanded: !wasVisible && next.visible ? true : state.expanded,
    mobileOpen: state.mobileOpen,
    optionsOpen: next.visible || state.mobileOpen ? state.optionsOpen : false,
  })
}

function subscribe(listener: () => void) {
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
  }
}

function getSnapshot(): BookImportViewState {
  return state
}

export function useBookImportState(): BookImportViewState {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

export function resetBookImportState() {
  hydrated = false
  if (state === INITIAL_VIEW_STATE) return
  state = INITIAL_VIEW_STATE
  emitChange()
}

export function setImportPanelExpanded(expanded: boolean) {
  if (state.expanded === expanded) return
  updateView({
    expanded,
    optionsOpen: expanded ? state.optionsOpen : false,
  })
}

export function openMobileImportPanel() {
  if (!state.mobileOpen) {
    updateView({ mobileOpen: true })
  }
}

export function closeMobileImportPanel() {
  if (!state.mobileOpen && !state.optionsOpen) {
    return
  }
  updateView({
    mobileOpen: false,
    optionsOpen: false,
  })
}

export function toggleImportOptions() {
  updateView({ optionsOpen: !state.optionsOpen })
}

export async function pickAndEnqueueBooks(): Promise<void> {
  if (state.pickerOpening) return
  updateView({ pickerOpening: true })
  try {
    const next = await tauriBridge.importPickAndEnqueue()
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  } finally {
    updateView({ pickerOpening: false })
  }
}

export async function enqueueImportPaths(paths: string[]): Promise<void> {
  if (paths.length === 0) return
  try {
    const next = await tauriBridge.importEnqueuePaths(paths)
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function retryImportTask(taskId: number): Promise<void> {
  try {
    const next = await tauriBridge.importRetryTask(taskId)
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function cancelImportTask(taskId: number): Promise<void> {
  try {
    const next = await tauriBridge.importCancelTask(taskId)
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function cancelAllImports(): Promise<void> {
  try {
    const next = await tauriBridge.importCancelAll()
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function dismissImportTask(taskId: number): Promise<void> {
  try {
    const next = await tauriBridge.importDismissTask(taskId)
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function dismissImportErrors(): Promise<void> {
  try {
    const next = await tauriBridge.importDismissErrors()
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function clearCompletedImports(): Promise<void> {
  try {
    const next = await tauriBridge.importClearCompleted()
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

export async function setImportConcurrency(concurrency: number): Promise<void> {
  const clamped = Math.min(16, Math.max(1, Math.floor(concurrency)))
  try {
    const next = await tauriBridge.importSetConcurrency(clamped)
    applyImportSnapshot(next)
  } catch {
    // Rust host emits localized shiro://error notification.
  }
}

/**
 * Subscribes to `tauriBridge.listenImportState` and hydrates initial local
 * import panel state while local importing is active.
 */
export function useImportPanelState(enabled: boolean) {
  const wasEnabledRef = useRef(enabled)

  useEffect(() => {
    const wasEnabled = wasEnabledRef.current
    wasEnabledRef.current = enabled
    if (!enabled) {
      if (wasEnabled) {
        resetBookImportState()
      }
      return
    }
    let active = true
    let unlisten: (() => void) | undefined

    const handleSnapshot = (next: ImportPanelSnapshot) => {
      if (!active) return
      applyImportSnapshot(next)
    }

    const init = async () => {
      try {
        const stop = await tauriBridge.listenImportState(handleSnapshot)
        if (!active) {
          stop()
          return
        }
        unlisten = stop
        const initial = await tauriBridge.importGetState()
        if (!active) return
        handleSnapshot(initial)
      } catch {
        // Ignore bridge initialization failure outside supported runtimes.
      }
    }

    void init()

    return () => {
      active = false
      unlisten?.()
    }
  }, [enabled])
}
