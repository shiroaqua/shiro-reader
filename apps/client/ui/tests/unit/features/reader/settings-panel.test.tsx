import { fireEvent, render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { describe, expect, it, vi } from "vitest"
import { setReaderBridgeForTest } from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "../../../support/fake-reader"
import {
  Sheet,
  SheetContent,
  SheetTitle,
} from "@shiro/ui-shared/components/ui/sheet"
import { FontPickerModal } from "@shiro/ui-shared/features/reader/components/settings-panel/FontPickerModal"
import { ReaderSettingsPanel } from "@shiro/ui-shared/features/reader/components/settings-panel/ReaderSettingsPanel"
import type { EngineCapabilities } from "@shiro/ui-shared/features/reader/contracts/engine"
import { getDefaultReaderProfile } from "@shiro/ui-shared/features/reader/settings/defaults"
import {
  ensureReaderSettingsLoaded,
  flushPendingReaderSettingsWrites,
} from "@shiro/ui-shared/features/reader/settings/reader-settings-store"

const REFLOW_CAPS: EngineCapabilities = {
  supportsReflowTypography: true,
  supportsPublisherStyleOverride: true,
  supportsFlowSwitch: true,
  supportsColumnSwitch: true,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: false,
}

const FIXED_LAYOUT_CAPS: EngineCapabilities = {
  supportsReflowTypography: false,
  supportsPublisherStyleOverride: false,
  supportsFlowSwitch: false,
  supportsColumnSwitch: false,
  supportsTextSelection: true,
  supportsToc: true,
  supportsFixedZoom: true,
}

async function openOverflowMenu(user: ReturnType<typeof userEvent.setup>) {
  await user.click(
    screen.getByRole("button", { name: /More actions|更多操作/i })
  )
}

async function selectScopeFromMenu(
  user: ReturnType<typeof userEvent.setup>,
  scope: "global" | "book"
) {
  await openOverflowMenu(user)
  const pattern =
    scope === "global"
      ? /Global Defaults|全局默认/i
      : /Current Book|仅当前书籍/i
  await user.click(await screen.findByRole("menuitemradio", { name: pattern }))
}

describe("ReaderSettingsPanel", () => {
  it("partitions settings by category tabs, unmounts inactive tabs, and updates header title", async () => {
    const user = userEvent.setup()
    setReaderBridgeForTest(createMockReaderBridge())
    await ensureReaderSettingsLoaded()

    render(
      <ReaderSettingsPanel
        bookHash="tab-partition-book"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )

    const typographyTab = screen.getByRole("tab", {
      name: /^(Font|字体)$/i,
    })
    const layoutTab = screen.getByRole("tab", {
      name: /^(Layout|排版与布局)$/i,
    })
    const surfaceTab = screen.getByRole("tab", {
      name: /^(Theme|阅读主题)$/i,
    })
    const behaviorTab = screen.getByRole("tab", {
      name: /^(Behavior|阅读模式与交互)$/i,
    })

    expect(typographyTab).toHaveAttribute("aria-selected", "true")
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      /^(Font|字体)$/i
    )
    expect(
      screen.getByRole("slider", { name: /Font Size|字号/i })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("slider", { name: /Line Height|行高/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("switch", { name: /Hyphenation|自动断词/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("switch", {
        name: /Override Publisher Styles|覆盖书籍内置样式/i,
      })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("slider", { name: /Paragraph Indent|首行缩进/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /Paper Light|纯净纸白/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /Scrolled|滚动/i })
    ).not.toBeInTheDocument()

    await user.click(layoutTab)
    expect(layoutTab).toHaveAttribute("aria-selected", "true")
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      /^(Layout|排版与布局)$/i
    )
    expect(
      screen.getByRole("slider", { name: /Paragraph Indent|首行缩进/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("slider", { name: /Line Height|行高/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("switch", { name: /Hyphenation|自动断词/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("switch", {
        name: /Override Publisher Styles|覆盖书籍内置样式/i,
      })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("slider", { name: /Font Size|字号/i })
    ).not.toBeInTheDocument()

    await user.click(surfaceTab)
    expect(surfaceTab).toHaveAttribute("aria-selected", "true")
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      /^(Theme|阅读主题)$/i
    )
    const defaultThemeBtn = screen.getByRole("button", {
      name: /Default|默认/i,
    })
    expect(defaultThemeBtn).toBeInTheDocument()
    expect(defaultThemeBtn).toHaveAttribute("aria-pressed", "true")
    expect(
      screen.getByRole("button", { name: /Paper Light|纯净纸白/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Sepia Warm|羊皮暖黄/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Eye Green|护眼豆沙/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Night Dark|柔和深灰/i })
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /AMOLED Black|纯黑 OLED/i })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /Follow App|跟随应用/i })
    ).not.toBeInTheDocument()
    expect(
      screen.queryByRole("slider", { name: /Paragraph Indent|首行缩进/i })
    ).not.toBeInTheDocument()

    await user.click(behaviorTab)
    expect(behaviorTab).toHaveAttribute("aria-selected", "true")
    expect(screen.getByRole("heading", { level: 2 })).toHaveTextContent(
      /^(Behavior|阅读模式与交互)$/i
    )
    expect(
      screen.getByRole("button", { name: /Scrolled|滚动/i })
    ).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: /Paper Light|纯净纸白/i })
    ).not.toBeInTheDocument()
  })

  it("defaults to Global when book has no overrides and to Current Book when overrides exist, including across bookHash changes", async () => {
    const user = userEvent.setup()
    const bridge = createMockReaderBridge()
    await bridge.readerSetBookOverride("book-with-overrides", {
      typography: { fontSizePx: 26 },
      appearance: { surface: "sepia_warm" },
    })
    setReaderBridgeForTest(bridge)
    await ensureReaderSettingsLoaded()

    const { rerender } = render(
      <ReaderSettingsPanel
        bookHash="book-without-overrides"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )

    expect(
      screen.queryByTestId("settings-scope-indicator")
    ).not.toBeInTheDocument()
    await openOverflowMenu(user)
    expect(
      await screen.findByRole("menuitemradio", {
        name: /Global Defaults|全局默认/i,
      })
    ).toHaveAttribute("aria-checked", "true")
    expect(
      screen.getByRole("menuitemradio", { name: /Current Book|仅当前书籍/i })
    ).toHaveAttribute("aria-checked", "false")
    await user.keyboard("{Escape}")

    rerender(
      <ReaderSettingsPanel
        bookHash="book-with-overrides"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )

    expect(screen.getByTestId("settings-scope-indicator")).toHaveTextContent(
      /Current Book.*2|仅当前书籍.*2/i
    )
    expect(
      screen.getByTestId("section-override-dot-typography")
    ).toBeInTheDocument()
    expect(
      screen.queryByTestId("section-override-dot-layout")
    ).not.toBeInTheDocument()
    expect(
      screen.getByTestId("section-override-dot-appearance")
    ).toBeInTheDocument()
    expect(
      screen.getByTestId("override-dot-typography-fontSizePx")
    ).toBeInTheDocument()
    expect(
      (
        screen.getByRole("slider", {
          name: /Font Size|字号/i,
        }) as HTMLInputElement
      ).value
    ).toBe("26")

    await openOverflowMenu(user)
    const bookScopeRadio = await screen.findByRole("menuitemradio", {
      name: /Current Book|仅当前书籍/i,
    })
    expect(bookScopeRadio).toHaveAttribute("aria-checked", "true")
    expect(bookScopeRadio).toHaveTextContent("2")
    await user.keyboard("{Escape}")

    await user.click(screen.getByRole("tab", { name: /^(Theme|阅读主题)$/i }))
    expect(
      screen.getByTestId("override-dot-appearance-surface")
    ).toBeInTheDocument()

    // Switching back to a book without overrides automatically resets default scope to Global
    rerender(
      <ReaderSettingsPanel
        bookHash="book-without-overrides"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )
    expect(
      screen.queryByTestId("settings-scope-indicator")
    ).not.toBeInTheDocument()
    expect(
      screen.queryByTestId("override-dot-appearance-surface")
    ).not.toBeInTheDocument()
  })

  it("isolates Global Defaults vs Current Book scope via the overflow menu, consolidates resets, and disables paginated-only controls in scrolled flow", async () => {
    const user = userEvent.setup()
    const bridge = createMockReaderBridge()
    const updateGlobalSpy = vi.spyOn(bridge, "readerUpdateGlobalSettings")
    const resetOverrideSpy = vi.spyOn(bridge, "readerResetBookOverride")
    setReaderBridgeForTest(bridge)
    await ensureReaderSettingsLoaded()

    const { rerender } = render(
      <ReaderSettingsPanel
        bookHash="book-hash-iso"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )

    // No inline reset buttons exist directly in the panel body
    expect(
      screen.queryByRole("button", {
        name: /Reset|重置默认配置|恢复跟随全局|恢复默认/i,
      })
    ).not.toBeInTheDocument()

    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))
    expect(
      screen.getByRole("switch", {
        name: /Hyphenation|自动断词/i,
      })
    ).toBeChecked()

    await user.click(
      screen.getByRole("tab", { name: /^(Behavior|阅读模式与交互)$/i })
    )
    expect(
      screen.getByRole("switch", {
        name: /Tap Edges to Turn Page|轻点左右边缘翻页/i,
      })
    ).not.toBeChecked()
    expect(
      screen.getByRole("switch", {
        name: /Show Page Number|显示页码/i,
      })
    ).toBeChecked()

    await user.click(
      screen.getByRole("tab", { name: /^(Font|字体)$/i })
    )
    const fontSizeSlider = screen.getByRole("slider", {
      name: /Font Size|字号/i,
    }) as HTMLInputElement
    fireEvent.change(fontSizeSlider, { target: { value: "20" } })
    expect(fontSizeSlider.value).toBe("20")

    // Switch to Current Book via "..." menu -> initially zero overrides, reset item is disabled
    await selectScopeFromMenu(user, "book")
    expect(screen.getByTestId("settings-scope-indicator")).toHaveTextContent(
      /Current Book|仅当前书籍/i
    )
    await openOverflowMenu(user)
    const disabledBookReset = await screen.findByRole("menuitem", {
      name: /Reset to Global|恢复跟随全局/i,
    })
    expect(disabledBookReset).toHaveAttribute("aria-disabled", "true")
    expect(disabledBookReset).toHaveAttribute("data-disabled")
    expect(screen.getAllByRole("menuitem")).toHaveLength(1)
    expect(screen.getAllByRole("menuitemradio")).toHaveLength(2)
    await user.keyboard("{Escape}")

    // Override fontSizePx (Font tab), then overridePublisherStyles & paragraphIndentEm (Layout tab)
    fireEvent.change(fontSizeSlider, { target: { value: "28" } })
    expect(fontSizeSlider.value).toBe("28")
    expect(
      screen.getByTestId("section-override-dot-typography")
    ).toBeInTheDocument()
    expect(
      screen.queryByTestId("section-override-dot-layout")
    ).not.toBeInTheDocument()

    // Per-field reset buttons are absent even when fields are overridden
    expect(
      screen.queryByRole("button", {
        name: /Reset|重置默认配置|恢复跟随全局|恢复默认/i,
      })
    ).not.toBeInTheDocument()

    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))
    const overrideSwitch = screen.getByRole("switch", {
      name: /Override Publisher Styles|覆盖书籍内置样式/i,
    })
    await user.click(overrideSwitch)
    expect(
      screen.getByTestId("override-dot-typography-overridePublisherStyles")
    ).toBeInTheDocument()
    expect(
      screen.getByTestId("section-override-dot-layout")
    ).toBeInTheDocument()

    const indentSlider = screen.getByRole("slider", {
      name: /Paragraph Indent|首行缩进/i,
    }) as HTMLInputElement
    fireEvent.change(indentSlider, { target: { value: "2" } })
    expect(indentSlider.value).toBe("2")
    expect(
      screen.getByTestId("section-override-dot-layout")
    ).toBeInTheDocument()
    await flushPendingReaderSettingsWrites()

    // Switch back to Global Defaults via "..." -> Font tab still displays 20, NOT book override 28
    await selectScopeFromMenu(user, "global")
    await user.click(
      screen.getByRole("tab", { name: /^(Font|字体)$/i })
    )
    expect(
      (
        screen.getByRole("slider", {
          name: /Font Size|字号/i,
        }) as HTMLInputElement
      ).value
    ).toBe("20")

    await user.click(
      screen.getByRole("tab", { name: /^(Behavior|阅读模式与交互)$/i })
    )
    const seamlessSwitch = screen.getByRole("switch", {
      name: /Seamless Chapter Scroll|无缝连续滚动/i,
    })
    expect(seamlessSwitch).not.toBeChecked()
    expect(seamlessSwitch).toBeDisabled()

    // Switch to Scrolled flow -> paginated-only controls disabled, seamless scroll enabled
    await user.click(screen.getByRole("button", { name: /Scrolled|滚动/i }))
    expect(
      screen.getByRole("switch", { name: /Page Turn Animation|翻页动画/i })
    ).toBeDisabled()
    expect(seamlessSwitch).not.toBeDisabled()

    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))
    expect(
      screen.getByRole("button", { name: /2 Columns|双栏/i })
    ).toBeDisabled()

    // Reset Global Defaults via the top-right "..." overflow menu while preserving per-book overrides
    await openOverflowMenu(user)
    expect(await screen.findAllByRole("menuitem")).toHaveLength(1)
    await user.click(
      screen.getByRole("menuitem", { name: /Reset to Defaults|重置默认配置/i })
    )
    await waitFor(() => {
      expect(updateGlobalSpy).toHaveBeenLastCalledWith(
        getDefaultReaderProfile(false)
      )
    })

    await user.click(
      screen.getByRole("tab", { name: /^(Font|字体)$/i })
    )
    expect(
      (
        screen.getByRole("slider", {
          name: /Font Size|字号/i,
        }) as HTMLInputElement
      ).value
    ).toBe("18")

    await selectScopeFromMenu(user, "book")
    expect(
      (
        screen.getByRole("slider", {
          name: /Font Size|字号/i,
        }) as HTMLInputElement
      ).value
    ).toBe("28")

    await openOverflowMenu(user)
    const enabledBookReset = await screen.findByRole("menuitem", {
      name: /Reset to Global|恢复跟随全局/i,
    })
    expect(enabledBookReset).not.toHaveAttribute("aria-disabled", "true")
    await user.click(enabledBookReset)
    expect(resetOverrideSpy).toHaveBeenCalledWith("book-hash-iso")
    expect(
      screen.queryByTestId("settings-scope-indicator")
    ).not.toBeInTheDocument()
    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))
    expect(
      screen.queryByTestId("override-dot-typography-overridePublisherStyles")
    ).not.toBeInTheDocument()

    // Mobile panel resets using mobile platform defaults via the "..." overflow menu
    rerender(
      <ReaderSettingsPanel
        bookHash="book-hash-iso"
        capabilities={REFLOW_CAPS}
        isMobile={true}
      />
    )
    await openOverflowMenu(user)
    await user.click(
      await screen.findByRole("menuitem", {
        name: /Reset to Defaults|重置默认配置/i,
      })
    )
    await waitFor(() => {
      expect(updateGlobalSpy).toHaveBeenLastCalledWith(
        getDefaultReaderProfile(true)
      )
    })
  })

  it("disables reflow typography, flow, and column controls across tabs under fixed-layout capabilities and propagates dark CSS vars", async () => {
    const user = userEvent.setup()
    setReaderBridgeForTest(createMockReaderBridge())
    await ensureReaderSettingsLoaded()

    const { rerender } = render(
      <ReaderSettingsPanel
        bookHash="fxl-book-hash"
        capabilities={FIXED_LAYOUT_CAPS}
      />
    )

    expect(
      screen.getByText(/Fixed-layout books|固定版式书籍/i)
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Publisher Default|书籍默认/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("slider", { name: /Font Size|字号/i })
    ).toBeDisabled()

    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))
    expect(
      screen.getByText(/Fixed-layout books|固定版式书籍/i)
    ).toBeInTheDocument()
    expect(
      screen.getByRole("slider", { name: /Paragraph Spacing|段间距/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("slider", { name: /Line Height|行高/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("slider", { name: /Horizontal Margin|左右页边距/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("button", { name: /2 Columns|双栏/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("slider", { name: /Column Gap|双栏间距/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("switch", { name: /Hyphenation|自动断词/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("switch", {
        name: /Override Publisher Styles|覆盖书籍内置样式/i,
      })
    ).toBeDisabled()

    await user.click(screen.getByRole("tab", { name: /^(Theme|阅读主题)$/i }))
    expect(
      screen.queryByText(/Fixed-layout books|固定版式书籍/i)
    ).not.toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Paper Light|纯净纸白/i })
    ).not.toBeDisabled()

    await user.click(
      screen.getByRole("tab", { name: /^(Behavior|阅读模式与交互)$/i })
    )
    expect(
      screen.getByText(/Fixed-layout books|固定版式书籍/i)
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: /Scrolled|滚动/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("switch", { name: /Page Turn Animation|翻页动画/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("switch", {
        name: /Seamless Chapter Scroll|无缝连续滚动/i,
      })
    ).toBeDisabled()

    rerender(
      <ReaderSettingsPanel
        bookHash="independent-chrome-hash"
        capabilities={REFLOW_CAPS}
      />
    )

    await openOverflowMenu(user)
    await screen.findByRole("menuitem", {
      name: /Reset to Defaults|重置默认配置/i,
    })
    const menuContent = document.querySelector<HTMLElement>(
      '[data-slot="dropdown-menu-content"]'
    )
    expect(menuContent).not.toBeNull()
    expect(menuContent).not.toHaveAttribute("data-dark-surface", "true")
    expect(menuContent?.style.getPropertyValue("--popover")).toBe("")
    await user.keyboard("{Escape}")

    await user.click(
      screen.getByRole("tab", { name: /^(Font|字体)$/i })
    )
    fireEvent.click(
      screen.getByRole("button", { name: /Publisher Default|书籍默认/i })
    )
    const dialog = screen.getByRole("dialog")
    expect(dialog).not.toHaveAttribute("data-dark-surface", "true")
    expect(dialog.style.getPropertyValue("--popover")).toBe("")
  })

  it("keeps parent Sheet open when interacting with scope radio items and overflow reset inside mobile sheet host, and wires onClose button", async () => {
    const user = userEvent.setup()
    const bridge = createMockReaderBridge()
    const updateGlobalSpy = vi.spyOn(bridge, "readerUpdateGlobalSettings")
    setReaderBridgeForTest(bridge)
    await ensureReaderSettingsLoaded()

    const onOpenChange = vi.fn()
    const onClose = vi.fn()
    render(
      <Sheet open={true} onOpenChange={onOpenChange}>
        <SheetContent side="bottom" showCloseButton={false}>
          <ReaderSettingsPanel
            bookHash="sheet-book-hash"
            capabilities={REFLOW_CAPS}
            isMobile={true}
            onClose={onClose}
            renderTitle={(title) => <SheetTitle>{title}</SheetTitle>}
          />
        </SheetContent>
      </Sheet>
    )

    expect(screen.getByRole("dialog")).toBeInTheDocument()

    await selectScopeFromMenu(user, "book")
    expect(onOpenChange).not.toHaveBeenCalledWith(false, expect.anything())
    expect(screen.getByRole("dialog")).toBeInTheDocument()
    expect(screen.getByTestId("settings-scope-indicator")).toHaveTextContent(
      /Current Book|仅当前书籍/i
    )

    await selectScopeFromMenu(user, "global")
    expect(onOpenChange).not.toHaveBeenCalledWith(false, expect.anything())
    expect(screen.getByRole("dialog")).toBeInTheDocument()

    await openOverflowMenu(user)
    const resetItem = await screen.findByRole("menuitem", {
      name: /Reset to Defaults|重置默认配置/i,
    })
    await user.click(resetItem)

    expect(updateGlobalSpy).toHaveBeenCalledWith(getDefaultReaderProfile(true))
    expect(onOpenChange).not.toHaveBeenCalledWith(false, expect.anything())
    expect(screen.getByRole("dialog")).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: /Close|关闭/i }))
    expect(onClose).toHaveBeenCalledTimes(1)
  })

  it("omits the paragraph indent default toggle button and maps slider 0 back to auto", async () => {
    const user = userEvent.setup()
    const bridge = createMockReaderBridge()
    const updateGlobalSpy = vi.spyOn(bridge, "readerUpdateGlobalSettings")
    setReaderBridgeForTest(bridge)
    await ensureReaderSettingsLoaded()

    render(
      <ReaderSettingsPanel
        bookHash="indent-book-hash"
        capabilities={REFLOW_CAPS}
        isMobile={false}
      />
    )

    await user.click(screen.getByRole("tab", { name: /^(Layout|排版与布局)$/i }))

    const indentSlider = screen.getByRole("slider", {
      name: /Paragraph Indent|首行缩进/i,
    }) as HTMLInputElement
    const indentField = indentSlider.closest(".flex.flex-col")!
    expect(indentField.querySelector("button")).toBeNull()
    expect(indentSlider.value).toBe("0")
    expect(indentField.textContent).toMatch(/Auto|默认/)

    fireEvent.change(indentSlider, { target: { value: "2" } })
    expect(indentSlider.value).toBe("2")
    expect(indentField.textContent).toContain("2.0em")
    await flushPendingReaderSettingsWrites()
    expect(updateGlobalSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        layout: expect.objectContaining({ paragraphIndentEm: 2 }),
      })
    )

    fireEvent.change(indentSlider, { target: { value: "0" } })
    expect(indentSlider.value).toBe("0")
    expect(indentField.textContent).toMatch(/Auto|默认/)
    await flushPendingReaderSettingsWrites()
    expect(updateGlobalSpy).toHaveBeenLastCalledWith(
      expect.objectContaining({
        layout: expect.objectContaining({ paragraphIndentEm: "auto" }),
      })
    )
  })

  it("virtualizes large system font lists in FontPickerModal, resets scrollTop on search, supports custom font actions, and hides system section when unsupported", () => {
    const systemFonts = Array.from({ length: 200 }, (_, i) => ({
      family: `SysFont-${String(i).padStart(3, "0")}`,
    }))
    const customFonts = [
      {
        fontId: "a".repeat(64),
        familyName: "My Imported Serif",
        fileName: "my-serif.ttf",
        format: "ttf" as const,
        sizeBytes: 4096,
      },
    ]
    const onSelect = vi.fn()
    const onOpenChange = vi.fn()
    const onImportCustomFont = vi.fn()
    const onDeleteCustomFont = vi.fn()

    const { rerender } = render(
      <FontPickerModal
        open={true}
        onOpenChange={onOpenChange}
        value={{ kind: "publisher" }}
        customFonts={customFonts}
        systemFonts={systemFonts}
        canEnumerateSystemFonts={true}
        onSelect={onSelect}
        onImportCustomFont={onImportCustomFont}
        onDeleteCustomFont={onDeleteCustomFont}
      />
    )

    expect(screen.getByText("SysFont-000")).toBeInTheDocument()
    expect(screen.queryByText("SysFont-199")).not.toBeInTheDocument()

    const fontOverlay = document.querySelector<HTMLElement>(
      '[data-slot="dialog-overlay"]'
    )
    expect(fontOverlay?.className).toContain("bg-transparent")
    expect(fontOverlay?.className).not.toContain("backdrop-blur")

    const scrollContainer = screen.getByText("SysFont-000").closest(".overflow-y-auto")!
    scrollContainer.scrollTop = 6400
    fireEvent.scroll(scrollContainer)
    expect(screen.getByText("SysFont-199")).toBeInTheDocument()

    const searchInput = screen.getByRole("textbox", {
      name: /Search fonts|搜索字体/i,
    })
    fireEvent.change(searchInput, { target: { value: "SysFont-142" } })
    expect(scrollContainer.scrollTop).toBe(0)
    expect(screen.getByText("SysFont-142")).toBeInTheDocument()
    expect(screen.queryByText("SysFont-000")).not.toBeInTheDocument()

    fireEvent.click(screen.getByText("SysFont-142"))
    expect(onSelect).toHaveBeenCalledWith({
      kind: "system",
      family: "SysFont-142",
    })
    expect(onOpenChange).toHaveBeenCalledWith(false)

    fireEvent.click(
      screen.getByRole("button", { name: /Import Font|导入字体/i })
    )
    expect(onImportCustomFont).toHaveBeenCalledTimes(1)
    fireEvent.click(
      screen.getByRole("button", { name: /Delete font My Imported Serif|删除字体 My Imported Serif/i })
    )
    expect(onDeleteCustomFont).toHaveBeenCalledWith("a".repeat(64))

    rerender(
      <FontPickerModal
        open={true}
        onOpenChange={onOpenChange}
        value={{ kind: "publisher" }}
        customFonts={customFonts}
        systemFonts={systemFonts}
        canEnumerateSystemFonts={false}
        onSelect={onSelect}
        onImportCustomFont={onImportCustomFont}
        onDeleteCustomFont={onDeleteCustomFont}
      />
    )
    expect(
      screen.queryByRole("textbox", { name: /Search fonts|搜索字体/i })
    ).not.toBeInTheDocument()
  })
})
