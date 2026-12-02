import { describe, expect, it, vi } from "vitest"
import {
  BACK_PRIORITY,
  dispatchBack,
  registerBackHandler,
} from "@shiro/ui-shared/lib/back-navigation"

describe("back-navigation", () => {
  it("runs registered handlers in descending priority order and falls through non-consuming handlers", () => {
    const calls: string[] = []
    const unsubNav = registerBackHandler(BACK_PRIORITY.navigation, () => {
      calls.push("navigation")
      return true
    })
    const unsubSelection = registerBackHandler(BACK_PRIORITY.selection, () => {
      calls.push("selection")
      return false
    })
    const unsubSearch = registerBackHandler(BACK_PRIORITY.search, () => {
      calls.push("search")
      return true
    })
    const unsubWorkspace = registerBackHandler(
      BACK_PRIORITY.readerWorkspace,
      () => {
        calls.push("readerWorkspace")
        return true
      }
    )
    const unsubReaderSelection = registerBackHandler(
      BACK_PRIORITY.readerSelection,
      () => {
        calls.push("readerSelection")
        return true
      }
    )

    try {
      expect(dispatchBack()).toBe(true)
      expect(calls).toEqual(["readerSelection"])

      unsubReaderSelection()
      calls.length = 0
      expect(dispatchBack()).toBe(true)
      expect(calls).toEqual(["readerWorkspace"])

      unsubWorkspace()
      calls.length = 0
      expect(dispatchBack()).toBe(true)
      expect(calls).toEqual(["search"])

      unsubSearch()
      calls.length = 0
      // Selection returns false so dispatch falls through to navigation
      expect(dispatchBack()).toBe(true)
      expect(calls).toEqual(["selection", "navigation"])
    } finally {
      unsubNav()
      unsubSelection()
      unsubSearch()
      unsubWorkspace()
      unsubReaderSelection()
    }
  })

  it("returns false when no handler consumes the press", () => {
    const unsub = registerBackHandler(BACK_PRIORITY.navigation, () => false)
    try {
      expect(dispatchBack()).toBe(false)
    } finally {
      unsub()
    }
    expect(dispatchBack()).toBe(false)
  })

  it.each(["dialog", "alertdialog", "menu"])(
    "dispatches Escape to active %s overlay without invoking lower-priority handlers",
    (role) => {
      const overlay = document.createElement("div")
      overlay.setAttribute("role", role)
      document.body.appendChild(overlay)

      const keydownListener = vi.fn()
      document.body.addEventListener("keydown", keydownListener)

      const handler = vi.fn(() => true)
      const unsub = registerBackHandler(BACK_PRIORITY.search, handler)

      try {
        expect(dispatchBack()).toBe(true)
        expect(handler).not.toHaveBeenCalled()
        expect(keydownListener).toHaveBeenCalledTimes(1)
        const event = keydownListener.mock.calls[0]![0] as KeyboardEvent
        expect(event.key).toBe("Escape")
      } finally {
        unsub()
        document.body.removeEventListener("keydown", keydownListener)
        overlay.remove()
      }
    }
  )

  it("lets importOverlay priority handlers consume Back before underlying DOM dialogs", () => {
    const overlay = document.createElement("div")
    overlay.setAttribute("role", "dialog")
    document.body.appendChild(overlay)

    const keydownListener = vi.fn()
    document.body.addEventListener("keydown", keydownListener)

    const importHandler = vi.fn(() => true)
    const unsubImport = registerBackHandler(
      BACK_PRIORITY.importOverlay,
      importHandler
    )

    try {
      expect(dispatchBack()).toBe(true)
      expect(importHandler).toHaveBeenCalledTimes(1)
      expect(keydownListener).not.toHaveBeenCalled()
    } finally {
      unsubImport()
      document.body.removeEventListener("keydown", keydownListener)
      overlay.remove()
    }
  })
})
