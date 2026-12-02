import { fireEvent, render, screen } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { setReaderBridgeForTest } from "@shiro/ui-shared/api/reader-bridge"
import { createMockReaderBridge } from "../../../support/fake-reader"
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

describe("ReaderSettingsPanel", () => {
  it("isolates Global Defaults vs Current Book scope, supports per-field & book/global resets, and disables paginated-only controls in scrolled flow", async () => {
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

    expect(
      screen.getByRole("checkbox", {
        name: /Tap Edges to Turn Page|轻点左右边缘翻页/i,
      })
    ).not.toBeChecked()
    expect(
      screen.getByRole("checkbox", {
        name: /Show Page Number|显示页码/i,
      })
    ).toBeChecked()

    const fontSizeSlider = screen.getByRole("slider", {
      name: /Font Size|字号/i,
    }) as HTMLInputElement
    fireEvent.change(fontSizeSlider, { target: { value: "20" } })
    expect(fontSizeSlider.value).toBe("20")

    // Switch to Current Book -> override fontSizePx, overridePublisherStyles checkbox, and paragraphIndentEm
    fireEvent.click(screen.getByRole("tab", { name: /Current Book|仅当前书籍/i }))
    fireEvent.change(fontSizeSlider, { target: { value: "28" } })
    expect(fontSizeSlider.value).toBe("28")

    const overrideCheckbox = screen.getByRole("checkbox", {
      name: /Override Publisher Styles|覆盖书籍内置样式/i,
    })
    fireEvent.click(overrideCheckbox)
    expect(
      screen.getByTestId("override-dot-typography-overridePublisherStyles")
    ).toBeInTheDocument()

    // Per-field reset on checkbox removes its override dot
    fireEvent.click(
      screen.getByRole("button", {
        name: /Reset.*Override Publisher Styles|恢复默认.*覆盖书籍内置样式/i,
      })
    )
    expect(
      screen.queryByTestId("override-dot-typography-overridePublisherStyles")
    ).not.toBeInTheDocument()

    const indentSlider = screen.getByRole("slider", {
      name: /Paragraph Indent|首行缩进/i,
    }) as HTMLInputElement
    fireEvent.change(indentSlider, { target: { value: "2" } })
    expect(indentSlider.value).toBe("2")
    await flushPendingReaderSettingsWrites()

    // Switch back to Global Defaults -> still displays 20, NOT book override 28
    fireEvent.click(screen.getByRole("tab", { name: /Global Defaults|全局默认/i }))
    expect(fontSizeSlider.value).toBe("20")

    const seamlessCheckbox = screen.getByRole("checkbox", {
      name: /Seamless Chapter Scroll|无缝连续滚动/i,
    })
    expect(seamlessCheckbox).not.toBeChecked()
    expect(seamlessCheckbox).toBeDisabled()

    // Switch to Scrolled flow -> paginated-only controls disabled, seamless scroll enabled
    fireEvent.click(screen.getByRole("button", { name: /Scrolled|滚动/i }))
    expect(
      screen.getByRole("button", { name: /2 Columns|双栏/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("checkbox", { name: /Page Turn Animation|翻页动画/i })
    ).toBeDisabled()
    expect(seamlessCheckbox).not.toBeDisabled()

    // Reset Global Defaults restores platform defaults while preserving per-book overrides
    fireEvent.click(
      screen.getByRole("button", { name: /Reset to Defaults|重置默认配置/i })
    )
    await vi.waitFor(() => {
      expect(updateGlobalSpy).toHaveBeenLastCalledWith(
        getDefaultReaderProfile(false)
      )
    })
    expect(fontSizeSlider.value).toBe("18")

    fireEvent.click(screen.getByRole("tab", { name: /Current Book|仅当前书籍/i }))
    expect(fontSizeSlider.value).toBe("28")
    fireEvent.click(
      screen.getByRole("button", { name: /Reset to Global|恢复跟随全局/i })
    )
    expect(resetOverrideSpy).toHaveBeenCalledWith("book-hash-iso")

    // Mobile panel resets using mobile platform defaults
    rerender(
      <ReaderSettingsPanel
        bookHash="book-hash-iso"
        capabilities={REFLOW_CAPS}
        isMobile={true}
      />
    )
    fireEvent.click(screen.getByRole("tab", { name: /Global Defaults|全局默认/i }))
    fireEvent.click(
      screen.getByRole("button", { name: /Reset to Defaults|重置默认配置/i })
    )
    await vi.waitFor(() => {
      expect(updateGlobalSpy).toHaveBeenLastCalledWith(
        getDefaultReaderProfile(true)
      )
    })
  })

  it("disables reflow typography, flow, and column controls under fixed-layout capabilities and propagates dark CSS vars to FontPickerModal", async () => {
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
      screen.getByRole("slider", { name: /Font Size|字号/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("slider", { name: /Line Height|行高/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("button", { name: /Scrolled|滚动/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("button", { name: /2 Columns|双栏/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("checkbox", { name: /Page Turn Animation|翻页动画/i })
    ).toBeDisabled()
    expect(
      screen.getByRole("checkbox", {
        name: /Seamless Chapter Scroll|无缝连续滚动/i,
      })
    ).toBeDisabled()

    rerender(
      <ReaderSettingsPanel
        bookHash="dark-surface-hash"
        capabilities={REFLOW_CAPS}
        surfaceCssVars={{
          "--background": "#0b0c0e",
          "--popover": "#0b0c0e",
          "--foreground": "#c9ccd4",
        }}
        isDarkSurface={true}
      />
    )

    fireEvent.click(
      screen.getByRole("button", { name: /Publisher Default|书籍默认/i })
    )
    const dialog = screen.getByRole("dialog")
    expect(dialog).toHaveAttribute("data-dark-surface", "true")
    expect(dialog.style.getPropertyValue("--popover")).toBe("#0b0c0e")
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
