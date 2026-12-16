import { useCallback, useSyncExternalStore } from "react"
import { Channel } from "@tauri-apps/api/core"
import type { UnlistenFn } from "@tauri-apps/api/event"
import { commands, events } from "@shiro/ui-shared/api/bindings"
import type {
  ConflictInboxItem,
  CrossDeviceProgressPrompt,
  GroupTreeNode,
  SyncStatusSnapshot,
  TagTreeNode,
  UUID,
} from "@shiro/ui-shared/lib/types"
import {
  applyKeyedDiff,
  createKeyedSnapshotState,
  getRegionItemKey,
  type KeyedCollectionState,
} from "./keyed-diff"
import {
  isKeyedRegion,
  toRegionKey,
  type CasTransferProgressSnapshot,
  type ClientNotificationEvent,
  type KeyedRegionKind,
  type LibraryRegion,
  type LibraryRegionActiveState,
  type LibraryRegionFrame,
  type LibraryRegionIdleState,
  type LibraryRegionLoadingState,
  type RegionItemMap,
  type RegionKey,
  type RegionValue,
  type SubscribeRegionOptions,
} from "./types"

export const REGION_UNSUBSCRIBE_GRACE_MS = 50

export const IDLE_REGION_STATE: LibraryRegionIdleState = Object.freeze({
  status: "idle",
  isLoading: false,
  isReady: false,
  data: undefined,
  rev: null,
})

export const LOADING_REGION_STATE: LibraryRegionLoadingState = Object.freeze({
  status: "loading",
  isLoading: true,
  isReady: false,
  data: undefined,
  rev: null,
})

type InternalSlotListener = (state: LibraryRegionActiveState<unknown>) => void

interface RegionSlot {
  readonly key: RegionKey
  readonly region: LibraryRegion
  state: LibraryRegionActiveState<unknown>
  keyedCache: KeyedCollectionState<unknown> | null
  readonly listeners: Set<InternalSlotListener>
  unsubscribeTimer: ReturnType<typeof setTimeout> | null
  subscribeRequested: boolean
  subscribeInFlight: boolean
  backendSubscribed: boolean
  gapResubscribePending: boolean
}

class RegionStoreController {
  private readonly slots = new Map<RegionKey, RegionSlot>()
  private channel: Channel<LibraryRegionFrame> | null = null
  private connected = false
  private controlChain: Promise<void> = Promise.resolve()
  private epoch = 0
  private reconnectScheduledEpoch: number | null = null

  getState<R extends LibraryRegion>(
    region: R
  ): LibraryRegionActiveState<RegionValue<R>> {
    const slot = this.slots.get(toRegionKey(region))
    if (!slot) {
      return LOADING_REGION_STATE
    }
    return slot.state as LibraryRegionActiveState<RegionValue<R>>
  }

  getSnapshot<R extends LibraryRegion>(
    region: R
  ): RegionValue<R> | undefined {
    const state = this.getState(region)
    return state.status === "ready" ? state.data : undefined
  }

