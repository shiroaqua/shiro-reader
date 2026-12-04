import { act, renderHook, screen, waitFor } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import type {
  BootstrapState,
  StartupPhase,
} from "@shiro/ui-shared/api/tauri-bridge"
import {
  useAppRuntime,
  useOptionalAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { applyImportSnapshot } from "@shiro/ui-shared/features/books/book-import-store"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { getRegionSnapshot, subscribeRegion } from "@shiro/ui-shared/region"
import {
  makeBook,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  makeStartupDiagnostic,
  readyLocalState,
  startupFailedState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { tauriTestHost } from "../support/mock-tauri"
import {
  renderDesktopApp,
  renderMobileApp,
  renderWithProviders,
} from "../support/render"

describe("App runtime routing and event synchronization", () => {
  describe("desktop bootstrap startup phase routing", () => {
    it.each<[StartupPhase, () => BootstrapState, string]>([
      ["startup_failed", () => startupFailedState(), "Library Startup Failed"],
      ["ready", () => readyLocalState(), "Bookshelf"],
    ])("routes desktop phase %s to its matching screen", async (_phase, buildState, heading) => {
      const library = new FakeLibrary()
      renderDesktopApp({ bootstrap: buildState(), library })

      expect(
        await screen.findByRole("heading", { name: heading })
      ).toBeInTheDocument()
    })
  })

  describe("platform isolation between desktop and mobile packages", () => {
    it("renders desktop sidebar layout and skips Android back registration on desktop", async () => {
      tauriTestHost.setPlatform("linux")
      const library = new FakeLibrary().seedBooks([
        makeBook({ id: "d1", title: "Desktop Book" }),
      ])

      renderDesktopApp({ bootstrap: readyLocalState(), library })

      expect(await screen.findByText("Desktop Book")).toBeInTheDocument()
      expect(document.querySelector('[data-sidebar="sidebar"]')).not.toBeNull()
      expect(
        screen.queryByRole("navigation", { name: "Main navigation" })
      ).not.toBeInTheDocument()
      expect(tauriTestHost.backListenerCount()).toBe(0)
    })

    it.each<[StartupPhase, () => BootstrapState, string]>([
      ["startup_failed", () => startupFailedState(), "Library Startup Failed"],
      ["ready", () => readyLocalState(), "Bookshelf"],
    ])(
      "routes mobile phase %s to its mobile screen",
      async (_phase, buildState, heading) => {
        tauriTestHost.setPlatform("android")
        const library = new FakeLibrary()
        renderMobileApp({
          bootstrap: buildState(),
          library,
        })

        expect(
          await screen.findByRole("heading", { name: heading })
        ).toBeInTheDocument()
        expect(tauriTestHost.backListenerCount()).toBe(1)
        expect(tauriTestHost.dragDropListenerCount()).toBe(0)
      }
    )

    it("always renders mobile bottom navigation without desktop sidebar or drag-drop on Android and handles Back", async () => {
      tauriTestHost.setPlatform("android")
      const library = new FakeLibrary().seedBooks([
        makeBook({ id: "m1", title: "Mobile Book" }),
      ])

      const { user } = renderMobileApp({
        bootstrap: readyLocalState({
          canPickLibraryDir: false,
          canImportBooks: true,
        }),
        library,
      })

      expect(await screen.findByText("Mobile Book")).toBeInTheDocument()
      expect(
        screen.getByRole("navigation", { name: "Main navigation" })
      ).toBeInTheDocument()
      expect(document.querySelector('[data-sidebar="sidebar"]')).toBeNull()
      expect(tauriTestHost.dragDropListenerCount()).toBe(0)

      // Opening Search and pressing Android Back closes Search cleanly.
      await user.click(screen.getByRole("button", { name: "Search" }))
      expect(screen.getByRole("button", { name: "Back" })).toBeInTheDocument()
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(
        screen.queryByRole("button", { name: "Back" })
      ).not.toBeInTheDocument()

      // Navigating to Trash and pressing Android Back returns to Bookshelf without exiting.
      await user.click(screen.getByRole("button", { name: "Trash" }))
      expect(
        await screen.findByRole("heading", { name: "Trash" })
      ).toBeInTheDocument()
      act(() => {
        tauriTestHost.triggerAndroidBack()
      })
      expect(
        await screen.findByRole("heading", { name: "Bookshelf" })
      ).toBeInTheDocument()
      expect(tauriTestHost.exitCalls).toHaveLength(0)
    })
  })

  describe("buffered error replay and live runtime events", () => {
    it("replays buffered errors while suppressing duplicates matching the active startup diagnostic", async () => {
      const diag = makeStartupDiagnostic({ errorId: "diag-1" })
      renderDesktopApp({
        bootstrap: startupFailedState({
          startupError: diag,
          bufferedErrors: [
            makeRustErrorEvent({
              errorId: "diag-1",
              message: "Duplicate diagnostic should stay hidden",
            }),
            makeRustErrorEvent({
              errorId: "extra-1",
              message: "Secondary buffered warning",
            }),
          ],
        }),
      })

      expect(
        await screen.findByText("Secondary buffered warning")
      ).toBeInTheDocument()
      expect(
        screen.queryByText("Duplicate diagnostic should stay hidden")
      ).not.toBeInTheDocument()
    })

    it("resets RegionStore and active import state when runtime-state leaves ready or switches library root", async () => {
      const library1 = new FakeLibrary().seedBooks([
        makeBook({ id: "b1", title: "Local Book" }),
      ])

      renderDesktopApp({
        bootstrap: readyLocalState({ configuredLibraryRoot: "/lib/one" }),
        library: library1,
      })

      expect(await screen.findByText("Local Book")).toBeInTheDocument()
      expect(getRegionSnapshot({ kind: "bookshelf" })).toHaveLength(1)

      // Populate an active import snapshot so leaving ready must reset and hide the import panel.
      act(() => {
        applyImportSnapshot(
          makeImportSnapshot({
            revision: 2,
            visible: true,
            tasks: [
              makeImportTask({
                id: 1,
                fileName: "in-flight.epub",
                status: {
                  state: "active",
                  stage: "staging",
                  progressPercent: 40,
                  bytesProcessed: 400,
                  totalBytes: 1000,
                  speedBytesPerSec: 100,
                  etaSeconds: 6,
                },
              }),
            ],
          })
        )
      })
      expect(await screen.findByText("in-flight.epub")).toBeInTheDocument()

      // Leaving ready -> transitions to StartupErrorScreen and resets RegionStore + import panel
      act(() => {
        tauriTestHost.emitRuntimeState(
          startupFailedState({ configuredLibraryRoot: "/lib/one" })
        )
      })
      expect(
        await screen.findByRole("heading", { name: "Library Startup Failed" })
      ).toBeInTheDocument()
      expect(getRegionSnapshot({ kind: "bookshelf" })).toBeUndefined()
      expect(screen.queryByText("in-flight.epub")).not.toBeInTheDocument()

      // Returning to ready on a new library root reconnects RegionStore cleanly to the new library
      const library2 = new FakeLibrary().seedBooks([
        makeBook({ id: "b2", title: "Switched Library Book" }),
      ])
      tauriTestHost.attachLibrary(library2)
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        readyLocalState({ configuredLibraryRoot: "/lib/two" })
      )
      act(() => {
        tauriTestHost.emitRuntimeState(
          readyLocalState({ configuredLibraryRoot: "/lib/two" })
        )
      })
      expect(
        await screen.findByText("Switched Library Book")
      ).toBeInTheDocument()

      // Live runtime-state root switch while staying in ready also triggers resetRegionStore() & reconnect
      const library3 = new FakeLibrary().seedBooks([
        makeBook({ id: "b3", title: "Third Root Book" }),
      ])
      tauriTestHost.attachLibrary(library3)
      act(() => {
        tauriTestHost.emitRuntimeState(
          readyLocalState({ configuredLibraryRoot: "/lib/three" })
        )
      })
      expect(await screen.findByText("Third Root Book")).toBeInTheDocument()
      expect(screen.queryByText("Switched Library Book")).not.toBeInTheDocument()
    })

    it("surfaces live shiro://error events in ApiErrorAlerts", async () => {
      renderDesktopApp({
        bootstrap: readyLocalState(),
        library: new FakeLibrary(),
      })
      await screen.findByRole("heading", { name: "Bookshelf" })

      act(() => {
        tauriTestHost.emitRustError(
          makeRustErrorEvent({
            errorId: "live-err-1",
            message: "Disk write failed",
          })
        )
      })

      await waitFor(() => {
        expect(screen.getByText("Disk write failed")).toBeInTheDocument()
      })
    })

    it("updates document.title and documentElement.lang with in-app locale", async () => {
      renderDesktopApp({
        bootstrap: readyLocalState({ locale: "en" }),
        library: new FakeLibrary(),
      })

      await screen.findByRole("heading", { name: "Bookshelf" })
      expect(document.title).toBe("ShiroReader")
      expect(document.documentElement.lang).toBe("en")

      act(() => {
        tauriTestHost.emitRuntimeState(readyLocalState({ locale: "zh" }))
      })

      await waitFor(() => {
        expect(document.title).toBe("白读")
        expect(document.documentElement.lang).toBe("zh-CN")
      })
    })
  })

  describe("getBootstrapState failure fallback and retryStartup", () => {
    it("notifies unknown local error when getBootstrapState rejects, re-runs bootstrap on retryStartup when null, and invokes retry_startup IPC once bootstrapped", async () => {
      let failBoot = true
      tauriTestHost.onInvoke("get_bootstrap_state", () => {
        if (failBoot) {
          throw new Error("Bootstrap IPC failure")
        }
        return startupFailedState({
          startupError: makeStartupDiagnostic({ errorId: "boot-diag" }),
        })
      })
      tauriTestHost.onInvoke("retry_startup", () =>
        readyLocalState({ configuredLibraryRoot: "/recovered" })
      )

      function RuntimeProbe() {
        const runtime = useAppRuntime()
        return (
          <div>
            <span data-testid="loading">{String(runtime.isLoading)}</span>
            <span data-testid="phase">{runtime.bootstrap?.phase ?? "null"}</span>
            <button
              type="button"
              onClick={() => {
                void runtime.retryStartup()
              }}
            >
              Retry Runtime
            </button>
          </div>
        )
      }

      const { user } = renderWithProviders(<RuntimeProbe />, {
        withRuntime: true,
      })

      await waitFor(() => {
        expect(screen.getByTestId("loading")).toHaveTextContent("false")
      })
      expect(screen.getByTestId("phase")).toHaveTextContent("null")
      expect(getErrorNotifications()).toHaveLength(1)
      expect(getErrorNotifications()[0]!.translation).toEqual({
        source: "local",
        key: "local.common.error.unknown",
      })

      // While bootstrap is null, retryStartup re-attempts get_bootstrap_state instead of retry_startup
      failBoot = false
      await user.click(screen.getByRole("button", { name: "Retry Runtime" }))

      await waitFor(() => {
        expect(screen.getByTestId("phase")).toHaveTextContent("startup_failed")
      })
      expect(tauriTestHost.invokeCalls("get_bootstrap_state")).toHaveLength(2)
      expect(tauriTestHost.invokeCalls("retry_startup")).toHaveLength(0)

      // Subscribe a region on an initial FakeLibrary, then verify retryStartup resets and reconnects RegionStore
      const staleLib = new FakeLibrary().seedBooks([
        makeBook({ id: "stale", title: "Stale Book" }),
      ])
      tauriTestHost.attachLibrary(staleLib)
      tauriTestHost.onInvoke("retry_startup", () =>
        readyLocalState({ configuredLibraryRoot: "/recovered" })
      )
      const unsubscribe = subscribeRegion({ kind: "bookshelf" }, () => {})
      await waitFor(() => {
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("stale")
      })

      const recoveredLib = new FakeLibrary().seedBooks([
        makeBook({ id: "fresh", title: "Recovered Book" }),
      ])
      tauriTestHost.attachLibrary(recoveredLib)
      tauriTestHost.onInvoke("retry_startup", () =>
        readyLocalState({ configuredLibraryRoot: "/recovered" })
      )

      await user.click(screen.getByRole("button", { name: "Retry Runtime" }))

      await waitFor(() => {
        expect(screen.getByTestId("phase")).toHaveTextContent("ready")
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("fresh")
      })
      unsubscribe()
      expect(tauriTestHost.invokeCalls("retry_startup")).toHaveLength(1)
    })

    it("resets RegionStore once when retry_startup emits runtime-state before resolving and skips reset on pendingRestart updateSettings", async () => {
      const staleLib = new FakeLibrary().seedBooks([
        makeBook({ id: "stale", title: "Stale Book" }),
      ])
      tauriTestHost.attachLibrary(staleLib)
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        startupFailedState({
          configuredLibraryRoot: "/broken",
          startupError: makeStartupDiagnostic({ errorId: "err-broken" }),
        })
      )

      const recoveredLib = new FakeLibrary().seedBooks([
        makeBook({ id: "recovered", title: "Recovered Book" }),
      ])
      const recoveredState = readyLocalState({
        configuredLibraryRoot: "/recovered",
        canPickLibraryDir: true,
      })
      tauriTestHost.onInvoke("retry_startup", () => {
        tauriTestHost.attachLibrary(recoveredLib)
        tauriTestHost.emitRuntimeState(recoveredState)
        return recoveredState
      })

      const pendingRestartState = readyLocalState({
        configuredLibraryRoot: "/next-after-restart",
        canPickLibraryDir: true,
        pendingRestart: true,
      })
      tauriTestHost.onInvoke("update_settings", () => {
        tauriTestHost.emitRuntimeState(pendingRestartState)
        return pendingRestartState
      })

      function Probe() {
        const runtime = useAppRuntime()
        return (
          <div>
            <span data-testid="phase">
              {runtime.bootstrap?.phase ?? "null"}
            </span>
            <span data-testid="pending-restart">
              {String(runtime.bootstrap?.pendingRestart ?? false)}
            </span>
            <button
              type="button"
              onClick={() => {
                void runtime.retryStartup()
              }}
            >
              Retry Runtime
            </button>
            <button
              type="button"
              onClick={() => {
                void runtime.updateSettings({
                  locale: null,
                  localLibraryRoot: "/next-after-restart",
                })
              }}
            >
              Update Pending Root
            </button>
          </div>
        )
      }

      const { user } = renderWithProviders(<Probe />, { withRuntime: true })
      await waitFor(() => {
        expect(screen.getByTestId("phase")).toHaveTextContent("startup_failed")
      })

      const unsubscribe = subscribeRegion({ kind: "bookshelf" }, () => {})
      await waitFor(() => {
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("stale")
      })

      tauriTestHost.clearInvokeCalls()
      await user.click(screen.getByRole("button", { name: "Retry Runtime" }))

      await waitFor(() => {
        expect(screen.getByTestId("phase")).toHaveTextContent("ready")
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
          "recovered"
        )
      })
      expect(
        tauriTestHost.invokeCalls("library_session_connect")
      ).toHaveLength(1)

      await user.click(
        screen.getByRole("button", { name: "Update Pending Root" })
      )
      await waitFor(() => {
        expect(screen.getByTestId("pending-restart")).toHaveTextContent("true")
      })
      expect(
        tauriTestHost.invokeCalls("library_session_connect")
      ).toHaveLength(1)
      expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
        "recovered"
      )

      unsubscribe()
    })

    it("throws from useAppRuntime outside provider while useOptionalAppRuntime returns null", () => {
      expect(() => renderHook(() => useAppRuntime())).toThrow(
        "useAppRuntime must be used within AppRuntimeProvider"
      )
      const { result } = renderHook(() => useOptionalAppRuntime())
      expect(result.current).toBeNull()
    })
  })
})
