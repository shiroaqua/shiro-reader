import type { Platform } from "@tauri-apps/plugin-os"
import type {
  BootstrapState,
  CommandErrorPayload,
  ImportPanelSnapshot,
} from "@shiro/ui-shared/api/tauri-bridge"
import type {
  BookmarkItem,
  HighlightItem,
} from "@shiro/ui-shared/features/reader/contracts/annotations"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type {
  ArchivedItem,
  Book,
  BookDetail,
  BookSyncState,
  BookTagIndexEntry,
  GroupTreeNode,
  TagTreeNode,
} from "@shiro/ui-shared/lib/types"
import { getRegionItemKey } from "@shiro/ui-shared/region/keyed-diff"
import {
  isKeyedRegion,
  toRegionKey,
  type KeyedRegionKind,
  type LibraryRegion,
  type LibraryRegionFrame,
  type RegionItemMap,
  type RegionKey,
} from "@shiro/ui-shared/region/types"
import type { FakeLibrary } from "./fake-library"

export const SERIALIZE_TO_IPC_FN = "__TAURI_TO_IPC_KEY__"

export class MockChannel<T = unknown> {
  readonly id: number
  private handler: (response: T) => void

  constructor(onmessage?: (response: T) => void) {
    this.id = tauriTestHost.allocateChannelId()
    this.handler = onmessage ?? (() => {})
  }

  get onmessage(): (response: T) => void {
    return this.handler
  }

  set onmessage(handler: (response: T) => void) {
    this.handler = handler
  }

  send(message: T): void {
    this.handler(message)
  }

  [SERIALIZE_TO_IPC_FN](): string {
    return `__CHANNEL__:${this.id}`
  }

  toJSON(): string {
    return `__CHANNEL__:${this.id}`
  }
}

export interface ChannelSink<T = LibraryRegionFrame> {
  onmessage: (response: T) => void
}

function isChannelSink(
  value: unknown
): value is ChannelSink<LibraryRegionFrame> {
  return (
    typeof value === "object" &&
    value !== null &&
    "onmessage" in value &&
    typeof (value as { onmessage?: unknown }).onmessage === "function"
  )
}

export interface LibraryRegionProvider {
  projectBookshelf(): Book[]
  projectArchivedItems(): ArchivedItem[]
  projectGroupTree?(): GroupTreeNode[]
  projectTagTree(): TagTreeNode[]
  projectBookshelfTagIndex(): BookTagIndexEntry[]
  projectBookDetail(bookId: string): BookDetail | null
  projectBookBookmarks(bookId: string): BookmarkItem[]
  projectBookHighlights(bookId: string): HighlightItem[]
  isBookArchived(bookId: string): boolean
  getBookFileState(bookId: string): {
    readonly syncState: BookSyncState
    readonly hasLocalFile: boolean
  } | null
}

export interface ReaderAnnotationRegionProvider {
  projectBookBookmarks(bookId: string): BookmarkItem[]
  projectBookHighlights(bookId: string): HighlightItem[]
}

export interface RegionInvalidationOptions {
  readonly includeAllActiveBookDetails?: boolean | undefined
}

export interface RegionHostController {
  connectSession(channel: ChannelSink<LibraryRegionFrame>): void
  subscribeRegion(region: LibraryRegion): void
  unsubscribeRegion(region: LibraryRegion): void
  invalidateRegions(
    regions: readonly LibraryRegion[],
    options?: RegionInvalidationOptions
  ): void
}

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

interface HostKeyedCacheEntry {
  rev: number
  byKey: Map<string, string>
}