  subscribe<R extends LibraryRegion>(
    region: R,
    listener: (state: LibraryRegionActiveState<RegionValue<R>>) => void,
    options?: SubscribeRegionOptions
  ): () => void {
    const key = toRegionKey(region)
    const typedListener = listener as InternalSlotListener
    let slot = this.slots.get(key)

    if (slot) {
      if (slot.unsubscribeTimer !== null) {
        clearTimeout(slot.unsubscribeTimer)
        slot.unsubscribeTimer = null
      }
      slot.listeners.add(typedListener)
      slot.subscribeRequested = true
      if (!slot.backendSubscribed && !slot.subscribeInFlight) {
        this.enqueueSubscribe(slot)
      }
    } else {
      slot = {
        key,
        region,
        state: LOADING_REGION_STATE,
        keyedCache: null,
        listeners: new Set<InternalSlotListener>([typedListener]),
        unsubscribeTimer: null,
        subscribeRequested: true,
        subscribeInFlight: false,
        backendSubscribed: false,
        gapResubscribePending: false,
      }
      this.slots.set(key, slot)
      this.enqueueSubscribe(slot)
    }

    if (options?.immediate) {
      listener(slot.state as LibraryRegionActiveState<RegionValue<R>>)
    }

    const boundSlot = slot
    const graceMs = options?.graceMs ?? REGION_UNSUBSCRIBE_GRACE_MS
    let subscribed = true

    return () => {
      if (!subscribed) return
      subscribed = false

      boundSlot.listeners.delete(typedListener)
      if (this.slots.get(key) !== boundSlot) {
        return
      }
      if (boundSlot.listeners.size > 0) {
        return
      }

      if (
        graceMs <= 0 ||
        (!boundSlot.backendSubscribed && !boundSlot.subscribeInFlight)
      ) {
        this.finalizeSlotUnsubscribe(boundSlot)
        return
      }

      if (boundSlot.unsubscribeTimer !== null) {
        clearTimeout(boundSlot.unsubscribeTimer)
      }
      boundSlot.unsubscribeTimer = setTimeout(() => {
        boundSlot.unsubscribeTimer = null
        if (
          boundSlot.listeners.size === 0 &&
          this.slots.get(key) === boundSlot
        ) {
          this.finalizeSlotUnsubscribe(boundSlot)
        }
      }, graceMs)
    }
  }

  reset(): void {
    this.epoch += 1
    const resetEpoch = this.epoch
    this.channel = null
    this.connected = false
    this.controlChain = Promise.resolve()
    this.reconnectScheduledEpoch = null

    const slotsToNotify: RegionSlot[] = []
    for (const [key, slot] of [...this.slots.entries()]) {
      if (slot.unsubscribeTimer !== null) {
        clearTimeout(slot.unsubscribeTimer)
        slot.unsubscribeTimer = null
      }
      slot.keyedCache = null
      slot.subscribeInFlight = false
      slot.backendSubscribed = false
      slot.gapResubscribePending = false

      if (slot.listeners.size === 0) {
        slot.subscribeRequested = false
        this.slots.delete(key)
        continue
      }

      slot.subscribeRequested = true
      if (slot.state !== LOADING_REGION_STATE) {
        slot.state = LOADING_REGION_STATE
        slotsToNotify.push(slot)
      }
    }

    for (const slot of slotsToNotify) {
      this.notifySlotListeners(slot)
    }

    if (this.slots.size > 0) {
      this.reconnectScheduledEpoch = resetEpoch
      queueMicrotask(() => {
        if (
          this.epoch !== resetEpoch ||
          this.reconnectScheduledEpoch !== resetEpoch
        ) {
          return
        }
        this.reconnectScheduledEpoch = null
        for (const slot of this.slots.values()) {
          if (
            slot.listeners.size > 0 &&
            slot.subscribeRequested &&
            !slot.backendSubscribed &&
            !slot.subscribeInFlight
          ) {
            this.enqueueSubscribe(slot)
          }
        }
      })
    }
  }

  resetForTest(): void {
    this.epoch += 1
    this.channel = null
    this.connected = false
    this.controlChain = Promise.resolve()
    this.reconnectScheduledEpoch = null

    for (const slot of this.slots.values()) {
      if (slot.unsubscribeTimer !== null) {
        clearTimeout(slot.unsubscribeTimer)
        slot.unsubscribeTimer = null
      }
      slot.subscribeRequested = false
      slot.subscribeInFlight = false
      slot.backendSubscribed = false
      slot.gapResubscribePending = false
      slot.listeners.clear()
    }
    this.slots.clear()
  }

