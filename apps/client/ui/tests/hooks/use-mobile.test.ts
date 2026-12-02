import { act, renderHook } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useIsTouch } from "@shiro/ui-shared/hooks/use-touch"
import { setTouchDevice } from "../support/media"
import { tauriTestHost } from "../support/mock-tauri"

describe("use-mobile and use-touch", () => {
  describe("isMobilePlatform", () => {
    it("returns false on desktop OS or platform failure, and true only on android", () => {
      tauriTestHost.setPlatform("linux")
      expect(isMobilePlatform()).toBe(false)

      tauriTestHost.setPlatform("windows")
      expect(isMobilePlatform()).toBe(false)

      tauriTestHost.setPlatform("macos")
      expect(isMobilePlatform()).toBe(false)

      tauriTestHost.setPlatform("android")
      expect(isMobilePlatform()).toBe(true)

      vi.spyOn(tauriTestHost, "getPlatform").mockImplementationOnce(() => {
        throw new Error("platform unavailable")
      })
      expect(isMobilePlatform()).toBe(false)
    })
  })

  describe("useIsTouch", () => {
    it("tracks coarse pointer media query changes via matchMedia", () => {
      setTouchDevice(false)
      const { result } = renderHook(() => useIsTouch())
      expect(result.current).toBe(false)

      act(() => {
        setTouchDevice(true)
      })
      expect(result.current).toBe(true)

      act(() => {
        setTouchDevice(false)
      })
      expect(result.current).toBe(false)
    })
  })
})
