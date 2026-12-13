import { createElement, useState } from "react"
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import { beforeEach, describe, expect, it, vi } from "vitest"
import { setReaderBridgeForTest } from "@shiro/ui-shared/api/reader-bridge"
import { SelectionToolbar } from "@shiro/ui-shared/features/reader/components/selection-toolbar"
import type { EngineCapabilities } from "@shiro/ui-shared/features/reader/contracts/engine"
import type {
  SelectionActionPlugin,
  SelectionContext,
} from "@shiro/ui-shared/features/reader/contracts/selection"
import { SelectionActionRegistry } from "@shiro/ui-shared/features/reader/selection/action-registry"
import { SectionLifecycleBridge } from "@shiro/ui-shared/features/reader/engine/epub/section-bridge"
import {
  copyActionPlugin,
  writeTextToClipboard,
} from "@shiro/ui-shared/features/reader/selection/plugins/copy-action"
import { highlightActionPlugin } from "@shiro/ui-shared/features/reader/selection/plugins/highlight-actions"
import { SelectionObserver } from "@shiro/ui-shared/features/reader/selection/selection-observer"
import { resetRegionStoreForTest } from "@shiro/ui-shared/region"
import { createMockReaderBridge } from "../../../support/fake-reader"

const UUID_V7_REGEX =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i

const BASE_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
}

function makeRect(left: number, top: number, width: number, height: number): DOMRect {
  return {
    left,
    top,
    width,
    height,
    right: left + width,
    bottom: top + height,
    x: left,
    y: top,
    toJSON: () => ({}),
  }
}

function createSelectionTestDoc(text: string): {
  readonly doc: Document
  readonly p: HTMLElement
  setSelectionState: (collapsed: boolean, value: string) => void
  removeAllRangesSpy: ReturnType<typeof vi.fn>
} {
  const doc = new DOMParser().parseFromString(
    `<?xml version="1.0" encoding="utf-8"?>
     <html xmlns="http://www.w3.org/1999/xhtml">
       <body><p id="p-1">${text}</p></body>
     </html>`,
    "application/xhtml+xml"
  )
  const p = doc.getElementById("p-1")!
  const range = doc.createRange()
  range.setStart(p.firstChild!, 0)
  range.setEnd(p.firstChild!, Math.min(text.length, 10))
  range.getClientRects = () => [makeRect(200, 180, 120, 22)] as unknown as DOMRectList
  range.getBoundingClientRect = () => makeRect(200, 180, 120, 22)

  let isCollapsed = true
  let currentText = ""
  const removeAllRangesSpy = vi.fn(() => {
    isCollapsed = true
    currentText = ""
  })

  Object.defineProperty(doc, "defaultView", {
    value: {
      frameElement: null,
      getSelection: () => ({
        get isCollapsed() {
          return isCollapsed
        },
        get rangeCount() {
          return isCollapsed ? 0 : 1
        },
        toString: () => currentText,
        getRangeAt: () => range,
        removeAllRanges: removeAllRangesSpy,
      }),
    },
    configurable: true,
  })

  return {
    doc,
    p,
    setSelectionState: (collapsed, value) => {
      isCollapsed = collapsed
      currentText = value
    },
    removeAllRangesSpy,
  }
}