  private finalizeSlotUnsubscribe(slot: RegionSlot): void {
    if (slot.unsubscribeTimer !== null) {
      clearTimeout(slot.unsubscribeTimer)
      slot.unsubscribeTimer = null
    }
    if (this.slots.get(slot.key) === slot) {
      this.slots.delete(slot.key)
    }
    slot.subscribeRequested = false
    slot.gapResubscribePending = false

    const taskEpoch = this.epoch
    this.enqueueTask(async () => {
      if (
        this.epoch !== taskEpoch ||
        !this.connected ||
        !slot.backendSubscribed
      ) {
        return
      }
      slot.backendSubscribed = false
      await commands.libraryUnsubscribe(slot.region)
    })
  }

  private enqueueSubscribe(slot: RegionSlot): void {
    if (
      slot.subscribeInFlight ||
      slot.backendSubscribed ||
      !slot.subscribeRequested
    ) {
      return
    }
    slot.subscribeInFlight = true
    const taskEpoch = this.epoch

    this.enqueueTask(async () => {
      try {
        if (this.epoch !== taskEpoch || !slot.subscribeRequested) {
          return
        }
        await this.ensureConnected(taskEpoch)
        if (
          this.epoch !== taskEpoch ||
          !slot.subscribeRequested ||
          !this.connected ||
          slot.backendSubscribed
        ) {
          return
        }
        slot.backendSubscribed = true
        try {
          await commands.librarySubscribe(slot.region)
        } catch (error) {
          if (this.epoch === taskEpoch) {
            slot.backendSubscribed = false
          }
          throw error
        }
      } finally {
        if (this.epoch === taskEpoch) {
          slot.subscribeInFlight = false
        }
      }
    })
  }

  private enqueueGapResubscribe(slot: RegionSlot): void {
    if (slot.gapResubscribePending || !slot.subscribeRequested) {
      return
    }
    slot.gapResubscribePending = true
    const taskEpoch = this.epoch

    this.enqueueTask(async () => {
      try {
        if (
          this.epoch !== taskEpoch ||
          !slot.subscribeRequested ||
          !slot.gapResubscribePending
        ) {
          return
        }
        await this.ensureConnected(taskEpoch)
        if (
          this.epoch !== taskEpoch ||
          !slot.subscribeRequested ||
          !this.connected ||
          !slot.gapResubscribePending
        ) {
          return
        }
        const wasBackendSubscribed = slot.backendSubscribed
        slot.backendSubscribed = true
        try {
          await commands.librarySubscribe(slot.region)
        } catch (error) {
          if (this.epoch === taskEpoch) {
            slot.backendSubscribed = wasBackendSubscribed
          }
          throw error
        }
      } finally {
        if (this.epoch === taskEpoch) {
          slot.gapResubscribePending = false
        }
      }
    })
  }

  private async ensureConnected(taskEpoch: number): Promise<void> {
    if (this.connected && this.channel !== null) {
      return
    }
    const channel = new Channel<LibraryRegionFrame>()
    channel.onmessage = (frame) => {
      if (this.epoch !== taskEpoch || this.channel !== channel) {
        return
      }
      this.handleFrame(frame)
    }
    this.channel = channel

    try {
      await commands.librarySessionConnect(channel)
      if (this.epoch !== taskEpoch || this.channel !== channel) {
        return
      }
      this.connected = true
      for (const other of this.slots.values()) {
        if (
          other.subscribeRequested &&
          !other.backendSubscribed &&
          !other.subscribeInFlight
        ) {
          this.enqueueSubscribe(other)
        }
      }
    } catch (error) {
      if (this.channel === channel) {
        this.channel = null
        this.connected = false
      }
      throw error
    }
  }

  private enqueueTask(task: () => Promise<void>): void {
    const next = this.controlChain.then(task)
    this.controlChain = next.catch(() => {})
  }

