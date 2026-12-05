import { renderHook, waitFor } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { useAndroidBackButton } from "@shiro/mobile-ui/hooks/use-android-back-button"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import {
  BACK_PRIORITY,
  dispatchBack,
  registerBackHandler,
} from "@shiro/ui-shared/lib/back-navigation"
import { tauriTestHost } from "../support/mock-tauri"

describe("useBackHandler and useAndroidBackButton", () => {
  describe("useBackHandler", () => {
    it("registers only while active, invokes latest callback, and unregisters on unmount", () => {
      const first = vi.fn()
      const second = vi.fn()

      const { rerender, unmount } = renderHook(
        ({ active, cb }) => useBackHandler(active, BACK_PRIORITY.selection, cb),
        { initialProps: { active: false, cb: first } }
      )

      expect(dispatchBack()).toBe(false)

      rerender({ active: true, cb: first })
      expect(dispatchBack()).toBe(true)
      expect(first).toHaveBeenCalledTimes(1)

      rerender({ active: true, cb: second })
      expect(dispatchBack()).toBe(true)
      expect(second).toHaveBeenCalledTimes(1)

      unmount()
      expect(dispatchBack()).toBe(false)
    })
  })

  describe("useAndroidBackButton", () => {
    it("does not register on non-android platforms", () => {
      tauriTestHost.setPlatform("linux")
      renderHook(() => useAndroidBackButton())
      expect(tauriTestHost.backListenerCount()).toBe(0)
    })

    it("consumes handled back presses and moves task to back when stack is empty", async () => {
      const prevBridge = window.__SHIRO_ANDROID_READER__
      const moveTaskToBack = vi.fn()
      window.__SHIRO_ANDROID_READER__ = {
        setSuppressSelectionMenu: vi.fn(),
        moveTaskToBack,
      }

      try {
        tauriTestHost.setPlatform("android")
        renderHook(() => useAndroidBackButton())

        await waitFor(() => {
          expect(tauriTestHost.backListenerCount()).toBe(1)
        })

        const unsub = registerBackHandler(BACK_PRIORITY.navigation, () => true)
        tauriTestHost.triggerAndroidBack()
        expect(moveTaskToBack).not.toHaveBeenCalled()
        expect(tauriTestHost.exitCalls).toEqual([])

        unsub()
        tauriTestHost.triggerAndroidBack()
        expect(moveTaskToBack).toHaveBeenCalledTimes(1)
        expect(tauriTestHost.exitCalls).toEqual([])
      } finally {
        if (prevBridge === undefined) {
          delete window.__SHIRO_ANDROID_READER__
        } else {
          window.__SHIRO_ANDROID_READER__ = prevBridge
        }
      }
    })

    it("falls back to exiting app when Android moveTaskToBack bridge is unavailable or throws", async () => {
      const prevBridge = window.__SHIRO_ANDROID_READER__
      delete window.__SHIRO_ANDROID_READER__

      try {
        tauriTestHost.setPlatform("android")
        renderHook(() => useAndroidBackButton())

        await waitFor(() => {
          expect(tauriTestHost.backListenerCount()).toBe(1)
        })

        tauriTestHost.triggerAndroidBack()
        expect(tauriTestHost.exitCalls).toEqual([0])

        window.__SHIRO_ANDROID_READER__ = {
          setSuppressSelectionMenu: vi.fn(),
          moveTaskToBack: () => {
            throw new Error("bridge failed")
          },
        }
        tauriTestHost.triggerAndroidBack()
        expect(tauriTestHost.exitCalls).toEqual([0, 0])
      } finally {
        if (prevBridge === undefined) {
          delete window.__SHIRO_ANDROID_READER__
        } else {
          window.__SHIRO_ANDROID_READER__ = prevBridge
        }
      }
    })

    it("unregisters listener immediately if unmounted before async registration finishes", async () => {
      tauriTestHost.setPlatform("android")
      tauriTestHost.setDeferBackRegistration(true)

      const { unmount } = renderHook(() => useAndroidBackButton())
      unmount()

      tauriTestHost.flushBackRegistrations()
      await waitFor(() => {
        expect(tauriTestHost.backUnregisterCount()).toBe(1)
      })
      expect(tauriTestHost.backListenerCount()).toBe(0)
    })
  })
})
