import type { Platform } from "@tauri-apps/plugin-os"
import type {
  BootstrapState,
  CommandErrorPayload,
  ImportPanelSnapshot,
} from "@shiro/ui-shared/api/tauri-bridge"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { FakeLibrary } from "./fake-library"

function extractCommandErrorPayload(
  error: unknown
): CommandErrorPayload | null {
  if (
    error instanceof Error &&
    error.name === "CommandError" &&
    "payload" in error
  ) {
    const payload = (error as { payload?: unknown }).payload
    if (
      typeof payload === "object" &&
      payload !== null &&
      "operationId" in payload &&
      "errorId" in payload &&
      "code" in payload &&
      "key" in payload &&
      "itemId" in payload
    ) {
      return payload as CommandErrorPayload
    }
  }
  return null
}

const RUST_ERROR_EVENT = "shiro://error"
const RUST_RUNTIME_STATE_EVENT = "shiro://runtime-state"
const RUST_IMPORT_STATE_EVENT = "shiro://import-state"
const RUST_IMPORT_OPEN_UI_EVENT = "shiro://import-open-ui"

export type DragDropPayload =
  | { type: "enter"; paths: string[]; position: { x: number; y: number } }
  | { type: "over"; position: { x: number; y: number } }
  | { type: "drop"; paths: string[]; position: { x: number; y: number } }
  | { type: "leave" }

export type InvokeCall = {
  command: string
  args?: Record<string, unknown> | undefined
}

type InvokeHandler = (args?: Record<string, unknown>) => unknown
type EventListener = (event: { payload: unknown }) => void
type BackListener = () => void

class TauriTestHost {
  private currentPlatform: Platform = "linux"
  private handlers = new Map<string, InvokeHandler>()
  private recordedCalls: InvokeCall[] = []
  private eventListeners = new Map<string, Set<EventListener>>()
  private libraryUnlisteners: (() => void)[] = []
  private resetGeneration = 0
  private backListeners = new Set<BackListener>()
  private deferBackRegistration = false
  private pendingBackRegistrations: (() => void)[] = []
  private unregisteredBackListeners = 0
  private dragDropListeners = new Set<EventListener>()
  private deferDragDropRegistration = false
  private pendingDragDropRegistrations: (() => void)[] = []
  exitCalls: number[] = []
  windowCloseCalls = 0

  setPlatform(os: Platform) {
    this.currentPlatform = os
  }

  getPlatform(): Platform {
    return this.currentPlatform
  }

  onInvoke(command: string, handler: InvokeHandler) {
    this.handlers.set(command, handler)
  }

  hasInvokeHandler(command: string): boolean {
    return this.handlers.has(command)
  }

  attachLibrary(fakeLibrary: FakeLibrary) {
    for (const unlisten of this.libraryUnlisteners) {
      unlisten()
    }
    this.libraryUnlisteners = []

    for (const [command, handler] of Object.entries(
      fakeLibrary.createTauriInvokeHandlers()
    )) {
      this.handlers.set(command, handler)
    }

    const gen = this.resetGeneration
    void fakeLibrary
      .listenImportState((snapshot) => this.emitImportState(snapshot))
      .then((unlisten) => {
        if (gen !== this.resetGeneration) {
          unlisten()
          return
        }
        this.libraryUnlisteners.push(unlisten)
      })
    void fakeLibrary
      .listenImportOpenUi(() => this.emitImportOpenUi())
      .then((unlisten) => {
        if (gen !== this.resetGeneration) {
          unlisten()
          return
        }
        this.libraryUnlisteners.push(unlisten)
      })
  }