  private handleFrame(frame: LibraryRegionFrame): void {
    const key = toRegionKey(frame.region)
    const slot = this.slots.get(key)
    if (!slot || !slot.subscribeRequested) {
      return
    }

    if (frame.frame === "snapshot") {
      slot.gapResubscribePending = false
      if (isKeyedRegion(frame.region)) {
        if (!isKeyedRegion(frame.region)) {
      return
    }
    const kind = frame.region.kind
        const items = frame.data as readonly RegionItemMap[KeyedRegionKind][]
        const cache = createKeyedSnapshotState(frame.rev, items, (item) =>
          getRegionItemKey(kind, item)
        )
        slot.keyedCache = cache
        slot.state = Object.freeze({
          status: "ready",
          isLoading: false,
          isReady: true,
          data: cache.items,
          rev: frame.rev,
        })
      } else if (frame.region.kind === "group_tree") {
        slot.keyedCache = null
        slot.state = Object.freeze({
          status: "ready",
          isLoading: false,
          isReady: true,
          data: Array.from(frame.data as readonly GroupTreeNode[]),
          rev: frame.rev,
        })
      } else if (frame.region.kind === "tag_tree") {
        slot.keyedCache = null
        slot.state = Object.freeze({
          status: "ready",
          isLoading: false,
          isReady: true,
          data: Array.from(frame.data as readonly TagTreeNode[]),
          rev: frame.rev,
        })
      } else {
        slot.keyedCache = null
        slot.state = Object.freeze({
          status: "ready",
          isLoading: false,
          isReady: true,
          data: frame.data,
          rev: frame.rev,
        })
      }
      this.notifySlotListeners(slot)
      return
    }

    if (!isKeyedRegion(frame.region)) {
      return
    }
    const kind = frame.region.kind
    const currentCache = slot.keyedCache as
      | KeyedCollectionState<RegionItemMap[KeyedRegionKind]>
      | null
    const diffPatch = frame as {
      readonly baseRev: number
      readonly rev: number
      readonly upserts: readonly RegionItemMap[KeyedRegionKind][]
      readonly removed: readonly string[]
    }
    const outcome = applyKeyedDiff(currentCache, diffPatch, (item) =>
      getRegionItemKey(kind, item)
    )
    if (outcome.status === "gap") {
      this.enqueueGapResubscribe(slot)
      return
    }

    slot.keyedCache = outcome.state
    const prevState = slot.state
    slot.state = Object.freeze({
      status: "ready",
      isLoading: false,
      isReady: true,
      data: outcome.state.items,
      rev: outcome.state.rev,
    })

    if (
      outcome.changed ||
      prevState.status !== "ready" ||
      prevState.rev !== outcome.state.rev
    ) {
      this.notifySlotListeners(slot)
    }
  }

  private notifySlotListeners(slot: RegionSlot): void {
    const currentState = slot.state
    for (const listener of [...slot.listeners]) {
      listener(currentState)
    }
  }
}

const regionStore = new RegionStoreController()

export function getRegionState<R extends LibraryRegion>(
  region: R
): LibraryRegionActiveState<RegionValue<R>> {
  return regionStore.getState(region)
}

export function getRegionSnapshot<R extends LibraryRegion>(
  region: R
): RegionValue<R> | undefined {
  return regionStore.getSnapshot(region)
}

export function subscribeRegion<R extends LibraryRegion>(
  region: R,
  listener: (state: LibraryRegionActiveState<RegionValue<R>>) => void,
  options?: SubscribeRegionOptions
): () => void {
  return regionStore.subscribe(region, listener, options)
}

export function resetRegionStore(): void {
  regionStore.reset()
}

export function resetRegionStoreForTest(): void {
  regionStore.resetForTest()
}

const DEFAULT_SYNC_STATUS: SyncStatusSnapshot = Object.freeze({
  connection: Object.freeze({ state: "offline_local_only" as const }),
})

const EMPTY_CONFLICT_INBOX: readonly ConflictInboxItem[] = Object.freeze([])

