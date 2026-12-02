import { describe, expect, it, vi } from "vitest"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { tauriTestHost } from "../support/mock-tauri"

describe("use-mobile", () => {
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
})
