import { describe, expect, it } from "vitest"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { triggerLongPressHaptic } from "@shiro/ui-shared/lib/haptics"
import { tauriTestHost } from "../../support/mock-tauri"

describe("triggerLongPressHaptic", () => {
  it("invokes the native command on Android inside Tauri", async () => {
    tauriTestHost.onInvoke("trigger_long_press_haptic", () => undefined)

    tauriTestHost.setPlatform("android")
    triggerLongPressHaptic()

    await Promise.resolve()

    expect(tauriTestHost.invokeCalls("trigger_long_press_haptic")).toHaveLength(
      1
    )
  })

  it("does nothing on desktop platforms inside Tauri", () => {
    tauriTestHost.setPlatform("linux")
    triggerLongPressHaptic()

    expect(tauriTestHost.invokeCalls("trigger_long_press_haptic")).toHaveLength(
      0
    )
  })

  it("swallows native invoke errors without showing an error notification", async () => {
    tauriTestHost.setPlatform("android")
    tauriTestHost.onInvoke("trigger_long_press_haptic", () => {
      throw new Error("haptic unavailable")
    })

    triggerLongPressHaptic()
    await Promise.resolve()
    await Promise.resolve()

    expect(getErrorNotifications()).toHaveLength(0)
  })
})