const DEFAULT_CAS_TRANSFER_PROGRESS: CasTransferProgressSnapshot =
  Object.freeze({
    total_pending: 0,
    completed: 0,
  })

function syncStatusEquals(
  a: SyncStatusSnapshot,
  b: SyncStatusSnapshot
): boolean {
  const ca = a.connection
  const cb = b.connection
  if (ca.state !== cb.state) {
    return false
  }
  switch (ca.state) {
    case "offline_local_only":
    case "connecting":
    case "authenticating":
      return true
    case "catching_up":
      return cb.state === "catching_up" && ca.target_seq === cb.target_seq
    case "local_rebasing":
      return cb.state === "local_rebasing" && ca.target_seq === cb.target_seq
    case "online_full_duplex":
      return (
        cb.state === "online_full_duplex" &&
        ca.active_reading === cb.active_reading &&
        ca.clock_drift_paused === cb.clock_drift_paused
      )
  }
}

class ClientNotificationStoreController {
  private syncStatus: SyncStatusSnapshot = DEFAULT_SYNC_STATUS
  private conflictInbox: readonly ConflictInboxItem[] = EMPTY_CONFLICT_INBOX
  private readonly crossDeviceProgressByBook = new Map<
    UUID,
    CrossDeviceProgressPrompt
  >()
  private casTransferProgress: CasTransferProgressSnapshot =
    DEFAULT_CAS_TRANSFER_PROGRESS

  private readonly syncStatusListeners = new Set<() => void>()
  private readonly conflictInboxListeners = new Set<() => void>()
  private readonly crossDeviceProgressListeners = new Map<
    UUID,
    Set<() => void>
  >()
  private readonly casTransferProgressListeners = new Set<() => void>()

  private dataEpoch = 0
  private listenerEpoch = 0
  private syncStatusVersion = 0
  private conflictInboxVersion = 0
  private syncStatusHydrated = false
  private conflictInboxHydrated = false
  private syncStateListenPending = false
  private clientNotificationsListenPending = false
  private unlistenSyncState: UnlistenFn | null = null
  private unlistenClientNotifications: UnlistenFn | null = null

  getSyncStatus(): SyncStatusSnapshot {
    return this.syncStatus
  }

  getConflictInbox(): readonly ConflictInboxItem[] {
    return this.conflictInbox
  }

  getCrossDeviceProgress(bookId: UUID): CrossDeviceProgressPrompt | null {
    return this.crossDeviceProgressByBook.get(bookId) ?? null
  }

  getCasTransferProgress(): CasTransferProgressSnapshot {
    return this.casTransferProgress
  }

  subscribeSyncStatus(listener: () => void): () => void {
    this.syncStatusListeners.add(listener)
    this.ensureListening()
    this.hydrateSyncStatus()
    return () => {
      this.syncStatusListeners.delete(listener)
      this.cleanupIfIdle()
    }
  }

  subscribeConflictInbox(listener: () => void): () => void {
    this.conflictInboxListeners.add(listener)
    this.ensureListening()
    this.hydrateConflictInbox()
    return () => {
      this.conflictInboxListeners.delete(listener)
      this.cleanupIfIdle()
    }
  }

  subscribeCrossDeviceProgress(bookId: UUID, listener: () => void): () => void {
    let listeners = this.crossDeviceProgressListeners.get(bookId)
    if (!listeners) {
      listeners = new Set<() => void>()
      this.crossDeviceProgressListeners.set(bookId, listeners)
    }
    listeners.add(listener)
    this.ensureListening()
    return () => {
      const active = this.crossDeviceProgressListeners.get(bookId)
      if (active) {
        active.delete(listener)
        if (active.size === 0) {
          this.crossDeviceProgressListeners.delete(bookId)
        }
      }
      this.cleanupIfIdle()
    }
  }

  subscribeCasTransferProgress(listener: () => void): () => void {
    this.casTransferProgressListeners.add(listener)
    this.ensureListening()
    return () => {
      this.casTransferProgressListeners.delete(listener)
      this.cleanupIfIdle()
    }
  }

