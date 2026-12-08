import { act, screen, waitFor, within } from "@testing-library/react"
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest"
import { MobileOverlayHost } from "@shiro/mobile-ui/MobileOverlayHost"
import { MobileReaderOverlay } from "@shiro/mobile-ui/reader/MobileReaderOverlay"
import {
  mobileReaderStore,
  resetMobileReaderStoreForTest,
} from "@shiro/mobile-ui/reader/mobile-reader-store"
import {
  readerBridge,
  setReaderBridgeForTest,
} from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "../../../support/fake-reader"
import type {
  NavigationLocator,
  OpenDocumentParams,
  ReaderDocumentInstance,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import type { SelectionContext } from "@shiro/ui-shared/features/reader/contracts/selection"
import { readerEngineRegistry } from "@shiro/ui-shared/features/reader/engine/engine-registry"
import {
  resetReaderSettingsStoreForTest,
  updateGlobalReaderField,
} from "@shiro/ui-shared/features/reader/settings/reader-settings-store"
import {
  BACK_PRIORITY,
  dispatchBack,
  registerBackHandler,
} from "@shiro/ui-shared/lib/back-navigation"
import {
  makeBook,
  readyLocalState,
  startupFailedState,
} from "../../../support/builders"
import { FakeLibrary } from "../../../support/fake-library"
import { tauriTestHost } from "../../../support/mock-tauri"
import { renderWithProviders } from "../../../support/render"

interface OpenedEngineRecord {
  readonly params: OpenDocumentParams
  readonly instance: ReaderDocumentInstance
}

function setupMockReaderEngine() {
  const opened: OpenedEngineRecord[] = []

  const openSpy = vi
    .spyOn(readerEngineRegistry, "open")
    .mockImplementation(async (_format, params) => {
      const instance: ReaderDocumentInstance = {
        format: "EPUB",
        capabilities: {
          supportsReflowTypography: true,
          supportsPublisherStyleOverride: true,
          supportsFlowSwitch: true,
          supportsColumnSwitch: true,
          supportsTextSelection: true,
          supportsToc: true,
          supportsFixedZoom: false,
        },
        metadata: {
          title: params.fallbackTitle,
          author: "Test Author",
          language: "en",
          direction: "ltr",
          isFixedLayout: false,
        },
        navigation: {
          toc: [],
          linear_units: [],
          total_weight: 100,
        },
        getSessionId: () => params.reattachSessionId ?? null,
        applyStyle: vi.fn(),
        goLeft: vi.fn().mockResolvedValue(undefined),
        goRight: vi.fn().mockResolvedValue(undefined),
        goPrev: vi.fn().mockResolvedValue(undefined),
        goNext: vi.fn().mockResolvedValue(undefined),
        goToLocator: vi.fn().mockResolvedValue(undefined),
        goToFraction: vi.fn().mockResolvedValue(undefined),
        clearSelection: vi.fn(),
        destroy: vi.fn().mockResolvedValue(undefined),
      }
      opened.push({ params, instance })
      return instance
    })

  return { opened, openSpy }
}

function makeSelectionContext(
  clearSelection: () => void,
  anchor: SelectionContext["anchor"] = {
    preferredPlacement: "top",
    anchorX: 160,
    topY: 120,
    bottomY: 140,
  }
): SelectionContext {
  return {
    tabId: "tab-1",
    bookId: "book-1",
    bookHash: "hash-1",
    format: "EPUB",
    sectionIndex: 0,
    locator: null,
    text: "Sample quote",
    anchor,
    clearSelection,
  }
}

describe("MobileReaderOverlay back stack and multi-tab lifecycle", () => {
  beforeEach(() => {
    resetReaderSettingsStoreForTest()
    setReaderBridgeForTest(createMockReaderBridge())
  })

  afterEach(() => {
    resetMobileReaderStoreForTest()
    delete window.__SHIRO_ANDROID_READER__
  })

  it("consumes Android back strictly in order: open Sheet -> active selection -> reader overlay -> bookshelf handlers", async () => {
    const { opened } = setupMockReaderEngine()
    const setSystemUi = vi.fn()
    const setSuppressMenu = vi.fn()
    window.__SHIRO_ANDROID_READER__ = {
      setSuppressSelectionMenu: setSuppressMenu,
      setReaderSystemUi: setSystemUi,
    }

    const searchHandler = vi.fn(() => true)
    const selectionHandler = vi.fn(() => true)
    const navigationHandler = vi.fn(() => true)
    const unsubSearch = registerBackHandler(BACK_PRIORITY.search, searchHandler)
    const unsubSelection = registerBackHandler(
      BACK_PRIORITY.selection,
      selectionHandler
    )
    const unsubNavigation = registerBackHandler(
      BACK_PRIORITY.navigation,
      navigationHandler
    )

    try {
      const book = makeBook({ id: "m-1", title: "Mobile Book One", book_type: "EPUB" })
      const { user } = renderWithProviders(<MobileReaderOverlay />)

      act(() => {
        mobileReaderStore.openBook(book)
      })

      await waitFor(() => {
        expect(opened).toHaveLength(1)
      })
      expect(setSystemUi).toHaveBeenLastCalledWith(true, true, false, expect.any(String))

      // Tap center to reveal chrome & system bars
      act(() => {
        opened[0]!.params.events.onViewportTap(0.5, 0.5)
      })
      expect(setSystemUi).toHaveBeenLastCalledWith(
        true,
        false,
        false,
        expect.any(String)
      )

      // Bottom chrome renders TOC & Reader Settings buttons
      expect(
        screen.getByRole("button", { name: /Contents|目录/i })
      ).toBeInTheDocument()
      expect(
        screen.getByRole("button", { name: /Reader Settings|阅读设置/i })
      ).toBeInTheDocument()

      // Open Settings Sheet -> [role="dialog"]
      await user.click(screen.getByRole("button", { name: "Reader Settings" }))
      expect(await screen.findByRole("dialog")).toBeInTheDocument()

      // Emit an active text selection inside the viewport
      const clearSelectionSpy = vi.fn()
      act(() => {
        opened[0]!.params.events.onSelectionChange(
          makeSelectionContext(clearSelectionSpy)
        )
      })

      // 1st Back: closes the open Sheet dialog first; selection and reader remain
      act(() => {
        expect(dispatchBack()).toBe(true)
      })
      await waitFor(() => {
        expect(screen.queryByRole("dialog")).not.toBeInTheDocument()
      })
      expect(clearSelectionSpy).not.toHaveBeenCalled()
      expect(mobileReaderStore.getSnapshot().isOpen).toBe(true)

      // 2nd Back: clears active selection at BACK_PRIORITY.readerSelection (46)
      act(() => {
        expect(dispatchBack()).toBe(true)
      })
      expect(clearSelectionSpy).toHaveBeenCalledTimes(1)
      expect(mobileReaderStore.getSnapshot().isOpen).toBe(true)

      // 3rd Back: collapses reader overlay at BACK_PRIORITY.readerWorkspace (42) and restores Android bars
      act(() => {
        expect(dispatchBack()).toBe(true)
      })
      expect(mobileReaderStore.getSnapshot().isOpen).toBe(false)
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(1)
      expect(setSystemUi).toHaveBeenLastCalledWith(
        false,
        false,
        false,
        "#ffffff"
      )
      expect(searchHandler).not.toHaveBeenCalled()

      // Subsequent Back presses cascade down bookshelf priorities: search -> selection -> navigation
      expect(dispatchBack()).toBe(true)
      expect(searchHandler).toHaveBeenCalledTimes(1)
      unsubSearch()

      expect(dispatchBack()).toBe(true)
      expect(selectionHandler).toHaveBeenCalledTimes(1)
      unsubSelection()

      expect(dispatchBack()).toBe(true)
      expect(navigationHandler).toHaveBeenCalledTimes(1)
    } finally {
      unsubSearch()
      unsubSelection()
      unsubNavigation()
    }
  })

  it("mounts only one active ReaderViewport across tabs, restores saved locators, and closes all sessions", async () => {
    const { opened } = setupMockReaderEngine()
    const epubCloseSpy = vi
      .spyOn(readerBridge, "epubClose")
      .mockResolvedValue(undefined)

    const bookA = makeBook({ id: "book-a", title: "Book A", book_type: "EPUB" })
    const bookB = makeBook({ id: "book-b", title: "Book B", book_type: "EPUB" })
    const bookC = makeBook({ id: "book-c", title: "Book C", book_type: "EPUB" })

    const locA: NavigationLocator = {
      kind: "epub",
      spine_index: 2,
      href: "ch2.xhtml",
      target: {
        kind: "cfi",
        cfi: "epubcfi(/6/6!/4/10)",
      },
    }
    const locB: NavigationLocator = {
      kind: "epub",
      spine_index: 4,
      href: "ch4.xhtml",
      target: {
        kind: "cfi",
        cfi: "epubcfi(/6/10!/4/4)",
      },
    }

    const { user, container } = renderWithProviders(<MobileReaderOverlay />)

    act(() => {
      mobileReaderStore.openBook(bookA)
      const tabAId = mobileReaderStore.getSnapshot().tabs[0]!.tabId
      mobileReaderStore.openBook(bookB)
      mobileReaderStore.openBook(bookC)
      mobileReaderStore.activateTab(tabAId)
    })

    await waitFor(() => {
      expect(opened).toHaveLength(1)
    })
    expect(opened[0]!.params.bookId).toBe("book-a")
    expect(container.querySelectorAll("[data-reader-root]")).toHaveLength(1)

    // Record Book A's live session ID and reading position
    act(() => {
      opened[0]!.params.events.onSessionChange?.("sess-a")
      opened[0]!.params.events.onRelocate({
        locator: locA,
        fraction: 0.35,
        sectionIndex: 2,
        sectionTotal: 5,
        activeTocIndex: null,
        pageStats: null,
      })
    })

    // Show chrome & switch to Book B via desktop-style horizontal tab strip in top bar
    act(() => {
      opened[0]!.params.events.onViewportTap(0.5, 0.5)
    })
    const tablist = screen.getByRole("tablist", { name: "Reader tabs" })
    const tabItems = within(tablist).getAllByRole("tab")
    expect(tabItems).toHaveLength(3)
    expect(within(tablist).getByRole("tab", { name: /Book A/ })).toHaveAttribute(
      "aria-selected",
      "true"
    )
    await user.click(within(tablist).getByRole("tab", { name: /Book B/ }))

    await waitFor(() => {
      expect(opened).toHaveLength(2)
    })
    expect(opened[1]!.params.bookId).toBe("book-b")
    expect(container.querySelectorAll("[data-reader-root]")).toHaveLength(1)

    act(() => {
      opened[1]!.params.events.onSessionChange?.("sess-b")
      opened[1]!.params.events.onRelocate({
        locator: locB,
        fraction: 0.72,
        sectionIndex: 4,
        sectionTotal: 5,
        activeTocIndex: null,
        pageStats: null,
      })
    })

    // Switch back to Book A directly from the horizontal tab strip -> verifies saved locator & reattachSessionId
    await user.click(
      within(screen.getByRole("tablist", { name: "Reader tabs" })).getByRole(
        "tab",
        { name: /Book A/ }
      )
    )
    await waitFor(() => {
      expect(opened).toHaveLength(3)
    })
    expect(opened[2]!.params.bookId).toBe("book-a")
    expect(opened[2]!.params.initialLocator).toEqual(locA)
    expect(opened[2]!.params.reattachSessionId).toBe("sess-a")
    expect(container.querySelectorAll("[data-reader-root]")).toHaveLength(1)

    // Back to library hides overlay while keeping open tabs alive in memory
    await user.click(screen.getByRole("button", { name: "Back to Library" }))
    expect(mobileReaderStore.getSnapshot().isOpen).toBe(false)
    expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(3)

    // Reopen overlay, show chrome, and close tabs individually via each tab's close button
    act(() => {
      mobileReaderStore.reopenOverlay()
    })
    await waitFor(() => {
      expect(opened).toHaveLength(4)
    })
    act(() => {
      opened[3]!.params.events.onViewportTap(0.5, 0.5)
    })
    await user.click(screen.getByRole("button", { name: "Close tab: Book A" }))
    await user.click(screen.getByRole("button", { name: "Close tab: Book B" }))
    await user.click(screen.getByRole("button", { name: "Close tab: Book C" }))

    await waitFor(() => {
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(0)
      expect(mobileReaderStore.getSnapshot().isOpen).toBe(false)
    })
    expect(epubCloseSpy).toHaveBeenCalledTimes(2)
    expect(epubCloseSpy).toHaveBeenCalledWith("sess-a")
    expect(epubCloseSpy).toHaveBeenCalledWith("sess-b")
  })

  it("clears mobile reader tabs when runtime leaves ready phase", async () => {
    setupMockReaderEngine()

    tauriTestHost.attachLibrary(new FakeLibrary())
    tauriTestHost.onInvoke("get_bootstrap_state", () =>
      readyLocalState({ canPickLibraryDir: false })
    )

    renderWithProviders(<MobileOverlayHost />, { withRuntime: true })

    await waitFor(() => {
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(0)
    })

    act(() => {
      mobileReaderStore.openBook(
        makeBook({ id: "local-1", title: "Local Book 1", book_type: "EPUB" })
      )
    })
    await waitFor(() => {
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(1)
    })

    act(() => {
      tauriTestHost.emitRuntimeState(
        startupFailedState({ canPickLibraryDir: false })
      )
    })
    await waitFor(() => {
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(0)
      expect(mobileReaderStore.getSnapshot().isOpen).toBe(false)
    })

    // Switching back to local ready should remain safe
    act(() => {
      tauriTestHost.emitRuntimeState(
        readyLocalState({ canPickLibraryDir: false })
      )
    })
    await waitFor(() => {
      expect(mobileReaderStore.getSnapshot().tabs).toHaveLength(0)
    })
  })

  it("dismisses nested FontPickerModal on Android back before dismissing the parent Settings sheet", async () => {
    const { opened } = setupMockReaderEngine()
    const book = makeBook({ id: "m-font-back", title: "Font Stack Book", book_type: "EPUB" })
    const { user } = renderWithProviders(<MobileReaderOverlay />)

    act(() => {
      mobileReaderStore.openBook(book)
    })
    await waitFor(() => {
      expect(opened).toHaveLength(1)
    })

    // Reveal chrome & open Settings Sheet
    act(() => {
      opened[0]!.params.events.onViewportTap(0.5, 0.5)
    })
    await user.click(screen.getByRole("button", { name: /Reader Settings|阅读设置/i }))
    await screen.findByRole("tab", { name: /^(Font|字体)$/i })

    // Open nested FontPickerModal from Settings Sheet
    await user.click(
      screen.getByRole("button", { name: /Publisher Default|书籍默认/i })
    )
    await screen.findByRole("button", { name: /Import Font|导入字体/i })

    // 1st Android back: closes FontPickerModal while Settings Sheet remains open
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    await waitFor(() => {
      expect(
        screen.queryByRole("button", { name: /Import Font|导入字体/i })
      ).not.toBeInTheDocument()
    })
    expect(
      screen.getByRole("tab", { name: /^(Font|字体)$/i })
    ).toBeInTheDocument()

    // 2nd Android back: closes Settings Sheet while reader overlay stays open
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    await waitFor(() => {
      expect(
        screen.queryByRole("tab", { name: /^(Font|字体)$/i })
      ).not.toBeInTheDocument()
    })
    expect(mobileReaderStore.getSnapshot().isOpen).toBe(true)
  })

  it("parses getSafeAreaInsetsJson with CSS-variable fallback on malformed JSON and syncs status-bar light/dark surface in real time", async () => {
    const { opened } = setupMockReaderEngine()
    const setSystemUi = vi.fn()
    let safeAreaJson = '{"top":44,"right":8,"bottom":34,"left":-4}'
    window.__SHIRO_ANDROID_READER__ = {
      setSuppressSelectionMenu: vi.fn(),
      setReaderSystemUi: setSystemUi,
      getSafeAreaInsetsJson: () => safeAreaJson,
    }

    document.documentElement.style.setProperty("--shiro-safe-top", "28px")
    document.documentElement.style.setProperty("--shiro-safe-left", "16px")

    try {
      const book = makeBook({
        id: "m-safe-ui",
        title: "Safe Area & Theme Book",
        book_type: "EPUB",
      })
      const { unmount } = renderWithProviders(<MobileReaderOverlay />)

      act(() => {
        mobileReaderStore.openBook(book)
      })
      await waitFor(() => {
        expect(opened).toHaveLength(1)
      })

      // Initial default surface syncs light white status bar (#ffffff, isDarkSurface=false)
      expect(setSystemUi).toHaveBeenLastCalledWith(true, true, false, "#ffffff")
      const overlayRoot = document.querySelector<HTMLElement>(
        "[data-mobile-reader-overlay]"
      )!
      expect(overlayRoot).not.toHaveAttribute("data-dark-surface")
      expect(overlayRoot.style.getPropertyValue("--sidebar")).toBe("")

      // In default mode, detected EPUB surface updates safe-area container & Android system UI
      act(() => {
        opened[0]!.params.events.onDocumentSurfaceChange?.({
          hasPublisherBackground: true,
          backgroundColorHex: "#1b1d22",
          backgroundImage: 'url("blob:http://localhost/mobile-paper")',
          backgroundRepeat: "repeat",
          backgroundPosition: "0% 0%",
          backgroundSize: "auto",
          isDark: true,
          foregroundColorHex: "#e5e7eb",
        })
      })
      await waitFor(() => {
        expect(setSystemUi).toHaveBeenLastCalledWith(
          true,
          true,
          true,
          "#1b1d22"
        )
      })
      const safeAreaHost = document.querySelector<HTMLElement>(
        "[data-reader-root]"
      )!.parentElement!
      expect(safeAreaHost.style.backgroundColor).toBe("rgb(27, 29, 34)")
      expect(safeAreaHost.style.backgroundImage).toContain(
        "blob:http://localhost/mobile-paper"
      )

      // Selection near top-left clamps using parsed JSON insets (top=44 -> 44+12=56px, left=-4 clamped to 0 -> 0+12=12px)
      act(() => {
        opened[0]!.params.events.onSelectionChange(
          makeSelectionContext(vi.fn(), {
            preferredPlacement: "top",
            anchorX: 10,
            topY: 20,
            bottomY: 40,
          })
        )
      })
      const toolbar = await screen.findByTestId("selection-toolbar")
      expect(toolbar.style.top).toBe("56px")
      expect(toolbar.style.left).toBe("12px")

      // Malformed native JSON falls back cleanly to CSS variables (--shiro-safe-top: 28px -> 40px, --shiro-safe-left: 16px -> 28px)
      safeAreaJson = "{bad-json"
      act(() => {
        window.dispatchEvent(new Event("shiro:safe-area-change"))
      })
      await waitFor(() => {
        expect(toolbar.style.top).toBe("40px")
        expect(toolbar.style.left).toBe("28px")
      })

      // Switching reader surface updates Android status/navigation bar dark mode & hex color in real time
      act(() => {
        updateGlobalReaderField("appearance", "surface", "night_dark")
      })
      await waitFor(() => {
        expect(setSystemUi).toHaveBeenLastCalledWith(
          true,
          true,
          true,
          "#1c1d21"
        )
      })
      expect(overlayRoot).not.toHaveAttribute("data-dark-surface")
      expect(overlayRoot.style.getPropertyValue("--sidebar")).toBe("")
      expect(safeAreaHost.style.backgroundColor).toBe("rgb(28, 29, 33)")
      expect(safeAreaHost.style.backgroundImage).toBe("")

      act(() => {
        updateGlobalReaderField("appearance", "surface", "amoled_black")
      })
      await waitFor(() => {
        expect(setSystemUi).toHaveBeenLastCalledWith(
          true,
          true,
          true,
          "#000000"
        )
      })

      act(() => {
        updateGlobalReaderField("appearance", "surface", "sepia_warm")
      })
      await waitFor(() => {
        expect(setSystemUi).toHaveBeenLastCalledWith(
          true,
          true,
          false,
          "#f6efe2"
        )
      })
      expect(overlayRoot).not.toHaveAttribute("data-dark-surface")
      expect(overlayRoot.style.getPropertyValue("--sidebar")).toBe("")
      expect(safeAreaHost.style.backgroundColor).toBe("rgb(246, 239, 226)")
      expect(safeAreaHost.style.backgroundImage).toBe("")

      unmount()
      expect(setSystemUi).toHaveBeenLastCalledWith(
        false,
        false,
        false,
        "#ffffff"
      )
    } finally {
      document.documentElement.style.removeProperty("--shiro-safe-top")
      document.documentElement.style.removeProperty("--shiro-safe-left")
    }
  })

  it("caps mobile reader settings and font modal height without backdrop blur and hides reader chrome for live preview", async () => {
    const { opened } = setupMockReaderEngine()
    const book = makeBook({
      id: "m-settings-preview",
      title: "Preview Book",
      book_type: "EPUB",
    })
    const { user } = renderWithProviders(<MobileReaderOverlay />)

    act(() => {
      mobileReaderStore.openBook(book)
    })
    await waitFor(() => {
      expect(opened).toHaveLength(1)
    })

    // Reveal chrome, then open TOC first to confirm default sheet blur & height remain intact
    act(() => {
      opened[0]!.params.events.onViewportTap(0.5, 0.5)
    })
    expect(
      document.querySelector('[data-reader-chrome="top"]')
    ).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: /Contents|目录/i }))

    const tocContent = await waitFor(() => {
      const el = document.querySelector<HTMLElement>('[data-slot="sheet-content"]')
      expect(el).not.toBeNull()
      return el!
    })
    const tocOverlay = document.querySelector<HTMLElement>(
      '[data-slot="sheet-overlay"]'
    )
    expect(tocContent.className).toContain("max-h-[82dvh]")
    expect(tocOverlay?.className).toContain("backdrop-blur-xs")

    // Close TOC sheet
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    await waitFor(() => {
      expect(
        document.querySelector('[data-slot="sheet-content"]')
      ).not.toBeInTheDocument()
    })

    // Open Reader Settings: chrome hides immediately, sheet caps to 45dvh, overlay is transparent & unblurred
    await user.click(
      screen.getByRole("button", { name: /Reader Settings|阅读设置/i })
    )
    await screen.findByRole("tab", { name: /^(Font|字体)$/i })

    expect(
      document.querySelector('[data-reader-chrome="top"]')
    ).not.toBeInTheDocument()
    expect(
      document.querySelector('[data-reader-chrome="bottom"]')
    ).not.toBeInTheDocument()

    const settingsContent = document.querySelector<HTMLElement>(
      '[data-slot="sheet-content"]'
    )
    const settingsOverlay = document.querySelector<HTMLElement>(
      '[data-slot="sheet-overlay"]'
    )
    expect(settingsContent?.className).toContain("max-h-[45dvh]")
    expect(settingsOverlay?.className).toContain("bg-transparent")
    expect(settingsOverlay?.className).not.toContain("backdrop-blur")

    // Open nested FontPickerModal: also unblurred, transparent, and capped to 45dvh on mobile
    await user.click(
      screen.getByRole("button", { name: /Publisher Default|书籍默认/i })
    )
    await screen.findByRole("button", { name: /Import Font|导入字体/i })

    const fontDialog = document.querySelector<HTMLElement>(
      '[data-slot="dialog-content"]'
    )
    expect(fontDialog?.className).toContain("max-sm:max-h-[45dvh]")
    const activeOverlays = Array.from(
      document.querySelectorAll<HTMLElement>(
        '[data-slot="sheet-overlay"], [data-slot="dialog-overlay"]'
      )
    )
    expect(activeOverlays.length).toBeGreaterThan(0)
    for (const overlay of activeOverlays) {
      expect(overlay.className).toContain("bg-transparent")
      expect(overlay.className).not.toContain("backdrop-blur")
    }

    // Closing FontPickerModal and then Settings returns directly to clean reading (chrome stays hidden)
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    await waitFor(() => {
      expect(
        document.querySelector('[data-slot="dialog-content"]')
      ).not.toBeInTheDocument()
    })
    act(() => {
      expect(dispatchBack()).toBe(true)
    })
    await waitFor(() => {
      expect(
        document.querySelector('[data-slot="sheet-content"]')
      ).not.toBeInTheDocument()
    })
    expect(
      document.querySelector('[data-reader-chrome="top"]')
    ).not.toBeInTheDocument()
    expect(
      document.querySelector('[data-reader-chrome="bottom"]')
    ).not.toBeInTheDocument()
  })
})