class TauriTestHost implements RegionHostController {
  private currentPlatform: Platform = "linux"
  private handlers = new Map<string, InvokeHandler>()
  private defaultSessionHandlersInstalled = false
  private recordedCalls: InvokeCall[] = []
  private eventListeners = new Map<string, Set<EventListener>>()
  private libraryUnlisteners: (() => void)[] = []
  private resetGeneration = 0
  private nextChannelId = 0
  private activeChannel: ChannelSink<LibraryRegionFrame> | null = null
  private libraryProvider: LibraryRegionProvider | null = null
  private readerAnnotationProvider: ReaderAnnotationRegionProvider | null = null
  private subscribedRegions = new Map<RegionKey, LibraryRegion>()
  private keyedCaches = new Map<RegionKey, HostKeyedCacheEntry>()
  private snapshotRevs = new Map<RegionKey, number>()
  private backListeners = new Set<BackListener>()
  private deferBackRegistration = false
  private pendingBackRegistrations: (() => void)[] = []
  private unregisteredBackListeners = 0
  private dragDropListeners = new Set<EventListener>()
  private deferDragDropRegistration = false
  private pendingDragDropRegistrations: (() => void)[] = []
  exitCalls: number[] = []
  windowCloseCalls = 0

  allocateChannelId(): number {
    this.nextChannelId += 1
    return this.nextChannelId
  }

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

  getActiveChannel(): ChannelSink<LibraryRegionFrame> | null {
    return this.activeChannel
  }

  setActiveChannel(channel: ChannelSink<LibraryRegionFrame> | null) {
    this.activeChannel = channel
  }

  pushRegionFrame(frame: LibraryRegionFrame) {
    if (!this.activeChannel) {
      throw new Error("No active Tauri region Channel registered in test host")
    }
    this.activeChannel.onmessage(frame)
  }

  isRegionSubscribed(region: LibraryRegion): boolean {
    return this.subscribedRegions.has(toRegionKey(region))
  }

  getSubscribedRegions(): LibraryRegion[] {
    return [...this.subscribedRegions.values()]
  }

  getBookFileState(bookId: string): {
    readonly syncState: BookSyncState
    readonly hasLocalFile: boolean
  } | null {
    return this.libraryProvider?.getBookFileState(bookId) ?? null
  }

  attachLibrary(fakeLibrary: FakeLibrary) {
    for (const unlisten of this.libraryUnlisteners) {
      unlisten()
    }
    this.libraryUnlisteners = []
    this.libraryProvider = fakeLibrary
    fakeLibrary.bindRegionHost(this)

    for (const [command, handler] of Object.entries(
      fakeLibrary.createTauriInvokeHandlers()
    )) {
      this.handlers.set(command, handler)
    }
    this.installDefaultSessionHandlers(true)

    const unsubscribe = fakeLibrary.subscribeHostEvents({
      onImportState: (snapshot) => this.emitImportState(snapshot),
      onRustError: (event) => this.emitRustError(event),
    })
    this.libraryUnlisteners.push(unsubscribe)
    this.libraryUnlisteners.push(() => {
      fakeLibrary.unbindRegionHost(this)
    })
  }

  attachReaderAnnotations(provider: ReaderAnnotationRegionProvider) {
    this.readerAnnotationProvider = provider
    this.installDefaultSessionHandlers(false)
  }

  connectSession(channel: ChannelSink<LibraryRegionFrame>) {
    this.subscribedRegions.clear()
    this.keyedCaches.clear()
    this.snapshotRevs.clear()
    this.activeChannel = channel
  }

  subscribeRegion(region: LibraryRegion) {
    const key = toRegionKey(region)
    this.subscribedRegions.set(key, region)

    if (isKeyedRegion(region)) {
      const items = this.projectKeyedRegion(region)
      const existing = this.keyedCaches.get(key)
      const rev = existing ? existing.rev : 1
      const byKey = new Map<string, string>()
      for (const item of items) {
        const itemKey = getRegionItemKey(region.kind, item)
        byKey.set(itemKey, JSON.stringify(item))
      }
      this.keyedCaches.set(key, { rev, byKey })
      this.activeChannel?.onmessage({
        frame: "snapshot",
        region,
        rev,
        data: items,
      } as LibraryRegionFrame)
      return
    }

    const rev = this.snapshotRevs.get(key) ?? 1
    this.snapshotRevs.set(key, rev)
    if (region.kind === "group_tree") {
      const data = this.libraryProvider?.projectGroupTree?.() ?? []
      this.activeChannel?.onmessage({
        frame: "snapshot",
        region,
        rev,
        data,
      })
      return
    }
    if (region.kind === "tag_tree") {
      const data = this.libraryProvider?.projectTagTree() ?? []
      this.activeChannel?.onmessage({
        frame: "snapshot",
        region,
        rev,
        data,
      })
      return
    }

    const data = this.libraryProvider?.projectBookDetail(region.bookId) ?? null
    this.activeChannel?.onmessage({
      frame: "snapshot",
      region,
      rev,
      data,
    })
  }