  dismissCrossDeviceProgress(bookId: UUID): void {
    if (!this.crossDeviceProgressByBook.delete(bookId)) {
      return
    }
    const listeners = this.crossDeviceProgressListeners.get(bookId)
    if (listeners) {
      this.notifyListeners(listeners)
    }
  }

  resetForWorkspaceSwitch(): void {
    this.dataEpoch += 1
    this.syncStatusVersion += 1
    this.conflictInboxVersion += 1
    this.syncStatusHydrated = false
    this.conflictInboxHydrated = false

    const syncChanged = !syncStatusEquals(this.syncStatus, DEFAULT_SYNC_STATUS)
    this.syncStatus = DEFAULT_SYNC_STATUS

    const conflictChanged = this.conflictInbox.length > 0
    this.conflictInbox = EMPTY_CONFLICT_INBOX

    const clearedBookIds = [...this.crossDeviceProgressByBook.keys()]
    this.crossDeviceProgressByBook.clear()

    const casChanged =
      this.casTransferProgress.total_pending !== 0 ||
      this.casTransferProgress.completed !== 0
    this.casTransferProgress = DEFAULT_CAS_TRANSFER_PROGRESS

    if (syncChanged) {
      this.notifyListeners(this.syncStatusListeners)
    }
    if (conflictChanged) {
      this.notifyListeners(this.conflictInboxListeners)
    }
    for (const bookId of clearedBookIds) {
      const listeners = this.crossDeviceProgressListeners.get(bookId)
      if (listeners) {
        this.notifyListeners(listeners)
      }
    }
    if (casChanged) {
      this.notifyListeners(this.casTransferProgressListeners)
    }

    if (this.hasAnyListeners()) {
      this.ensureListening()
      if (this.syncStatusListeners.size > 0) {
        this.hydrateSyncStatus()
      }
      if (this.conflictInboxListeners.size > 0) {
        this.hydrateConflictInbox()
      }
    }
  }

  resetForTest(): void {
    this.dataEpoch += 1
    this.syncStatusVersion = 0
    this.conflictInboxVersion = 0
    this.syncStatusHydrated = false
    this.conflictInboxHydrated = false
    this.teardownListeners()
    this.syncStatus = DEFAULT_SYNC_STATUS
    this.conflictInbox = EMPTY_CONFLICT_INBOX
    this.crossDeviceProgressByBook.clear()
    this.casTransferProgress = DEFAULT_CAS_TRANSFER_PROGRESS
    this.syncStatusListeners.clear()
    this.conflictInboxListeners.clear()
    this.crossDeviceProgressListeners.clear()
    this.casTransferProgressListeners.clear()
  }

  private hasAnyListeners(): boolean {
    return (
      this.syncStatusListeners.size > 0 ||
      this.conflictInboxListeners.size > 0 ||
      this.crossDeviceProgressListeners.size > 0 ||
      this.casTransferProgressListeners.size > 0
    )
  }

  private cleanupIfIdle(): void {
    if (this.hasAnyListeners()) {
      return
    }
    this.syncStatusHydrated = false
    this.conflictInboxHydrated = false
    this.teardownListeners()
  }

  private teardownListeners(): void {
    this.listenerEpoch += 1
    this.syncStateListenPending = false
    this.clientNotificationsListenPending = false
    const unlistenSync = this.unlistenSyncState
    const unlistenNotifications = this.unlistenClientNotifications
    this.unlistenSyncState = null
    this.unlistenClientNotifications = null
    unlistenSync?.()
    unlistenNotifications?.()
  }

