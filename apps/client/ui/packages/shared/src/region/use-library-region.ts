import { useCallback, useSyncExternalStore } from "react"
import {
  IDLE_REGION_STATE,
  getRegionState,
  subscribeRegion,
} from "./region-store"
import {
  fromRegionKey,
  toRegionKey,
  type LibraryRegion,
  type LibraryRegionActiveState,
  type LibraryRegionIdleState,
  type LibraryRegionState,
  type RegionKey,
  type RegionValue,
} from "./types"

const NOOP_UNSUBSCRIBE = (): void => {}
const SUBSCRIBE_IDLE = (): (() => void) => NOOP_UNSUBSCRIBE

export function useLibraryRegion(region: null): LibraryRegionIdleState
export function useLibraryRegion<R extends LibraryRegion>(
  region: R
): LibraryRegionActiveState<RegionValue<R>>
export function useLibraryRegion<R extends LibraryRegion>(
  region: R | null
): LibraryRegionState<RegionValue<R>>
export function useLibraryRegion<R extends LibraryRegion>(
  region: R | null
): LibraryRegionState<RegionValue<R>> {
  const regionKey: RegionKey | null =
    region === null ? null : toRegionKey(region)

  const subscribe = useCallback(
    (onStoreChange: () => void) => {
      if (regionKey === null) {
        return SUBSCRIBE_IDLE()
      }
      return subscribeRegion(fromRegionKey(regionKey), onStoreChange)
    },
    [regionKey]
  )

  const getSnapshot = useCallback((): LibraryRegionState<RegionValue<R>> => {
    if (regionKey === null) {
      return IDLE_REGION_STATE
    }
    return getRegionState(
      fromRegionKey(regionKey)
    ) as LibraryRegionState<RegionValue<R>>
  }, [regionKey])

  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}