describe("SelectionObserver, SelectionToolbar, and copyActionPlugin", () => {
  beforeEach(() => {
    resetRegionStoreForTest()
    setReaderBridgeForTest(createMockReaderBridge())
  })

  it("ignores collapsed carets, hides while dragging, renders Copy on release, preserves selection on mousedown, and copies text", async () => {
    const writeTextMock = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    })

    const container = document.createElement("div")
    container.getBoundingClientRect = () => makeRect(0, 0, 1000, 800)

    const { doc, setSelectionState, removeAllRangesSpy } = createSelectionTestDoc(
      "Hello ShiroReader selection world"
    )

    const registry = new SelectionActionRegistry([copyActionPlugin])
    let observer!: SelectionObserver

    function Harness() {
      const [selection, setSelection] = useState<SelectionContext | null>(null)
      if (!observer) {
        observer = new SelectionObserver({
          tabId: "tab-1",
          bookId: "book-1",
          bookHash: "hash-1",
          format: "EPUB",
          getContainer: () => container,
          getSectionHref: () => "ch1.xhtml",
          onSelectionChange: setSelection,
        })
        observer.attachSection(0, doc, "epubcfi(/6/2[ch1]!)")
      }
      return createElement(SelectionToolbar, {
        selection,
        capabilities: BASE_CAPS,
        registry,
      })
    }

    render(createElement(Harness))

    // 1. Collapsed selection (e.g. paginator anchor jump) must NOT open toolbar
    setSelectionState(true, "")
    doc.dispatchEvent(new Event("pointerup"))
    expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

    // 2. While pointer is down (dragging), selectionchange must NOT flash toolbar
    doc.dispatchEvent(new Event("pointerdown"))
    setSelectionState(false, "Hello ShiroReader")
    doc.dispatchEvent(new Event("selectionchange"))
    expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

    // 3. On pointerup, toolbar appears with Copy action
    doc.dispatchEvent(new Event("pointerup"))
    const copyButton = await screen.findByRole("button", { name: /Copy|复制/i })
    expect(copyButton).toBeInTheDocument()

    // 4. mousedown on button must preventDefault so iframe selection is not lost
    const mousedownEvent = new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
    })
    copyButton.dispatchEvent(mousedownEvent)
    expect(mousedownEvent.defaultPrevented).toBe(true)
    expect(removeAllRangesSpy).not.toHaveBeenCalled()

    // 5. Clicking Copy writes clipboard and calls clearSelection()
    fireEvent.click(copyButton)
    await waitFor(() => {
      expect(writeTextMock).toHaveBeenCalledWith("Hello ShiroReader")
      expect(removeAllRangesSpy).toHaveBeenCalledTimes(1)
    })
    expect(screen.queryByRole("toolbar")).not.toBeInTheDocument()

    observer.dispose()
  })

  it("supports custom plugins returning open_subpanel to render inline secondary panels", async () => {
    const customPlugin: SelectionActionPlugin = {
      id: "ext.note",
      group: "annotation",
      order: 20,
      labelKey: "local.reader.selection.copy",
      renderIcon: () => createElement("span", null, "N"),
      execute: async () => ({ outcome: "open_subpanel" }),
      renderSubpanel: (ctx, controls) =>
        createElement(
          "div",
          null,
          createElement("span", null, `Note for: ${ctx.text}`),
          createElement("input", {
            "aria-label": "Note input",
            type: "text",
          }),
          createElement(
            "button",
            { type: "button", onClick: () => controls.collapseSubpanel() },
            "Collapse"
          )
        ),
    }

    const registry = new SelectionActionRegistry([copyActionPlugin, customPlugin])
    const clearSpy = vi.fn()
    const selection: SelectionContext = {
      tabId: "tab-1",
      bookId: "book-1",
      bookHash: "hash-1",
      format: "EPUB",
      sectionIndex: 0,
      locator: null,
      text: "Selected excerpt",
      anchor: {
        preferredPlacement: "top",
        anchorX: 300,
        topY: 200,
        bottomY: 240,
      },
      clearSelection: clearSpy,
    }

    render(
      createElement(SelectionToolbar, {
        selection,
        capabilities: BASE_CAPS,
        registry,
        viewportCssVars: {
          "--sidebar": "#1a1a1a",
          "--reader-fg": "#f5f5f5",
        },
        isDarkSurface: true,
      })
    )

    const toolbar = screen.getByRole("toolbar")
    expect(toolbar).toHaveAttribute("data-dark-surface", "true")
    expect(toolbar.style.getPropertyValue("--sidebar")).toBe("#1a1a1a")
    expect(toolbar.style.getPropertyValue("--reader-fg")).toBe("#f5f5f5")

    const buttons = screen.getAllByRole("button")
    expect(buttons).toHaveLength(2)

    fireEvent.click(buttons[1]!)
    const subpanel = await screen.findByTestId("selection-toolbar-subpanel")
    expect(subpanel).toHaveTextContent("Note for: Selected excerpt")

    // mousedown on subpanel input must NOT be preventDefaulted so typing/focus works
    const noteInput = screen.getByRole("textbox", { name: "Note input" })
    const inputMouseDown = new MouseEvent("mousedown", {
      bubbles: true,
      cancelable: true,
    })
    noteInput.dispatchEvent(inputMouseDown)
    expect(inputMouseDown.defaultPrevented).toBe(false)

    fireEvent.click(screen.getByRole("button", { name: "Collapse" }))
    expect(
      screen.queryByTestId("selection-toolbar-subpanel")
    ).not.toBeInTheDocument()

    // Clicking outside the toolbar clears the active selection
    fireEvent.pointerDown(document.body)
    expect(clearSpy).toHaveBeenCalledTimes(1)
  })

  it("preserves toolbar on unrelated sidebar/subpanel scroll and refcounts Android selection menu suppression", async () => {
    const setSuppressSpy = vi.fn()
    const prevBridge = window.__SHIRO_ANDROID_READER__
    window.__SHIRO_ANDROID_READER__ = {
      setSuppressSelectionMenu: setSuppressSpy,
    }

    const container = document.createElement("div")
    container.getBoundingClientRect = () => makeRect(0, 0, 1000, 800)
    const unrelatedAside = document.createElement("aside")
    document.body.appendChild(container)
    document.body.appendChild(unrelatedAside)

    const doc = new DOMParser().parseFromString(
      `<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"><body><p id="p1">Scrollable test text</p><input id="chap-input" type="text" /></body></html>`,
      "application/xhtml+xml"
    )
    const p1 = doc.getElementById("p1")!
    const range = doc.createRange()
    range.setStart(p1.firstChild!, 0)
    range.setEnd(p1.firstChild!, 10)
    range.getClientRects = () => [makeRect(100, 200, 120, 20)] as unknown as DOMRectList

    const iframe = document.createElement("iframe")
    Object.defineProperty(iframe, "offsetWidth", { value: 1000 })
    Object.defineProperty(iframe, "offsetHeight", { value: 800 })
    iframe.getBoundingClientRect = () => makeRect(0, 0, 1000, 800)
    Object.defineProperty(doc, "defaultView", {
      value: {
        frameElement: iframe,
        getSelection: () => ({
          isCollapsed: false,
          rangeCount: 1,
          toString: () => "Scrollable",
          getRangeAt: () => range,
          removeAllRanges: vi.fn(),
        }),
      },
    })

    let latestSel: SelectionContext | null = null
    const obsA = new SelectionObserver({
      tabId: "tab-a",
      bookId: "b1",
      bookHash: "h1",
      format: "EPUB",
      getContainer: () => container,
      getSectionHref: () => "ch1.xhtml",
      isAndroid: () => true,
      onSelectionChange: (sel) => {
        latestSel = sel
      },
    })
    obsA.attachSection(0, doc, "/6/2!")
    doc.dispatchEvent(new Event("pointerup"))
    expect(latestSel).not.toBeNull()

    // Scrolling an unrelated sibling <aside> must NOT dismiss the active selection
    unrelatedAside.dispatchEvent(new Event("scroll", { bubbles: false }))
    expect(latestSel).not.toBeNull()

    // Scrolling the viewport container DOES dismiss it
    container.dispatchEvent(new Event("scroll", { bubbles: false }))
    expect(latestSel).toBeNull()

    // Overlapping Android observers: disposing obsA while obsB is active keeps suppression true
    setSuppressSpy.mockClear()
    const obsB = new SelectionObserver({
      tabId: "tab-b",
      bookId: "b2",
      bookHash: "h2",
      format: "EPUB",
      getContainer: () => container,
      getSectionHref: () => "ch1.xhtml",
      isAndroid: () => true,
      onSelectionChange: () => {},
    })
    expect(setSuppressSpy).toHaveBeenLastCalledWith(true)

    obsA.dispose()
    expect(setSuppressSpy).toHaveBeenLastCalledWith(true)

    // Focusing an editable input inside outer doc temporarily disables suppression
    const outerInput = document.createElement("input")
    document.body.appendChild(outerInput)
    outerInput.focus()
    outerInput.dispatchEvent(new FocusEvent("focusin", { bubbles: true }))
    expect(setSuppressSpy).toHaveBeenLastCalledWith(false)
    outerInput.blur()
    outerInput.dispatchEvent(new FocusEvent("focusout", { bubbles: true }))
    await Promise.resolve()
    expect(setSuppressSpy).toHaveBeenLastCalledWith(true)

    // Disposing the last observer restores suppression to false
    obsB.dispose()
    expect(setSuppressSpy).toHaveBeenLastCalledWith(false)

    outerInput.remove()
    container.remove()
    unrelatedAside.remove()
    window.__SHIRO_ANDROID_READER__ = prevBridge
  })

  it("clamps SelectionToolbar horizontally within viewportBounds so sidebars are never overlapped", () => {
    const registry = new SelectionActionRegistry([copyActionPlugin])
    const selection: SelectionContext = {
      tabId: "tab-bounds",
      bookId: "book-1",
      bookHash: "hash-1",
      format: "EPUB",
      sectionIndex: 0,
      text: "Sidebar edge selection",
      locator: {
        kind: "epub",
        spine_index: 0,
        href: "ch1.xhtml",
        target: {
          cfi: "epubcfi(/6/2!/4/2,/1:0,/1:22)",
        },
      },
      anchor: {
        preferredPlacement: "top",
        anchorX: 295, // Very close to left edge of viewport when 288px TOC sidebar is open
        topY: 200,
        bottomY: 230,
      },
      clearSelection: vi.fn(),
    }

    render(
      <SelectionToolbar
        selection={selection}
        capabilities={BASE_CAPS}
        registry={registry}
        viewportBounds={{ left: 288, top: 40, width: 600, height: 700 }}
      />
    )

    const toolbar = screen.getByRole("toolbar")
    const leftPx = Number.parseFloat(toolbar.style.left)
    // Must respect left sidebar bound (288 + EDGE_MARGIN_PX 12 = 300), not window left (0)
    expect(leftPx).toBeGreaterThanOrEqual(300)
  })

  it("debounces selectionchange by 140ms and falls back to hidden textarea execCommand when Clipboard API rejects", async () => {
    vi.useFakeTimers()
    try {
      const container = document.createElement("div")
      container.getBoundingClientRect = () => makeRect(0, 0, 1000, 800)
      const { doc, setSelectionState } = createSelectionTestDoc(
        "Debounced selection excerpt"
      )

      const emitted: Array<SelectionContext | null> = []
      const observer = new SelectionObserver({
        tabId: "tab-debounce",
        bookId: "b1",
        bookHash: "h1",
        format: "EPUB",
        getContainer: () => container,
        getSectionHref: () => "ch1.xhtml",
        onSelectionChange: (sel) => emitted.push(sel),
      })
      observer.attachSection(0, doc, "epubcfi(/6/2!)")

      setSelectionState(false, "Debounced")
      doc.dispatchEvent(new Event("selectionchange"))
      vi.advanceTimersByTime(100)
      expect(emitted).toHaveLength(0)

      vi.advanceTimersByTime(45)
      expect(emitted).toHaveLength(1)
      expect(emitted[0]?.text).toBe("Debounced")

      observer.dispose()
    } finally {
      vi.useRealTimers()
    }

    // Clipboard API rejects -> writeTextToClipboard falls back to temporary textarea + execCommand('copy')
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: vi.fn().mockRejectedValue(new Error("WebView focus denied")),
      },
      configurable: true,
    })
    const prevExecCommand = document.execCommand
    const execCommandSpy = vi.fn(() => true)
    document.execCommand = execCommandSpy

    try {
      await writeTextToClipboard("Fallback clipboard text")
      expect(execCommandSpy).toHaveBeenCalledWith("copy")
      // Temporary off-screen textarea must be cleaned up from DOM
      expect(document.querySelectorAll("textarea")).toHaveLength(0)
    } finally {
      document.execCommand = prevExecCommand
    }
  })

  it("clearNativeSelection removes DOM ranges without dismissing the active selection and suppresses tap hit-testing/page-turn on dismissal", () => {
    const container = document.createElement("div")
    container.getBoundingClientRect = () => makeRect(0, 0, 1000, 800)
    const { doc, setSelectionState, removeAllRangesSpy } = createSelectionTestDoc(
      "Detachable native selection excerpt"
    )

    let currentSelection: SelectionContext | null = null
    const observer = new SelectionObserver({
      tabId: "tab-detach",
      bookId: "b1",
      bookHash: "h1",
      format: "EPUB",
      getContainer: () => container,
      getSectionHref: () => "ch1.xhtml",
      onSelectionChange: (sel) => {
        currentSelection = sel
      },
    })
    const onViewportTap = vi.fn()
    const onTapHitTest = vi.fn(() => false)
    const bridge = new SectionLifecycleBridge({
      container,
      onViewportTap,
      onTapHitTest,
      hasActiveSelection: () => observer.getCurrentSelection() !== null,
      onKeyCommand: vi.fn(),
    })

    // Match FoliateEpubEngine mount order: bridge registers before observer
    bridge.mountSection(0, doc)
    observer.attachSection(0, doc, "epubcfi(/6/2!)")

    doc.dispatchEvent(
      new PointerEvent("pointerdown", {
        button: 0,
        isPrimary: true,
        pointerId: 1,
        clientX: 200,
        clientY: 180,
      })
    )
    setSelectionState(false, "Detachable")
    doc.dispatchEvent(
      new PointerEvent("pointerup", {
        button: 0,
        isPrimary: true,
        pointerId: 1,
        clientX: 300,
        clientY: 180,
      })
    )

    expect(currentSelection).not.toBeNull()

    // Detaching native selection clears DOM ranges, keeps active selection alive across collapsed selectionchange
    currentSelection!.clearNativeSelection?.()
    expect(removeAllRangesSpy).toHaveBeenCalledTimes(1)
    doc.dispatchEvent(new Event("selectionchange"))
    expect(currentSelection).not.toBeNull()
    expect(observer.getCurrentSelection()).not.toBeNull()

    // Tapping inside section doc dismisses the active selection without firing tap hit-test or viewport tap
    doc.dispatchEvent(
      new PointerEvent("pointerdown", {
        button: 0,
        isPrimary: true,
        pointerId: 2,
        clientX: 400,
        clientY: 300,
      })
    )
    expect(currentSelection).toBeNull()
    expect(observer.getCurrentSelection()).toBeNull()
    doc.dispatchEvent(
      new PointerEvent("pointerup", {
        button: 0,
        isPrimary: true,
        pointerId: 2,
        clientX: 400,
        clientY: 300,
      })
    )
    expect(onTapHitTest).not.toHaveBeenCalled()
    expect(onViewportTap).not.toHaveBeenCalled()

    // Next tap after selection dismissal triggers tap hit-test and viewport tap normally
    doc.dispatchEvent(
      new PointerEvent("pointerdown", {
        button: 0,
        isPrimary: true,
        pointerId: 3,
        clientX: 400,
        clientY: 300,
      })
    )
    doc.dispatchEvent(
      new PointerEvent("pointerup", {
        button: 0,
        isPrimary: true,
        pointerId: 3,
        clientX: 400,
        clientY: 300,
      })
    )
    expect(onTapHitTest).toHaveBeenCalledTimes(1)
    expect(onViewportTap).toHaveBeenCalledTimes(1)

    bridge.dispose()
    observer.dispose()
  })

  it("passes distinct UUIDv7 commandIds independent of spanId for highlight add, color/style restyle, and remove with void return convergence", async () => {
    const mockBridge = createMockReaderBridge()
    setReaderBridgeForTest(mockBridge)

    const addSpy = vi.spyOn(mockBridge, "bookHighlightAdd")
    const restyleSpy = vi.spyOn(mockBridge, "bookHighlightRestyle")
    const removeSpy = vi.spyOn(mockBridge, "bookHighlightRemove")
    const clearNativeSelection = vi.fn()

    const registry = new SelectionActionRegistry([copyActionPlugin, highlightActionPlugin])
    const selection: SelectionContext = {
      tabId: "tab-hl-idempotent",
      bookId: "book-hl-idempotent",
      bookHash: "h".repeat(64),
      format: "EPUB",
      sectionIndex: 0,
      progression: 0.35,
      text: "Idempotent highlight passage",
      locator: { kind: "epub", spine_index: 0, href: "ch1.xhtml", target: { cfi: "epubcfi(/6/2!/4/2,/1:0,/1:28)" } },
      anchor: { preferredPlacement: "top", anchorX: 320, topY: 220, bottomY: 244 },
      clearSelection: vi.fn(),
      clearNativeSelection,
    }

    render(<SelectionToolbar selection={selection} capabilities={BASE_CAPS} registry={registry} />)

    const getHighlightToggle = () => {
      const btn = within(screen.getByTestId("selection-toolbar-actions"))
        .getAllByRole("button")
        .find((el) => el.hasAttribute("aria-pressed"))
      expect(btn).toBeDefined()
      return btn!
    }
    const assertValidCommandId = (commandId: string | undefined, spanId: string) => {
      expect(commandId).toMatch(UUID_V7_REGEX)
      expect(commandId).not.toBe(spanId)
    }

    // 1. Add highlight -> independent UUIDv7 commandId !== spanId, void return
    expect(getHighlightToggle()).toHaveAttribute("aria-pressed", "false")
    fireEvent.click(getHighlightToggle())
    await waitFor(() => {
      expect(addSpy).toHaveBeenCalledTimes(1)
      expect(clearNativeSelection).toHaveBeenCalledTimes(1)
    })
    const [addInput, addCommandId] = addSpy.mock.calls[0]!
    expect(addInput.id).toMatch(UUID_V7_REGEX)
    assertValidCommandId(addCommandId, addInput.id)
    expect(await addSpy.mock.results[0]!.value).toBeUndefined()
    expect(getHighlightToggle()).toHaveAttribute("aria-pressed", "true")

    // 2. Restyle color -> new UUIDv7 commandId !== spanId, void return
    const altColorBtn = within(await screen.findByTestId("selection-toolbar-color-row"))
      .getAllByRole("button")
      .find((btn) => btn.getAttribute("aria-pressed") !== "true")!
    fireEvent.click(altColorBtn)
    await waitFor(() => { expect(restyleSpy).toHaveBeenCalledTimes(1) })
    const [colorBookId, colorSpanId, colorAppearance, colorCommandId] = restyleSpy.mock.calls[0]!
    expect([colorBookId, colorSpanId, colorAppearance.style]).toEqual([selection.bookId, addInput.id, "highlight"])
    assertValidCommandId(colorCommandId, addInput.id)
    expect(await restyleSpy.mock.results[0]!.value).toBeUndefined()
    expect(altColorBtn).toHaveAttribute("aria-pressed", "true")

    // 3. Restyle style -> new UUIDv7 commandId !== spanId, void return
    const altStyleBtn = within(screen.getByTestId("selection-toolbar-style-row"))
      .getAllByRole("button")
      .find((btn) => btn.getAttribute("aria-pressed") !== "true")!
    fireEvent.click(altStyleBtn)
    await waitFor(() => { expect(restyleSpy).toHaveBeenCalledTimes(2) })
    const [styleBookId, styleSpanId, styleAppearance, styleCommandId] = restyleSpy.mock.calls[1]!
    expect([styleBookId, styleSpanId]).toEqual([selection.bookId, addInput.id])
    expect(styleAppearance.style).not.toBe("highlight")
    assertValidCommandId(styleCommandId, addInput.id)
    expect(await restyleSpy.mock.results[1]!.value).toBeUndefined()
    expect(altStyleBtn).toHaveAttribute("aria-pressed", "true")

    // 4. Remove highlight -> new UUIDv7 commandId !== spanId, void return & UI reset
    fireEvent.click(getHighlightToggle())
    await waitFor(() => { expect(removeSpy).toHaveBeenCalledTimes(1) })
    const [removeBookId, removeSpanId, removeCommandId] = removeSpy.mock.calls[0]!
    expect([removeBookId, removeSpanId]).toEqual([selection.bookId, addInput.id])
    assertValidCommandId(removeCommandId, addInput.id)
    expect(await removeSpy.mock.results[0]!.value).toBeUndefined()
    await waitFor(() => {
      expect(screen.queryByTestId("selection-toolbar-highlight-panel")).not.toBeInTheDocument()
      expect(getHighlightToggle()).toHaveAttribute("aria-pressed", "false")
    })

    // 5. Direct highlightActionPlugin.execute also emits distinct UUIDv7 commandId !== spanId
    expect(await highlightActionPlugin.execute(selection)).toEqual({ outcome: "open_subpanel" })
    const [pluginInput, pluginCommandId] = addSpy.mock.calls[1]!
    expect(pluginInput.id).toMatch(UUID_V7_REGEX)
    assertValidCommandId(pluginCommandId, pluginInput.id)
    expect(await addSpy.mock.results[1]!.value).toBeUndefined()

    expect(
      new Set([
        addInput.id, addCommandId, colorCommandId, styleCommandId, removeCommandId, pluginInput.id, pluginCommandId,
      ]).size
    ).toBe(7)
    expect(mockBridge.getRecordedAnnotationCommands()).toEqual([
      { command: "book_highlight_add", commandId: addCommandId },
      { command: "book_highlight_restyle", commandId: colorCommandId },
      { command: "book_highlight_restyle", commandId: styleCommandId },
      { command: "book_highlight_remove", commandId: removeCommandId },
      { command: "book_highlight_add", commandId: pluginCommandId },
    ])
  })
})
