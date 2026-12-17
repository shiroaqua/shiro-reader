import { act, renderHook, screen, waitFor } from "@testing-library/react"
import { describe, expect, it } from "vitest"
import type {
  BootstrapStateDto_Serialize as BootstrapState,
  StartupPhase,
} from "@shiro/ui-shared/api/bindings"
import {
  useAppRuntime,
  useOptionalAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { applyImportSnapshot } from "@shiro/ui-shared/features/books/book-import-store"
import { getErrorNotifications } from "@shiro/ui-shared/lib/error-notifications"
import { getRegionSnapshot, subscribeRegion } from "@shiro/ui-shared/region"
import {
  makeBook,
  makeConflictInboxItem,
  makeImportSnapshot,
  makeImportTask,
  makeRustErrorEvent,
  makeStartupDiagnostic,
  makeSyncStatus,
  readyLocalState,
  startupFailedState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { extractInvokeCommandId, tauriTestHost } from "../support/mock-tauri"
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

  describe("workspace binding, sync status broadcasts, and workspace switching", () => {
    it("exposes UnboundLocal defaults and BoundRemote bootstrap state with live sync and conflict inbox broadcasts", async () => {
      function SyncProbe() {
        const runtime = useAppRuntime()
        return (
          <div>
            <span data-testid="workspace-mode">
              {runtime.workspaceBinding.mode}
            </span>
            <span data-testid="workspace-server">
              {runtime.workspaceBinding.mode === "bound_remote"
                ? runtime.workspaceBinding.server_url
                : "local"}
            </span>
            <span data-testid="sync-state">
              {runtime.syncStatus.connection.state}
            </span>
            <span data-testid="conflict-count">
              {String(runtime.conflictInboxCount)}
            </span>
          </div>
        )
      }

      const localRender = renderWithProviders(<SyncProbe />, {
        withRuntime: true,
      })
      await waitFor(() => {
        expect(screen.getByTestId("workspace-mode")).toHaveTextContent(
          "unbound_local"
        )
      })
      expect(screen.getByTestId("workspace-server")).toHaveTextContent("local")
      expect(screen.getByTestId("sync-state")).toHaveTextContent(
        "offline_local_only"
      )
      expect(screen.getByTestId("conflict-count")).toHaveTextContent("0")
      localRender.unmount()

      renderWithProviders(<SyncProbe />, {
        withRuntime: true,
        workspaceBinding: {
          mode: "bound_remote",
          server_id: "srv-1",
          user_id: "usr-1",
          server_url: "https://sync.shiro.test",
        },
        syncStatus: makeSyncStatus({
          connection: {
            state: "online_full_duplex",
            active_reading: false,
            clock_drift_paused: false,
          },
        }),
        conflictInboxCount: 2,
      })

      await waitFor(() => {
        expect(screen.getByTestId("workspace-mode")).toHaveTextContent(
          "bound_remote"
        )
      })
      expect(screen.getByTestId("workspace-server")).toHaveTextContent(
        "https://sync.shiro.test"
      )
      expect(screen.getByTestId("sync-state")).toHaveTextContent(
        "online_full_duplex"
      )
      expect(screen.getByTestId("conflict-count")).toHaveTextContent("2")

      act(() => {
        tauriTestHost.emitClientNotification({
          event: "sync_status_updated",
          payload: {
            connection: { state: "catching_up", target_seq: 42 },
          },
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("sync-state")).toHaveTextContent(
          "catching_up"
        )
      })

      act(() => {
        tauriTestHost.emitClientNotification({
          event: "sync_status_updated",
          payload: { connection: { state: "offline_local_only" } },
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("sync-state")).toHaveTextContent(
          "offline_local_only"
        )
      })

      act(() => {
        tauriTestHost.emitSyncState({
          connection: { state: "local_rebasing", target_seq: 55 },
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("sync-state")).toHaveTextContent(
          "local_rebasing"
        )
      })

      act(() => {
        tauriTestHost.emitClientNotification({
          event: "conflict_inbox_updated",
          payload: [makeConflictInboxItem()],
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("conflict-count")).toHaveTextContent("1")
      })

      act(() => {
        tauriTestHost.emitClientNotification({
          event: "conflict_inbox_updated",
          payload: [],
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("conflict-count")).toHaveTextContent("0")
      })
    })

    it("proxies discoverServer, loginAndBind, automatic network-online wakeup, switchWorkspace, and logoutToLocal with commandId and resets RegionStore on workspace switch", async () => {
      const localLib = new FakeLibrary().seedBooks([
        makeBook({ id: "local-1", title: "Local Workspace Book" }),
      ])
      localLib.setServerDiscovery("https://remote.shiro.test", {
        serverUrl: "https://remote.shiro.test",
        systemInfo: { server_id: "srv-remote", protocol_version: 1 },
      })

      let discoveredServerId = ""
      function ActionProbe() {
        const runtime = useAppRuntime()
        return (
          <div>
            <span data-testid="mode">{runtime.workspaceBinding.mode}</span>
            <span data-testid="server-id">
              {runtime.workspaceBinding.mode === "bound_remote"
                ? runtime.workspaceBinding.server_id
                : "none"}
            </span>
            <span data-testid="sync">
              {runtime.syncStatus.connection.state}
            </span>
            <span data-testid="conflicts">
              {String(runtime.conflictInboxCount)}
            </span>
            <button
              type="button"
              onClick={() => {
                void runtime
                  .discoverServer("https://remote.shiro.test")
                  .then((info) => {
                    discoveredServerId = info.systemInfo.server_id
                  })
              }}
            >
              Discover
            </button>
            <button
              type="button"
              onClick={() => {
                void runtime.loginAndBind({
                  serverUrl: "https://remote.shiro.test",
                  username: "alice",
                  password: "secret",
                  upgradeLocalWorkspace: true,
                })
              }}
            >
              Login
            </button>
            <button
              type="button"
              onClick={() => {
                void runtime.switchWorkspace({
                  mode: "bound_remote",
                  server_id: "srv-second",
                  user_id: "usr-bob",
                  server_url: "https://second.shiro.test",
                })
              }}
            >
              Switch Remote
            </button>
            <button
              type="button"
              onClick={() => {
                void runtime.logoutToLocal()
              }}
            >
              Logout
            </button>
          </div>
        )
      }

      const { user } = renderWithProviders(<ActionProbe />, {
        withRuntime: true,
        library: localLib,
      })
      await waitFor(() => {
        expect(screen.getByTestId("mode")).toHaveTextContent("unbound_local")
      })

      const unsubscribe = subscribeRegion({ kind: "bookshelf" }, () => {})
      await waitFor(() => {
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
          "local-1"
        )
      })
      act(() => {
        tauriTestHost.emitClientNotification({
          event: "conflict_inbox_updated",
          payload: [makeConflictInboxItem()],
        })
      })
      await waitFor(() => {
        expect(screen.getByTestId("conflicts")).toHaveTextContent("1")
      })

      await user.click(screen.getByRole("button", { name: "Discover" }))
      await waitFor(() => {
        expect(discoveredServerId).toBe("srv-remote")
      })

      const connectsBeforeLogin = tauriTestHost.invokeCalls(
        "library_session_connect"
      ).length
      await user.click(screen.getByRole("button", { name: "Login" }))
      await waitFor(() => {
        expect(screen.getByTestId("mode")).toHaveTextContent("bound_remote")
        expect(screen.getByTestId("server-id")).toHaveTextContent("srv-remote")
        expect(screen.getByTestId("sync")).toHaveTextContent(
          "online_full_duplex"
        )
        expect(screen.getByTestId("conflicts")).toHaveTextContent("0")
      })
      expect(
        extractInvokeCommandId(tauriTestHost.invokeCalls("sync_login")[0]?.args)
      ).toBeTruthy()
      expect(
        tauriTestHost.invokeCalls("library_session_connect").length
      ).toBeGreaterThan(connectsBeforeLogin)

      act(() => {
        window.dispatchEvent(new Event("online"))
      })
      await waitFor(() => {
        expect(
          tauriTestHost.invokeCalls("sync_notify_network_online")
        ).toHaveLength(1)
        expect(screen.getByTestId("sync")).toHaveTextContent(
          "online_full_duplex"
        )
      })

      const secondLib = new FakeLibrary().seedBooks([
        makeBook({ id: "remote-2", title: "Second Workspace Book" }),
      ])
      tauriTestHost.attachLibrary(secondLib)
      await user.click(screen.getByRole("button", { name: "Switch Remote" }))
      await waitFor(() => {
        expect(screen.getByTestId("server-id")).toHaveTextContent("srv-second")
        expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
          "remote-2"
        )
      })
      expect(
        extractInvokeCommandId(
          tauriTestHost.invokeCalls("sync_switch_workspace")[0]?.args
        )
      ).toBeTruthy()

      const connectsBeforeLogout = tauriTestHost.invokeCalls(
        "library_session_connect"
      ).length
      await user.click(screen.getByRole("button", { name: "Logout" }))
      await waitFor(() => {
        expect(screen.getByTestId("mode")).toHaveTextContent("unbound_local")
        expect(screen.getByTestId("sync")).toHaveTextContent(
          "offline_local_only"
        )
      })
      expect(
        extractInvokeCommandId(
          tauriTestHost.invokeCalls("sync_logout")[0]?.args
        )
      ).toBeTruthy()
      expect(
        tauriTestHost.invokeCalls("library_session_connect").length
      ).toBeGreaterThan(connectsBeforeLogout)

      const onlineCallsBeforeLocalEvent = tauriTestHost.invokeCalls(
        "sync_notify_network_online"
      ).length
      act(() => {
        window.dispatchEvent(new Event("online"))
      })
      expect(
        tauriTestHost.invokeCalls("sync_notify_network_online")
      ).toHaveLength(onlineCallsBeforeLocalEvent)

      unsubscribe()
    })

    it("resets RegionStore and notification state when live shiro://runtime-state switches workspace binding", async () => {
      const localLib = new FakeLibrary().seedBooks([
        makeBook({ id: "b-local", title: "Before Switch" }),
      ])
      renderDesktopApp({
        bootstrap: readyLocalState(),
        library: localLib,
      })

      expect(await screen.findByText("Before Switch")).toBeInTheDocument()

      const remoteLib = new FakeLibrary().seedBooks([
        makeBook({ id: "b-remote", title: "After Remote Switch" }),
      ])
      tauriTestHost.attachLibrary(remoteLib)
      act(() => {
        tauriTestHost.emitRuntimeState(
          readyLocalState({
            workspaceBinding: {
              mode: "bound_remote",
              server_id: "srv-live",
              user_id: "usr-live",
              server_url: "https://live.shiro.test",
            },
            syncStatus: makeSyncStatus({
              connection: {
                state: "online_full_duplex",
                active_reading: false,
                clock_drift_paused: false,
              },
            }),
          })
        )
      })

      expect(await screen.findByText("After Remote Switch")).toBeInTheDocument()
      expect(screen.queryByText("Before Switch")).not.toBeInTheDocument()
    })
  })
})