  private attachListener(
    start: () => Promise<UnlistenFn>,
    attachEpoch: number,
    onAttach: (unlisten: UnlistenFn) => void,
    onError: () => void
  ): void {
    try {
      void start()
        .then((unlisten) => {
          if (this.listenerEpoch !== attachEpoch || !this.hasAnyListeners()) {
            unlisten()
            return
          }
          onAttach(unlisten)
        })
        .catch(() => {
          if (this.listenerEpoch === attachEpoch) {
            onError()
          }
        })
    } catch {
      if (this.listenerEpoch === attachEpoch) {
        onError()
      }
    }
  }

  private ensureListening(): void {
    if (!this.hasAnyListeners()) {
      return
    }
    const attachEpoch = this.listenerEpoch

    if (!this.unlistenSyncState && !this.syncStateListenPending) {
      this.syncStateListenPending = true
      this.attachListener(
        () =>
          events.shiroSyncState.listen((event) => {
            if (this.listenerEpoch === attachEpoch) {
              this.applySyncStatus(event.payload)
            }
          }),
        attachEpoch,
        (unlisten) => {
          this.syncStateListenPending = false
          this.unlistenSyncState = unlisten
        },
        () => {
          this.syncStateListenPending = false
        }
      )
    }

    if (
      !this.unlistenClientNotifications &&
      !this.clientNotificationsListenPending
    ) {
      this.clientNotificationsListenPending = true
      this.attachListener(
        () =>
          events.shiroClientNotification.listen((event) => {
            if (this.listenerEpoch === attachEpoch) {
              this.handleClientNotification(event.payload)
            }
          }),
        attachEpoch,
        (unlisten) => {
          this.clientNotificationsListenPending = false
          this.unlistenClientNotifications = unlisten
        },
        () => {
          this.clientNotificationsListenPending = false
        }
      )
    }
  }

  private hydrateSyncStatus(): void {
    if (this.syncStatusHydrated) {
      return
    }
    this.syncStatusHydrated = true
    const hydrateEpoch = this.dataEpoch
    const hydrateVersion = this.syncStatusVersion
    try {
      void commands
        .syncGetStatus()
        .then((snapshot) => {
          if (
            this.dataEpoch === hydrateEpoch &&
            this.syncStatusVersion === hydrateVersion
          ) {
            this.applySyncStatus(snapshot)
          }
        })
        .catch(() => {
          if (this.dataEpoch === hydrateEpoch) {
            this.syncStatusHydrated = false
          }
        })
    } catch {
      if (this.dataEpoch === hydrateEpoch) {
        this.syncStatusHydrated = false
      }
    }
  }

  private hydrateConflictInbox(): void {
    if (this.conflictInboxHydrated) {
      return
    }
    this.conflictInboxHydrated = true
    const hydrateEpoch = this.dataEpoch
    const hydrateVersion = this.conflictInboxVersion
    try {
      void commands
        .conflictInboxList()
        .then((items) => {
          if (
            this.dataEpoch === hydrateEpoch &&
            this.conflictInboxVersion === hydrateVersion
          ) {
            this.applyConflictInbox(items)
          }
        })
        .catch(() => {
          if (this.dataEpoch === hydrateEpoch) {
            this.conflictInboxHydrated = false
          }
        })
    } catch {
      if (this.dataEpoch === hydrateEpoch) {
        this.conflictInboxHydrated = false
      }
    }
  }

  private handleClientNotification(event: ClientNotificationEvent): void {
    switch (event.event) {
      case "sync_status_updated":
        this.applySyncStatus(event.payload)
        break
      case "conflict_inbox_updated":
        this.applyConflictInbox(event.payload)
        break
      case "cross_device_progress":
        this.applyCrossDeviceProgress(event.payload)
        break
      case "cas_transfer_progress":
        this.applyCasTransferProgress(event.payload)
        break
    }
  }

  private applySyncStatus(next: SyncStatusSnapshot): void {
    this.syncStatusVersion += 1
    if (syncStatusEquals(this.syncStatus, next)) {
      return
    }
    this.syncStatus = Object.freeze({
      connection: Object.freeze({ ...next.connection }),
    })
    this.notifyListeners(this.syncStatusListeners)
  }