  async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    this.recordedCalls.push({ command, args })
    const handler = this.handlers.get(command)
    if (!handler) {
      throw new Error(`Unhandled Tauri invoke command in test: ${command}`)
    }
    try {
      return (await handler(args)) as T
    } catch (error) {
      const payload = extractCommandErrorPayload(error)
      if (payload) {
        throw payload
      }
      throw error
    }
  }

  invokeCalls(command?: string): InvokeCall[] {
    if (!command) return [...this.recordedCalls]
    return this.recordedCalls.filter((call) => call.command === command)
  }

  clearInvokeCalls() {
    this.recordedCalls = []
  }

  async listen(
    eventName: string,
    listener: EventListener
  ): Promise<() => void> {
    const listeners = this.eventListeners.get(eventName) ?? new Set()
    listeners.add(listener)
    this.eventListeners.set(eventName, listeners)
    return () => {
      listeners.delete(listener)
    }
  }

  emitEvent(eventName: string, payload: unknown) {
    for (const listener of this.eventListeners.get(eventName) ?? []) {
      listener({ payload })
    }
  }

  emitRustError(event: RustErrorEvent) {
    this.emitEvent(RUST_ERROR_EVENT, event)
  }

  emitRuntimeState(state: BootstrapState) {
    this.emitEvent(RUST_RUNTIME_STATE_EVENT, state)
  }

  emitImportState(snapshot: ImportPanelSnapshot) {
    this.emitEvent(RUST_IMPORT_STATE_EVENT, snapshot)
  }

  emitImportOpenUi() {
    this.emitEvent(RUST_IMPORT_OPEN_UI_EVENT, undefined)
  }

  setDeferBackRegistration(deferred: boolean) {
    this.deferBackRegistration = deferred
  }

  flushBackRegistrations() {
    const pending = [...this.pendingBackRegistrations]
    this.pendingBackRegistrations = []
    for (const resolve of pending) {
      resolve()
    }
  }

  async registerBackButton(listener: BackListener) {
    if (this.deferBackRegistration) {
      await new Promise<void>((resolve) => {
        this.pendingBackRegistrations.push(resolve)
      })
    }
    this.backListeners.add(listener)
    return {
      unregister: async () => {
        this.backListeners.delete(listener)
        this.unregisteredBackListeners += 1
      },
    }
  }

  triggerAndroidBack() {
    for (const listener of [...this.backListeners]) {
      listener()
    }
  }

  backListenerCount(): number {
    return this.backListeners.size
  }

  backUnregisterCount(): number {
    return this.unregisteredBackListeners
  }

  setDeferDragDropRegistration(deferred: boolean) {
    this.deferDragDropRegistration = deferred
  }

  flushDragDropRegistrations() {
    const pending = [...this.pendingDragDropRegistrations]
    this.pendingDragDropRegistrations = []
    for (const resolve of pending) {
      resolve()
    }
  }

  async registerDragDrop(listener: EventListener): Promise<() => void> {
    if (this.deferDragDropRegistration) {
      await new Promise<void>((resolve) => {
        this.pendingDragDropRegistrations.push(resolve)
      })
    }
    this.dragDropListeners.add(listener)
    return () => {
      this.dragDropListeners.delete(listener)
    }
  }

  emitDragDrop(payload: DragDropPayload) {
    for (const listener of [...this.dragDropListeners]) {
      listener({ payload })
    }
  }

  dragDropListenerCount(): number {
    return this.dragDropListeners.size
  }

  async exit(code = 0) {
    this.exitCalls.push(code)
  }

  reset() {
    this.resetGeneration += 1
    this.currentPlatform = "linux"
    this.handlers.clear()
    this.recordedCalls = []
    for (const unlisten of this.libraryUnlisteners) {
      unlisten()
    }
    this.libraryUnlisteners = []
    this.eventListeners.clear()
    this.backListeners.clear()
    this.deferBackRegistration = false
    this.pendingBackRegistrations = []
    this.unregisteredBackListeners = 0
    this.dragDropListeners.clear()
    this.deferDragDropRegistration = false
    this.pendingDragDropRegistrations = []
    this.exitCalls = []
    this.windowCloseCalls = 0
  }
}

export const tauriTestHost = new TauriTestHost()