  unsubscribeRegion(region: LibraryRegion) {
    const key = toRegionKey(region)
    this.subscribedRegions.delete(key)
    this.keyedCaches.delete(key)
    this.snapshotRevs.delete(key)
  }

  invalidateRegions(
    regions: readonly LibraryRegion[],
    options?: RegionInvalidationOptions
  ) {
    if (!this.activeChannel) {
      return
    }

    const targetKeys = new Set<RegionKey>()
    for (const region of regions) {
      const key = toRegionKey(region)
      if (this.subscribedRegions.has(key)) {
        targetKeys.add(key)
      }
    }
    if (options?.includeAllActiveBookDetails) {
      for (const [key, region] of this.subscribedRegions.entries()) {
        if (region.kind === "book_detail") {
          targetKeys.add(key)
        }
      }
    }

    for (const key of targetKeys) {
      const region = this.subscribedRegions.get(key)
      if (!region || !this.activeChannel) continue

      if (isKeyedRegion(region)) {
        const items = this.projectKeyedRegion(region)
        const cache = this.keyedCaches.get(key)
        const nextByKey = new Map<
          string,
          { readonly item: RegionItemMap[KeyedRegionKind]; readonly json: string }
        >()
        for (const item of items) {
          const itemKey = getRegionItemKey(region.kind, item)
          nextByKey.set(itemKey, { item, json: JSON.stringify(item) })
        }

        if (!cache) {
          const byKey = new Map<string, string>()
          for (const [itemKey, entry] of nextByKey.entries()) {
            byKey.set(itemKey, entry.json)
          }
          this.keyedCaches.set(key, { rev: 1, byKey })
          this.activeChannel.onmessage({
            frame: "snapshot",
            region,
            rev: 1,
            data: items,
          } as LibraryRegionFrame)
          continue
        }

        const upserts: RegionItemMap[KeyedRegionKind][] = []
        const removed: string[] = []
        for (const [itemKey, entry] of nextByKey.entries()) {
          if (cache.byKey.get(itemKey) !== entry.json) {
            upserts.push(entry.item)
          }
        }
        for (const prevKey of cache.byKey.keys()) {
          if (!nextByKey.has(prevKey)) {
            removed.push(prevKey)
          }
        }
        if (upserts.length === 0 && removed.length === 0) {
          continue
        }

        const baseRev = cache.rev
        const rev = baseRev + 1
        const updatedMap = new Map<string, string>()
        for (const [itemKey, entry] of nextByKey.entries()) {
          updatedMap.set(itemKey, entry.json)
        }
        cache.rev = rev
        cache.byKey = updatedMap

        this.activeChannel.onmessage({
          frame: "keyed_diff",
          region,
          baseRev,
          rev,
          upserts,
          removed,
        } as LibraryRegionFrame)
        continue
      }

      const rev = (this.snapshotRevs.get(key) ?? 0) + 1
      this.snapshotRevs.set(key, rev)
      if (region.kind === "group_tree") {
        const data = this.libraryProvider?.projectGroupTree?.() ?? []
        this.activeChannel.onmessage({
          frame: "snapshot",
          region,
          rev,
          data,
        })
      } else if (region.kind === "tag_tree") {
        const data = this.libraryProvider?.projectTagTree() ?? []
        this.activeChannel.onmessage({
          frame: "snapshot",
          region,
          rev,
          data,
        })
      } else {
        const data =
          this.libraryProvider?.projectBookDetail(region.bookId) ?? null
        this.activeChannel.onmessage({
          frame: "snapshot",
          region,
          rev,
          data,
        })
      }
    }
  }

