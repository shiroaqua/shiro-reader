import { Channel } from "@tauri-apps/api/core"
import { tauriBridge } from "@shiro/ui-shared/api/tauri-bridge"
import type { GroupTreeNode, TagTreeNode } from "@shiro/ui-shared/lib/types"
import {
  applyKeyedDiff,
  createKeyedSnapshotState,
  getRegionItemKey,
  type KeyedCollectionState,
} from "./keyed-diff"
import {
  isKeyedRegion,
  toRegionKey,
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
      await tauriBridge.libraryUnsubscribe(slot.region)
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
          await tauriBridge.librarySubscribe(slot.region)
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
          await tauriBridge.librarySubscribe(slot.region)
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
      await tauriBridge.librarySessionConnect(channel)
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
