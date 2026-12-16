import { StrictMode } from "react"
import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react"
import { beforeEach, describe, expect, it, vi } from "vitest"
import {
  renderDesktopEntrypoint,
  resolveInitialLocale,
  resolveReaderWindowId,
} from "@shiro/desktop-ui/main"
import { DesktopReaderApp } from "@shiro/desktop-ui/reader/DesktopReaderApp"
import { DesktopReaderChrome } from "@shiro/desktop-ui/reader/DesktopReaderChrome"
import {
  setReaderBridgeForTest,
  tauriReaderBridge,
  type ReaderWindowSnapshot,
  type TabDropPreviewEvent,
} from "@shiro/ui-shared/api/reader-bridge"
import type {
  NavigationLocator,
  ReaderDocumentInstance,
  RelocationSnapshot,
} from "@shiro/ui-shared/features/reader/contracts/engine"
import type { CompiledReaderStyle } from "@shiro/ui-shared/features/reader/contracts/settings"
import {
  resetReaderSettingsStoreForTest,
  updateGlobalReaderField,
} from "@shiro/ui-shared/features/reader/settings/reader-settings-store"
import { resetErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { setAppLocaleOverride } from "@shiro/ui-shared/lib/i18n"
import { resetClientNotificationStoresForTest } from "@shiro/ui-shared/region"
import {
  makeBookLatestPosition,
  makeCrossDeviceProgressPrompt,
  makeDeviceBookProgress,
  readyLocalState,
} from "../../../support/builders"
import { createMockReaderBridge } from "../../../support/fake-reader"
import { tauriTestHost } from "../../../support/mock-tauri"
import { renderWithProviders } from "../../../support/render"

let latestViewportProps: {
  readonly title: string
  readonly reattachSessionId?: string | null | undefined
  readonly initialLocator?: NavigationLocator | undefined
  readonly compiledStyle?: CompiledReaderStyle | undefined
  readonly onInstanceReady?:
    | ((instance: ReaderDocumentInstance | null) => void)
    | undefined
  readonly onRelocate?: ((reloc: RelocationSnapshot) => void) | undefined
  readonly onExternalLink?: ((url: string) => void) | undefined
} | null = null

vi.mock("@shiro/ui-shared/features/reader/components/reader-viewport", () => ({
  ReaderViewport: (props: {
    readonly title: string
    readonly reattachSessionId?: string | null | undefined
    readonly initialLocator?: NavigationLocator | undefined
    readonly compiledStyle?: CompiledReaderStyle | undefined
    readonly onInstanceReady?:
      | ((instance: ReaderDocumentInstance | null) => void)
      | undefined
    readonly onRelocate?: ((reloc: RelocationSnapshot) => void) | undefined
    readonly onExternalLink?: ((url: string) => void) | undefined
  }) => {
    latestViewportProps = props
    return (
      <div
        data-testid="mock-desktop-viewport"
        data-reattach-session={props.reattachSessionId ?? ""}
        data-reader-surface={props.compiledStyle?.surface ?? ""}
        data-surface-bg={props.compiledStyle?.surfaceBackgroundHex ?? ""}
      >
        {props.title}
      </div>
    )
  },
}))

function createMockDocumentInstance(title: string): ReaderDocumentInstance {
  return {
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
      title,
      author: null,
      language: "en",
      direction: "ltr",
      isFixedLayout: false,
    },
    navigation: {
      toc: [],
      linear_units: [],
      total_weight: 100,
    },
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
}

describe("DesktopReaderChrome Zen mode & window lifecycle", () => {
  beforeEach(() => {
    latestViewportProps = null
    resetErrorNotifications()
    resetReaderSettingsStoreForTest()
    resetClientNotificationStoresForTest()
  })

  it("auto-hides Zen top bar after tab context menu closes while cursor is outside and closes Tauri window on X close", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const win = await bridge.readerOpenBook({
      bookId: "b-1",
      bookHash: "a".repeat(64),
      title: "Zen Book",
      format: "EPUB",
      newWindow: true,
    })

    render(
      <StrictMode>
        <DesktopReaderChrome windowId={win.windowId} />
      </StrictMode>
    )

    await screen.findByTestId("mock-desktop-viewport")
    expect(document.querySelector("[data-floating-dock]")).not.toBeNull()

    // Enter Zen Mode via F11 -> header hides
    fireEvent.keyDown(window, { key: "F11" })
    await waitFor(() => {
      expect(screen.queryByRole("tablist")).not.toBeInTheDocument()
    })

    // Hover top 24px reveal zone -> header shows
    const topZone = document.querySelector(".fixed.inset-x-0.top-0.z-40.h-6")!
    fireEvent.mouseEnter(topZone)
    const tab = await screen.findByRole("tab", { name: /Zen Book/i })

    // Open tab context menu, leave header while menu is open, then close menu -> top bar must auto-hide
    fireEvent.contextMenu(tab)
    await screen.findByText(/Move to new window|移至新窗口/i)
    const headerWrap = tab.closest(".fixed.inset-x-0.top-0.z-50")!
    fireEvent.mouseLeave(headerWrap)
    expect(document.querySelector('[role="tablist"]')).not.toBeNull()

    // Escape closes context menu; top bar should now hide instead of staying stuck visible
    fireEvent.keyDown(document, { key: "Escape" })
    await waitFor(() => {
      expect(document.querySelector('[role="tablist"]')).toBeNull()
    })

    // Exit Zen Mode via F11 and click Close Window (X) -> closes native window
    fireEvent.keyDown(window, { key: "F11" })
    const closeWinBtn = await screen.findByRole("button", {
      name: /Close window|关闭窗口/i,
    })
    fireEvent.click(closeWinBtn)
    await waitFor(() => {
      expect(tauriTestHost.windowCloseCalls).toBe(1)
    })
  })

  it("filters DesktopReaderApp alerts to 31xx reader errors with replayBuffered=false and flushes pending tab sync before cross-window move", async () => {
    tauriTestHost.onInvoke("get_bootstrap_state", () =>
      readyLocalState({
        bufferedErrors: [
          {
            operationId: "op-old",
            errorId: "err-old-buffered",
            code: 3104,
            key: "client.reader.corrupted_epub",
            locale: "en",
            message: "Pre-existing buffered reader error",
            itemId: null,
          },
        ],
      })
    )

    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const win1 = await bridge.readerOpenBook({
      bookId: "b-1",
      bookHash: "a".repeat(64),
      title: "Alpha EPUB",
      format: "EPUB",
      newWindow: true,
    })
    const win2 = await bridge.readerOpenBook({
      bookId: "b-2",
      bookHash: "b".repeat(64),
      title: "Beta EPUB",
      format: "EPUB",
      newWindow: true,
    })
    await bridge.readerUpdateTabState({
      windowId: win1.windowId,
      tabId: win1.tabs[0]!.tabId,
      sessionId: "sess-reattach-1",
    })

    const callOrder: string[] = []
    vi.spyOn(bridge, "readerUpdateTabState").mockImplementation(async (req) => {
      callOrder.push(`sync:${req.tabId}:${req.fraction ?? ""}`)
    })
    const origMove = bridge.readerMoveTabToWindow.bind(bridge)
    vi.spyOn(bridge, "readerMoveTabToWindow").mockImplementation(
      async (src, tid, dst, idx) => {
        callOrder.push(`move:${tid}->${dst}`)
        return origMove(src, tid, dst, idx)
      }
    )

    renderWithProviders(<DesktopReaderApp windowId={win1.windowId} />)

    const vp = await screen.findByTestId("mock-desktop-viewport")
    expect(vp).toHaveAttribute("data-reattach-session", "sess-reattach-1")
    expect(
      screen.queryByText("Pre-existing buffered reader error")
    ).not.toBeInTheDocument()

    // Non-reader 2006 error must be filtered out; 3104 reader error must render.
    act(() => {
      tauriTestHost.emitRustError({
        operationId: "op-1",
        errorId: "err-non-reader",
        code: 2006,
        key: "library.book.not_found",
        locale: "en",
        message: "Bookshelf book not found",
        itemId: null,
      })
      tauriTestHost.emitRustError({
        operationId: "op-2",
        errorId: "err-reader-live",
        code: 3104,
        key: "client.reader.corrupted_epub",
        locale: "en",
        message: "Corrupted EPUB archive alert",
        itemId: null,
      })
    })
    expect(
      await screen.findByText("Corrupted EPUB archive alert")
    ).toBeInTheDocument()
    expect(
      screen.queryByText("Bookshelf book not found")
    ).not.toBeInTheDocument()

    // Queue a debounced relocation update, then immediately move the tab to win2 -> sync must flush BEFORE move.
    act(() => {
      latestViewportProps?.onRelocate?.({
        locator: {
          kind: "epub",
          spine_index: 1,
          href: "ch2.xhtml",
          target: {
            kind: "cfi",
            cfi: "epubcfi(/6/4!/4/2/1:0)",
          },
        },
        fraction: 0.55,
        sectionIndex: 1,
        sectionTotal: 3,
        activeTocIndex: 1,
        pageStats: { current: 2, total: 5 },
      })
    })

    const tab = screen.getByRole("tab", { name: /Alpha EPUB/i })
    fireEvent.contextMenu(tab)
    const moveTarget = await screen.findByText(/Beta EPUB \(1\)/)
    fireEvent.click(moveTarget)

    await waitFor(() => {
      expect(callOrder).toEqual([
        `sync:${win1.tabs[0]!.tabId}:0.55`,
        `move:${win1.tabs[0]!.tabId}->${win2.windowId}`,
      ])
    })
  })

  it("resets Zen hover when entering via top-bar button, hides after Portal menu closes without mouseLeave, and blocks Escape while ExternalLinkConfirmDialog is open", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const win = await bridge.readerOpenBook({
      bookId: "b-zen-btn",
      bookHash: "c".repeat(64),
      title: "Zen Button Book",
      format: "EPUB",
      newWindow: true,
    })

    render(<DesktopReaderChrome windowId={win.windowId} />)
    await screen.findByTestId("mock-desktop-viewport")

    // Hover header then click top-bar Zen button -> header must hide cleanly
    const tab = await screen.findByRole("tab", { name: /Zen Button Book/i })
    const initialHeader = tab.closest(".shrink-0")!
    fireEvent.mouseEnter(initialHeader)
    fireEvent.click(
      screen.getByRole("button", { name: /Zen mode|禅模式|专注模式/i })
    )
    await waitFor(() => {
      expect(screen.queryByRole("tablist")).not.toBeInTheDocument()
    })

    // Reveal header, open context menu, and close via Escape WITHOUT firing mouseLeave on header
    const topZone = document.querySelector(".fixed.inset-x-0.top-0.z-40.h-6")!
    fireEvent.mouseEnter(topZone)
    const revealedTab = await screen.findByRole("tab", {
      name: /Zen Button Book/i,
    })
    fireEvent.contextMenu(revealedTab)
    await screen.findByText(/Move to new window|移至新窗口/i)
    fireEvent.keyDown(document, { key: "Escape" })
    await waitFor(() => {
      expect(screen.queryByRole("tablist")).not.toBeInTheDocument()
    })

    // Open ExternalLinkConfirmDialog while in Zen mode -> Escape must NOT exit Zen mode
    act(() => {
      latestViewportProps?.onExternalLink?.("https://example.com/safe")
    })
    expect(
      await screen.findByTestId("external-link-target-url")
    ).toBeInTheDocument()

    fireEvent.keyDown(window, { key: "Escape" })
    expect(screen.queryByRole("tablist")).not.toBeInTheDocument()
  })

  it("updates DesktopReaderApp locale immediately when receiving shiro://runtime-state", async () => {
    tauriTestHost.onInvoke("get_bootstrap_state", () =>
      readyLocalState({ locale: "en" })
    )

    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)
    const win = await bridge.readerOpenBook({
      bookId: "b-locale-sync",
      bookHash: "d".repeat(64),
      title: "Locale Sync Book",
      format: "EPUB",
      newWindow: true,
    })

    const prevLang = document.documentElement.lang
    try {
      renderWithProviders(<DesktopReaderApp windowId={win.windowId} />)
      await screen.findByTestId("mock-desktop-viewport")

      expect(document.documentElement.lang).toBe("en")
      expect(
        screen.getByRole("button", { name: "Close window" })
      ).toBeInTheDocument()

      act(() => {
        tauriTestHost.emitEvent(
          "shiro://runtime-state",
          readyLocalState({ locale: "zh" })
        )
      })

      await waitFor(() => {
        expect(document.documentElement.lang).toBe("zh-CN")
        expect(
          screen.getByRole("button", { name: "关闭窗口" })
        ).toBeInTheDocument()
      })
      expect(screen.getByRole("button", { name: "目录" })).toBeInTheDocument()
      expect(
        screen.getByRole("button", { name: "阅读设置" })
      ).toBeInTheDocument()
    } finally {
      document.documentElement.lang = prevLang
    }
  })

  it("still applies bootstrap locale in DesktopReaderApp when event listener registration fails", async () => {
    tauriTestHost.onInvoke("get_bootstrap_state", () =>
      readyLocalState({ locale: "zh" })
    )

    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)
    const win = await bridge.readerOpenBook({
      bookId: "b-listener-err",
      bookHash: "e".repeat(64),
      title: "Listener Error Book",
      format: "EPUB",
      newWindow: true,
    })

    const prevLang = document.documentElement.lang
    const listenSpy = vi
      .spyOn(tauriTestHost, "listen")
      .mockRejectedValue(new Error("listen denied"))
    try {
      renderWithProviders(<DesktopReaderApp windowId={win.windowId} />)
      await screen.findByTestId("mock-desktop-viewport")

      await waitFor(() => {
        expect(document.documentElement.lang).toBe("zh-CN")
        expect(
          screen.getByRole("button", { name: "关闭窗口" })
        ).toBeInTheDocument()
      })
    } finally {
      listenSpy.mockRestore()
      document.documentElement.lang = prevLang
    }
  })

  it("parses ?window=reader&windowId=... and ?locale=... in desktop main.tsx and mounts DesktopReaderApp", async () => {
    expect(resolveReaderWindowId("?window=reader&windowId=win-42")).toBe("win-42")
    expect(resolveReaderWindowId("?window=reader&windowId=%20win-7%20")).toBe(
      "win-7"
    )
    expect(resolveReaderWindowId("?window=reader&windowId=   ")).toBeNull()
    expect(resolveReaderWindowId("?window=main&windowId=win-42")).toBeNull()
    expect(resolveReaderWindowId("")).toBeNull()
    expect(resolveReaderWindowId(undefined)).toBeNull()

    expect(resolveInitialLocale("?locale=zh")).toBe("zh")
    expect(resolveInitialLocale("?locale=en")).toBe("en")
    expect(resolveInitialLocale("?locale=ja")).toBeNull()
    expect(resolveInitialLocale(undefined)).toBeNull()

    expect(renderDesktopEntrypoint(null)).toBeNull()

    tauriTestHost.onInvoke("get_bootstrap_state", () =>
      readyLocalState({ locale: "zh" })
    )
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)
    const win = await bridge.readerOpenBook({
      bookId: "b-entrypoint",
      bookHash: "f".repeat(64),
      title: "Entrypoint Reader Book",
      format: "EPUB",
      newWindow: true,
    })

    const prevHref = window.location.href
    const prevLang = document.documentElement.lang
    const host = document.createElement("div")
    document.body.appendChild(host)
    let root: ReturnType<typeof renderDesktopEntrypoint> = null

    try {
      window.history.replaceState(
        null,
        "",
        `/?window=reader&windowId=${win.windowId}&locale=zh`
      )
      act(() => {
        root = renderDesktopEntrypoint(host)
      })
      expect(root).not.toBeNull()

      const vp = await screen.findByTestId("mock-desktop-viewport")
      expect(vp).toHaveTextContent("Entrypoint Reader Book")
      expect(
        screen.getByRole("button", { name: "关闭窗口" })
      ).toBeInTheDocument()
    } finally {
      act(() => {
        root?.unmount()
      })
      host.remove()
      window.history.replaceState(null, "", prevHref)
      setAppLocaleOverride(null)
      document.documentElement.lang = prevLang
    }
  })

  it("updates tabs, document.title, and drop slot live on shiro://reader-window-state and shiro://reader-tab-drop-preview", async () => {
    const bridge = createMockReaderBridge()
    vi.spyOn(bridge, "listenReaderWindowState").mockImplementation((handler) =>
      tauriReaderBridge.listenReaderWindowState(handler)
    )
    vi.spyOn(bridge, "listenReaderTabDropPreview").mockImplementation((handler) =>
      tauriReaderBridge.listenReaderTabDropPreview(handler)
    )
    setReaderBridgeForTest(bridge)

    const win = await bridge.readerOpenBook({
      bookId: "b-live-1",
      bookHash: "1".repeat(64),
      title: "Live Alpha",
      format: "EPUB",
      newWindow: true,
    })

    const prevTitle = document.title
    try {
      render(<DesktopReaderChrome windowId={win.windowId} />)
      await screen.findByTestId("mock-desktop-viewport")
      expect(document.title).toBe("Live Alpha - ShiroReader")
      expect(
        screen.queryByTestId("reader-tab-drop-slot")
      ).not.toBeInTheDocument()

      // Events targeting a different windowId must be ignored
      const foreignSnapshot: ReaderWindowSnapshot = {
        windowId: "other-window",
        windowLabel: "reader-other",
        tabs: [
          {
            tabId: "foreign-tab",
            bookId: "b-foreign",
            bookHash: "9".repeat(64),
            title: "Foreign Book",
            format: "EPUB",
            sessionId: null,
            currentLocator: null,
            fraction: 0,
          },
        ],
        activeTabId: "foreign-tab",
        otherWindows: [],
        canCrossWindowPointerHitTest: true,
      }
      const foreignPreview: TabDropPreviewEvent = {
        windowId: "other-window",
        insertIndex: 0,
        draggingTabTitle: "Foreign Tab",
      }
      act(() => {
        tauriTestHost.emitEvent("shiro://reader-window-state", foreignSnapshot)
        tauriTestHost.emitEvent(
          "shiro://reader-tab-drop-preview",
          foreignPreview
        )
      })
      expect(
        screen.queryByRole("tab", { name: /Foreign Book/i })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByTestId("reader-tab-drop-slot")
      ).not.toBeInTheDocument()

      // Matching shiro://reader-window-state updates rendered tabs and document.title
      const nextSnapshot: ReaderWindowSnapshot = {
        windowId: win.windowId,
        windowLabel: win.windowLabel,
        tabs: [
          ...win.tabs,
          {
            tabId: "live-tab-2",
            bookId: "b-live-2",
            bookHash: "2".repeat(64),
            title: "Live Beta",
            format: "EPUB",
            sessionId: "sess-beta",
            currentLocator: null,
            fraction: 0.4,
          },
        ],
        activeTabId: "live-tab-2",
        otherWindows: [],
        canCrossWindowPointerHitTest: true,
      }
      act(() => {
        tauriTestHost.emitEvent("shiro://reader-window-state", nextSnapshot)
      })
      expect(
        await screen.findByRole("tab", { name: /Live Beta/i })
      ).toHaveAttribute("aria-selected", "true")
      expect(document.title).toBe("Live Beta - ShiroReader")

      // Matching shiro://reader-tab-drop-preview renders and clears drop indicator slot
      act(() => {
        tauriTestHost.emitEvent("shiro://reader-tab-drop-preview", {
          windowId: win.windowId,
          insertIndex: 2,
          draggingTabTitle: "Dragged Book",
        } satisfies TabDropPreviewEvent)
      })
      expect(
        await screen.findByTestId("reader-tab-drop-slot")
      ).toBeInTheDocument()

      act(() => {
        tauriTestHost.emitEvent("shiro://reader-tab-drop-preview", {
          windowId: win.windowId,
          insertIndex: null,
          draggingTabTitle: null,
        } satisfies TabDropPreviewEvent)
      })
      await waitFor(() => {
        expect(
          screen.queryByTestId("reader-tab-drop-slot")
        ).not.toBeInTheDocument()
      })
    } finally {
      document.title = prevTitle
    }
  })

  it("executes tab strip context menu Close tabs to the right, Close other tabs, and Move to new window", async () => {
    const bridge = createMockReaderBridge()
    const closeTabSpy = vi.spyOn(bridge, "readerCloseTab")
    const tearOffSpy = vi.spyOn(bridge, "readerTearOffTab")
    setReaderBridgeForTest(bridge)

    const win1 = await bridge.readerOpenBook({
      bookId: "ctx-1",
      bookHash: "1".repeat(64),
      title: "Tab One",
      format: "EPUB",
      newWindow: true,
    })
    await bridge.readerOpenBook({
      bookId: "ctx-2",
      bookHash: "2".repeat(64),
      title: "Tab Two",
      format: "EPUB",
      newWindow: false,
    })
    const initialSnap = await bridge.readerOpenBook({
      bookId: "ctx-3",
      bookHash: "3".repeat(64),
      title: "Tab Three",
      format: "EPUB",
      newWindow: false,
    })
    const [tab1, , tab3] = initialSnap.tabs

    render(<DesktopReaderChrome windowId={win1.windowId} />)
    await screen.findByRole("tab", { name: /Tab Three/i })

    // 1. Right-click Tab Two -> Close tabs to the right closes only Tab Three
    fireEvent.contextMenu(screen.getByRole("tab", { name: /Tab Two/i }))
    fireEvent.click(
      await screen.findByText(/Close tabs to the right|关闭右侧标签页/i)
    )
    await waitFor(() => {
      expect(closeTabSpy).toHaveBeenCalledTimes(1)
      expect(closeTabSpy).toHaveBeenCalledWith(win1.windowId, tab3!.tabId)
      expect(
        screen.queryByRole("tab", { name: /Tab Three/i })
      ).not.toBeInTheDocument()
    })
    expect(screen.getByRole("tab", { name: /Tab One/i })).toBeInTheDocument()
    expect(screen.getByRole("tab", { name: /Tab Two/i })).toBeInTheDocument()

    // Re-add a third tab so 3 tabs exist (Tab One, Tab Two, Tab Four), then Close other tabs on Tab Two
    const withFourth = await bridge.readerOpenBook({
      bookId: "ctx-4",
      bookHash: "4".repeat(64),
      title: "Tab Four",
      format: "EPUB",
      newWindow: false,
    })
    const tab4 = withFourth.tabs[2]!
    await screen.findByRole("tab", { name: /Tab Four/i })

    closeTabSpy.mockClear()
    fireEvent.contextMenu(screen.getByRole("tab", { name: /Tab Two/i }))
    fireEvent.click(
      await screen.findByText(/Close other tabs|关闭其他标签页/i)
    )
    await waitFor(() => {
      expect(closeTabSpy).toHaveBeenCalledTimes(2)
      expect(closeTabSpy).toHaveBeenCalledWith(win1.windowId, tab1!.tabId)
      expect(closeTabSpy).toHaveBeenCalledWith(win1.windowId, tab4.tabId)
      expect(
        screen.queryByRole("tab", { name: /Tab One/i })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("tab", { name: /Tab Four/i })
      ).not.toBeInTheDocument()
    })
    expect(screen.getByRole("tab", { name: /Tab Two/i })).toBeInTheDocument()

    // 3. Add one more tab (Tab Five) into win1 -> Move to new window tears off Tab Five
    const withFifth = await bridge.readerOpenBook({
      bookId: "ctx-5",
      bookHash: "5".repeat(64),
      title: "Tab Five",
      format: "EPUB",
      newWindow: false,
    })
    const tab5 = withFifth.tabs[1]!
    await screen.findByRole("tab", { name: /Tab Five/i })

    fireEvent.contextMenu(screen.getByRole("tab", { name: /Tab Five/i }))
    fireEvent.click(
      await screen.findByText(/Move to new window|移至新窗口/i)
    )
    await waitFor(() => {
      expect(tearOffSpy).toHaveBeenCalledWith(win1.windowId, tab5.tabId)
      expect(
        screen.queryByRole("tab", { name: /Tab Five/i })
      ).not.toBeInTheDocument()
    })
    expect(screen.getByRole("tab", { name: /Tab Two/i })).toBeInTheDocument()
  })

  it("keeps outer reader chrome decoupled from reading surface theme across surface preset changes", async () => {
    const bridge = createMockReaderBridge()
    setReaderBridgeForTest(bridge)

    const win = await bridge.readerOpenBook({
      bookId: "b-theme-sep",
      bookHash: "f".repeat(64),
      title: "Theme Isolation Book",
      format: "EPUB",
      newWindow: true,
    })

    render(<DesktopReaderChrome windowId={win.windowId} />)

    const viewport = await screen.findByTestId("mock-desktop-viewport")
    expect(viewport).toHaveAttribute("data-reader-surface", "default")
    expect(viewport).toHaveAttribute("data-surface-bg", "#ffffff")

    const root = document.querySelector<HTMLElement>("[data-reader-root]")!
    expect(root).not.toHaveAttribute("data-dark-surface")
    expect(root.style.getPropertyValue("--sidebar")).toBe("")
    expect(root.style.backgroundColor).toBe("")

    act(() => {
      updateGlobalReaderField("appearance", "surface", "sepia_warm")
    })
    await waitFor(() => {
      expect(viewport).toHaveAttribute("data-reader-surface", "sepia_warm")
      expect(viewport).toHaveAttribute("data-surface-bg", "#f6efe2")
    })
    expect(root).not.toHaveAttribute("data-dark-surface")
    expect(root.style.getPropertyValue("--sidebar")).toBe("")
    expect(root.style.backgroundColor).toBe("")

    act(() => {
      updateGlobalReaderField("appearance", "surface", "night_dark")
    })
    await waitFor(() => {
      expect(viewport).toHaveAttribute("data-reader-surface", "night_dark")
      expect(viewport).toHaveAttribute("data-surface-bg", "#1c1d21")
    })
    expect(root).not.toHaveAttribute("data-dark-surface")
    expect(root.style.getPropertyValue("--sidebar")).toBe("")
    expect(root.style.backgroundColor).toBe("")
  })

  it("restores local reading position immediately on open and handles jump and dismiss on non-blocking cross-device progress banner", async () => {
    const bridge = createMockReaderBridge()
    const localResumeSpy = vi.spyOn(bridge, "readerGetLocalResume")
    const crossDeviceSpy = vi.spyOn(bridge, "readerQueryCrossDeviceProgress")
    setReaderBridgeForTest(bridge)

    const localLocator: NavigationLocator = {
      kind: "epub",
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:4)" },
    }
    const remoteJumpLocator: NavigationLocator = {
      kind: "epub",
      spine_index: 1,
      href: "OEBPS/ch2.xhtml",
      target: { kind: "cfi", cfi: "epubcfi(/6/4[ch2]!/4/2/1:10)" },
    }
    const remoteDismissLocator: NavigationLocator = {
      kind: "epub",
      spine_index: 1,
      href: "OEBPS/ch2.xhtml",
      target: { kind: "cfi", cfi: "epubcfi(/6/4[ch2]!/4/4/1:0)" },
    }

    bridge.setLocalResume(
      makeBookLatestPosition({
        bookId: "b-resume-jump",
        locator: localLocator,
        progression: 0.28,
      })
    )
    bridge.setCrossDevicePrompt(
      makeCrossDeviceProgressPrompt({
        bookId: "b-resume-jump",
        newerRemoteDevices: [
          makeDeviceBookProgress({
            deviceId: "dev-tablet",
            deviceAlias: "Pixel Tablet",
            locator: remoteJumpLocator,
            progression: 0.72,
          }),
        ],
      })
    )
    bridge.setCrossDevicePrompt(
      makeCrossDeviceProgressPrompt({
        bookId: "b-resume-dismiss",
        newerRemoteDevices: [
          makeDeviceBookProgress({
            deviceId: "dev-work",
            deviceAlias: "Work Desktop",
            locator: remoteDismissLocator,
            progression: 0.64,
          }),
        ],
      })
    )

    const win = await bridge.readerOpenBook({
      bookId: "b-resume-jump",
      bookHash: "1".repeat(64),
      title: "Resume Jump Book",
      format: "EPUB",
      newWindow: true,
    })

    render(<DesktopReaderChrome windowId={win.windowId} />)

    await screen.findByTestId("mock-desktop-viewport")
    await waitFor(() => {
      expect(localResumeSpy).toHaveBeenCalledWith("b-resume-jump")
      expect(crossDeviceSpy).toHaveBeenCalledWith("b-resume-jump")
      expect(latestViewportProps?.initialLocator).toEqual(localLocator)
    })

    const firstInstance = createMockDocumentInstance("Resume Jump Book")
    act(() => {
      latestViewportProps?.onInstanceReady?.(firstInstance)
    })
    await waitFor(() => {
      expect(firstInstance.goToLocator).toHaveBeenCalledWith(localLocator)
    })

    // Non-blocking cross-device progress banner: clicking Jump navigates and dismisses banner
    const jumpBanner = await screen.findByRole("status")
    expect(jumpBanner.textContent).toContain("72%")
    expect(jumpBanner.textContent).toContain("Pixel Tablet")

    const jumpButtons = within(jumpBanner).getAllByRole("button")
    expect(jumpButtons).toHaveLength(2)
    fireEvent.click(jumpButtons[0]!)

    await waitFor(() => {
      expect(firstInstance.goToLocator).toHaveBeenCalledWith(remoteJumpLocator)
      expect(screen.queryByRole("status")).not.toBeInTheDocument()
    })

    // Second book verifies Dismiss hides banner without jumping
    await bridge.readerOpenBook({
      bookId: "b-resume-dismiss",
      bookHash: "2".repeat(64),
      title: "Resume Dismiss Book",
      format: "EPUB",
      newWindow: false,
    })
    await screen.findByRole("tab", { name: /Resume Dismiss Book/i })

    const secondInstance = createMockDocumentInstance("Resume Dismiss Book")
    act(() => {
      latestViewportProps?.onInstanceReady?.(secondInstance)
    })

    const dismissBanner = await screen.findByRole("status")
    expect(dismissBanner.textContent).toContain("64%")
    expect(dismissBanner.textContent).toContain("Work Desktop")

    const dismissButtons = within(dismissBanner).getAllByRole("button")
    fireEvent.click(dismissButtons[1]!)

    await waitFor(() => {
      expect(screen.queryByRole("status")).not.toBeInTheDocument()
    })
    expect(secondInstance.goToLocator).not.toHaveBeenCalledWith(
      remoteDismissLocator
    )
  })

  it("flushes closing telemetry via readerFlushBookClose on tab close and evicts matching tabs on emitBookEviction", async () => {
    const bridge = createMockReaderBridge()
    const flushCloseSpy = vi.spyOn(bridge, "readerFlushBookClose")
    const closeTabSpy = vi.spyOn(bridge, "readerCloseTab")
    setReaderBridgeForTest(bridge)

    const tab1Locator: NavigationLocator = {
      kind: "epub",
      spine_index: 1,
      href: "OEBPS/ch2.xhtml",
      target: { kind: "cfi", cfi: "epubcfi(/6/4[ch2]!/4/2/1:2)" },
    }
    const tab2Locator: NavigationLocator = {
      kind: "epub",
      spine_index: 0,
      href: "OEBPS/ch1.xhtml",
      target: { kind: "cfi", cfi: "epubcfi(/6/2[ch1]!/4/2/1:8)" },
    }
    bridge.setLocalResume(
      makeBookLatestPosition({
        bookId: "b-evict-target",
        locator: tab2Locator,
        progression: 0.31,
      })
    )

    const win = await bridge.readerOpenBook({
      bookId: "b-flush-close",
      bookHash: "3".repeat(64),
      title: "Flush Close Book",
      format: "EPUB",
      newWindow: true,
    })

    render(<DesktopReaderChrome windowId={win.windowId} />)
    await screen.findByTestId("mock-desktop-viewport")

    // Record live relocation for Tab 1 so tab close flushes exact closing tail frame
    act(() => {
      latestViewportProps?.onRelocate?.({
        locator: tab1Locator,
        fraction: 0.44,
        unitOffset: 0.35,
        sectionIndex: 1,
        sectionTotal: 2,
        activeTocIndex: 1,
        pageStats: null,
      })
    })

    const withEvictBook = await bridge.readerOpenBook({
      bookId: "b-evict-target",
      bookHash: "4".repeat(64),
      title: "Evict Target Book",
      format: "EPUB",
      newWindow: false,
    })
    const evictTabId = withEvictBook.tabs.find(
      (tab) => tab.bookId === "b-evict-target"
    )!.tabId
    await screen.findByRole("tab", { name: /Evict Target Book/i })
    await waitFor(() => {
      expect(latestViewportProps?.initialLocator).toEqual(tab2Locator)
    })

    await bridge.readerOpenBook({
      bookId: "b-stay-open",
      bookHash: "5".repeat(64),
      title: "Keep Open Book",
      format: "EPUB",
      newWindow: false,
    })

    await screen.findByRole("tab", { name: /Keep Open Book/i })

    // 1. Closing Tab 1 flushes closing telemetry sample before closing tab
    const closeTab1Btn = screen.getByRole("button", {
      name: /Close tab: Flush Close Book|关闭标签页.*Flush Close Book/i,
    })
    fireEvent.click(closeTab1Btn)

    await waitFor(() => {
      expect(flushCloseSpy).toHaveBeenCalledWith(
        "b-flush-close",
        expect.objectContaining({
          bookId: "b-flush-close",
          payload: expect.objectContaining({
            stream: "progress_sample",
            data: expect.objectContaining({
              progression: 0.44,
              visible_start_offset: null,
              visible_end_offset: null,
              is_closing_flush: true,
            }),
          }),
        })
      )
      expect(
        screen.queryByRole("tab", { name: /Flush Close Book/i })
      ).not.toBeInTheDocument()
    })
    expect(bridge.getRecordedTelemetry("b-flush-close")).toHaveLength(1)

    // 2. emitBookEviction flushes & closes only matching tab while leaving unaffected tabs open
    act(() => {
      bridge.emitBookEviction({
        book_ids: ["b-evict-target"],
        reason: "effectively_archived",
      })
    })

    await waitFor(() => {
      expect(closeTabSpy).toHaveBeenCalledWith(win.windowId, evictTabId)
      expect(
        screen.queryByRole("tab", { name: /Evict Target Book/i })
      ).not.toBeInTheDocument()
    })
    expect(flushCloseSpy).toHaveBeenCalledWith(
      "b-evict-target",
      expect.objectContaining({
        bookId: "b-evict-target",
        payload: expect.objectContaining({
          stream: "progress_sample",
          data: expect.objectContaining({
            is_closing_flush: true,
          }),
        }),
      })
    )
    expect(
      screen.getByRole("tab", { name: /Keep Open Book/i })
    ).toBeInTheDocument()
  })
})