  private applyConflictInbox(items: readonly ConflictInboxItem[]): void {
    this.conflictInboxVersion += 1
    if (items.length === 0 && this.conflictInbox === EMPTY_CONFLICT_INBOX) {
      return
    }
    this.conflictInbox =
      items.length === 0 ? EMPTY_CONFLICT_INBOX : Object.freeze([...items])
    this.notifyListeners(this.conflictInboxListeners)
  }

  private applyCrossDeviceProgress(prompt: CrossDeviceProgressPrompt): void {
    this.crossDeviceProgressByBook.set(prompt.bookId, prompt)
    const listeners = this.crossDeviceProgressListeners.get(prompt.bookId)
    if (listeners) {
      this.notifyListeners(listeners)
    }
  }

  private applyCasTransferProgress(next: CasTransferProgressSnapshot): void {
    if (
      this.casTransferProgress.total_pending === next.total_pending &&
      this.casTransferProgress.completed === next.completed
    ) {
      return
    }
    this.casTransferProgress = Object.freeze({
      total_pending: next.total_pending,
      completed: next.completed,
    })
    this.notifyListeners(this.casTransferProgressListeners)
  }

  private notifyListeners(listeners: ReadonlySet<() => void>): void {
    for (const listener of [...listeners]) {
      listener()
    }
  }
}

const clientNotificationStore = new ClientNotificationStoreController()

const subscribeSyncStatus = (listener: () => void): (() => void) =>
  clientNotificationStore.subscribeSyncStatus(listener)

const getSyncStatusSnapshot = (): SyncStatusSnapshot =>
  clientNotificationStore.getSyncStatus()

const subscribeConflictInbox = (listener: () => void): (() => void) =>
  clientNotificationStore.subscribeConflictInbox(listener)

const getConflictInboxSnapshot = (): readonly ConflictInboxItem[] =>
  clientNotificationStore.getConflictInbox()

const subscribeCasTransferProgress = (listener: () => void): (() => void) =>
  clientNotificationStore.subscribeCasTransferProgress(listener)

const getCasTransferProgressSnapshot = (): CasTransferProgressSnapshot =>
  clientNotificationStore.getCasTransferProgress()

export function handleWorkspaceSwitchReset(): void {
  regionStore.reset()
  clientNotificationStore.resetForWorkspaceSwitch()
}

export function useSyncStatus(): SyncStatusSnapshot {
  return useSyncExternalStore(
    subscribeSyncStatus,
    getSyncStatusSnapshot,
    getSyncStatusSnapshot
  )
}

export function useConflictInbox(): readonly ConflictInboxItem[] {
  return useSyncExternalStore(
    subscribeConflictInbox,
    getConflictInboxSnapshot,
    getConflictInboxSnapshot
  )
}

export function useCrossDeviceProgress(
  bookId: UUID | null | undefined
): CrossDeviceProgressPrompt | null {
  const subscribe = useCallback(
    (listener: () => void) => {
      if (!bookId) {
        return () => {}
      }
      return clientNotificationStore.subscribeCrossDeviceProgress(
        bookId,
        listener
      )
    },
    [bookId]
  )

  const getSnapshot = useCallback(
    () =>
      bookId ? clientNotificationStore.getCrossDeviceProgress(bookId) : null,
    [bookId]
  )

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

export function useCasTransferProgress(): CasTransferProgressSnapshot {
  return useSyncExternalStore(
    subscribeCasTransferProgress,
    getCasTransferProgressSnapshot,
    getCasTransferProgressSnapshot
  )
}

export function dismissCrossDeviceProgress(bookId: UUID): void {
  clientNotificationStore.dismissCrossDeviceProgress(bookId)
}

export function resetClientNotificationStoresForTest(): void {
  clientNotificationStore.resetForTest()
}
