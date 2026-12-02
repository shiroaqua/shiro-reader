import { act, fireEvent } from "@testing-library/react"
import { vi } from "vitest"

type MediaQueryListener = (event: MediaQueryListEvent) => void

const queryMatches = new Map<string, boolean>()
const queryListeners = new Map<string, Set<MediaQueryListener>>()

export const TOUCH_MEDIA_QUERY = "(hover: none) and (pointer: coarse)"

function createMediaQueryList(query: string): MediaQueryList {
  return {
    get matches() {
      return queryMatches.get(query) ?? false
    },
    media: query,
    onchange: null,
    addEventListener(
      _type: string,
      listener: EventListenerOrEventListenerObject
    ) {
      if (typeof listener === "function") {
        const listeners = queryListeners.get(query) ?? new Set()
        listeners.add(listener as MediaQueryListener)
        queryListeners.set(query, listeners)
      }
    },
    removeEventListener(
      _type: string,
      listener: EventListenerOrEventListenerObject
    ) {
      if (typeof listener === "function") {
        queryListeners.get(query)?.delete(listener as MediaQueryListener)
      }
    },
    addListener() {},
    removeListener() {},
    dispatchEvent() {
      return true
    },
  }
}

export function installMediaMocks() {
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => createMediaQueryList(query),
  })
}

export function setMediaQueryMatch(query: string, matches: boolean) {
  queryMatches.set(query, matches)
  const event = { matches, media: query } as MediaQueryListEvent
  for (const listener of queryListeners.get(query) ?? []) {
    listener(event)
  }
}

export function setTouchDevice(enabled: boolean) {
  setMediaQueryMatch(TOUCH_MEDIA_QUERY, enabled)
}

export function resetMediaMocks() {
  queryMatches.clear()
  queryListeners.clear()
}

export interface TouchLongPressOptions {
  readonly release?: boolean
  readonly clientX?: number
  readonly clientY?: number
  readonly durationMs?: number
}

/**
 * Simulates a touch hold on `element` across the 420ms long-press threshold
 * using fake timers, then restores real timers cleanly.
 */
export function triggerTouchLongPress(
  element: Element,
  options: TouchLongPressOptions = {}
) {
  const {
    release = true,
    clientX = 50,
    clientY = 50,
    durationMs = 420,
  } = options
  vi.useFakeTimers()
  try {
    act(() => {
      fireEvent.pointerDown(element, {
        pointerType: "touch",
        clientX,
        clientY,
      })
      vi.advanceTimersByTime(durationMs)
      if (release) {
        fireEvent.pointerUp(element, {
          pointerType: "touch",
          clientX,
          clientY,
        })
        fireEvent.click(element)
      }
    })
  } finally {
    vi.useRealTimers()
  }
}