  private installDefaultSessionHandlers(forceReplace: boolean) {
    if (
      forceReplace ||
      (!this.defaultSessionHandlersInstalled &&
        !this.handlers.has("library_session_connect"))
    ) {
      this.handlers.set("library_session_connect", (args) => {
        const channel = args?.channel
        if (!isChannelSink(channel)) {
          throw new Error("Expected Tauri Channel in library_session_connect")
        }
        this.connectSession(channel)
      })
    }
    if (
      forceReplace ||
      (!this.defaultSessionHandlersInstalled &&
        !this.handlers.has("library_subscribe"))
    ) {
      this.handlers.set("library_subscribe", (args) => {
        this.subscribeRegion(args?.region as LibraryRegion)
      })
    }
    if (
      forceReplace ||
      (!this.defaultSessionHandlersInstalled &&
        !this.handlers.has("library_unsubscribe"))
    ) {
      this.handlers.set("library_unsubscribe", (args) => {
        this.unsubscribeRegion(args?.region as LibraryRegion)
      })
    }
    this.defaultSessionHandlersInstalled = true
  }

  private projectKeyedRegion(
    region: Extract<LibraryRegion, { readonly kind: KeyedRegionKind }>
  ): RegionItemMap[KeyedRegionKind][] {
    switch (region.kind) {
      case "bookshelf":
        return this.libraryProvider?.projectBookshelf() ?? []
      case "archived_items":
        return this.libraryProvider?.projectArchivedItems() ?? []
      case "bookshelf_tag_index":
        return this.libraryProvider?.projectBookshelfTagIndex() ?? []
      case "book_bookmarks": {
        if (this.libraryProvider?.isBookArchived(region.bookId)) {
          return []
        }
        const byId = new Map<string, BookmarkItem>()
        for (const item of this.libraryProvider?.projectBookBookmarks(
          region.bookId
        ) ?? []) {
          byId.set(item.id, item)
        }
        for (const item of this.readerAnnotationProvider?.projectBookBookmarks(
          region.bookId
        ) ?? []) {
          byId.set(item.id, item)
        }
        return [...byId.values()]
      }
      case "book_highlights": {
        if (this.libraryProvider?.isBookArchived(region.bookId)) {
          return []
        }
        const byId = new Map<string, HighlightItem>()
        for (const item of this.libraryProvider?.projectBookHighlights(
          region.bookId
        ) ?? []) {
          byId.set(item.id, item)
        }
        for (const item of this.readerAnnotationProvider?.projectBookHighlights(
          region.bookId
        ) ?? []) {
          byId.set(item.id, item)
        }
        return [...byId.values()]
      }
    }
  }

  async invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
    this.recordedCalls.push({ command, args })
    const handler = this.handlers.get(command)
    if (!handler) {
      throw new Error(`Unhandled Tauri invoke command in test: ${command}`)
    }
    const channelArg =
      command === "library_session_connect" && isChannelSink(args?.channel)
        ? args.channel
        : null
    try {
      const result = (await handler(args)) as T
      if (channelArg !== null && this.activeChannel !== channelArg) {
        this.activeChannel = channelArg
      }
      return result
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
    this.defaultSessionHandlersInstalled = false
    this.recordedCalls = []
    for (const unlisten of this.libraryUnlisteners) {
      unlisten()
    }
    this.libraryUnlisteners = []
    this.libraryProvider = null
    this.readerAnnotationProvider = null
    this.activeChannel = null
    this.subscribedRegions.clear()
    this.keyedCaches.clear()
    this.snapshotRevs.clear()
    this.nextChannelId = 0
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
