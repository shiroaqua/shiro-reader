import { useState } from "react"
import { fireEvent, render, screen } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { ProgressScrubber } from "@shiro/ui-shared/features/reader/components/progress-scrubber"
import type { NavigationLocator } from "@shiro/ui-shared/features/reader/contracts/engine"
import {
  InWindowTabStore,
  MAX_NAVIGATION_HISTORY,
} from "@shiro/ui-shared/features/reader/workspace/tab-session-store"
import { makeBook } from "../../../support/builders"

describe("ProgressScrubber and InWindowTabStore history", () => {
  it("caps InWindowTabStore history at MAX_NAVIGATION_HISTORY and pops in LIFO order", () => {
    const store = new InWindowTabStore()
    const { tab } = store.openOrActivate(
      makeBook({
        id: "book-hist",
        title: "History Book",
        file_hash: "hash-hist",
        book_type: "EPUB",
        created_at: "2026-01-01T00:00:00Z",
        updated_at: "2026-01-01T00:00:00Z",
      })
    )
    const tabId = tab!.tabId

    for (let i = 0; i < 20; i++) {
      store.pushHistory(tabId, {
        locator: {
          kind: "epub",
          spine_index: i,
          href: `ch${i}.xhtml`,
          target: { kind: "start" },
        },
        fraction: i / 20,
      })
    }

    const history = store.getSnapshot().tabs[0]!.history
    expect(history).toHaveLength(MAX_NAVIGATION_HISTORY)
    expect(store.popHistory(tabId)?.fraction).toBeCloseTo(19 / 20)
    expect(store.getSnapshot().tabs[0]!.history).toHaveLength(
      MAX_NAVIGATION_HISTORY - 1
    )
  })

  it("previews slider changes while dragging, commits only on release, and restores exact locator via Back pill", () => {
    const store = new InWindowTabStore()
    const { tab } = store.openOrActivate(
      makeBook({
        id: "book-1",
        title: "Book 1",
        file_hash: "hash-1",
        book_type: "EPUB",
        created_at: "2026-01-01T00:00:00Z",
        updated_at: "2026-01-01T00:00:00Z",
      })
    )
    const tabId = tab!.tabId

    const initialLocator: NavigationLocator = {
      kind: "epub",
      spine_index: 0,
      href: "ch0.xhtml",
      target: {
        kind: "cfi",
        cfi: "epubcfi(/6/2!/4/2)",
      },
    }

    const goToFractionSpy = vi.fn()
    const goToLocatorSpy = vi.fn()

    function Harness() {
      const [fraction, setFraction] = useState(0.14)
      const [historyCount, setHistoryCount] = useState(0)
      const [backFraction, setBackFraction] = useState<number | null>(null)

      return (
        <ProgressScrubber
          fraction={fraction}
          pageStats={{ current: 3, total: 18 }}
          activeChapterTitle="Chapter 1"
          canGoBack={historyCount > 0}
          backFraction={backFraction}
          onCommitFraction={(nextFraction) => {
            store.pushHistory(tabId, {
              locator: initialLocator,
              fraction,
            })
            setHistoryCount(store.getSnapshot().tabs[0]!.history.length)
            setBackFraction(fraction)
            setFraction(nextFraction)
            goToFractionSpy(nextFraction)
          }}
          onGoBack={() => {
            const prev = store.popHistory(tabId)
            setHistoryCount(store.getSnapshot().tabs[0]!.history.length)
            if (prev) {
              setFraction(prev.fraction)
              goToLocatorSpy(prev.locator)
            }
          }}
        />
      )
    }

    render(<Harness />)

    expect(screen.queryByTestId("reader-history-back-pill")).not.toBeInTheDocument()
    expect(screen.getByTestId("reader-page-stats")).toHaveTextContent(/3\/18/)
    expect(screen.getByTestId("reader-progress-percent")).toHaveTextContent("14.0%")

    const slider = screen.getByRole("slider")
    // Dragging updates preview text without committing
    fireEvent.change(slider, { target: { value: "625" } })
    expect(screen.getByTestId("reader-progress-percent")).toHaveTextContent("62.5%")
    expect(goToFractionSpy).not.toHaveBeenCalled()

    // Releasing commits once, pushes history, and displays Back pill
    fireEvent.pointerUp(slider)
    expect(goToFractionSpy).toHaveBeenCalledTimes(1)
    expect(goToFractionSpy).toHaveBeenCalledWith(0.625)

    const backPill = screen.getByTestId("reader-history-back-pill")
    expect(backPill).toBeInTheDocument()

    // Clicking Back restores original NavigationLocator and hides pill
    fireEvent.click(backPill)
    expect(goToLocatorSpy).toHaveBeenCalledWith(initialLocator)
    expect(screen.queryByTestId("reader-history-back-pill")).not.toBeInTheDocument()
    expect(screen.getByTestId("reader-progress-percent")).toHaveTextContent("14.0%")
  })
})
