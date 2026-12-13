import { screen, waitFor, within } from "@testing-library/react"
import { describe, expect, it, vi } from "vitest"
import { SettingsDialog } from "@shiro/ui-shared/features/settings/settings-dialog"
import { getRegionSnapshot, subscribeRegion } from "@shiro/ui-shared/region"
import { DesktopStartupErrorScreen } from "@shiro/desktop-ui/screens/StartupError"
import { MobileStartupErrorScreen } from "@shiro/mobile-ui/screens/StartupError"
import {
  makeBook,
  makeConflictInboxItem,
  makeStartupDiagnostic,
  readyLocalState,
  startupFailedState,
} from "../support/builders"
import { FakeLibrary } from "../support/fake-library"
import { extractInvokeCommandId, tauriTestHost } from "../support/mock-tauri"
import { renderWithProviders } from "../support/render"

describe("StartupError screens and SettingsDialog", () => {
  describe("DesktopStartupErrorScreen", () => {
    it("displays diagnostics and repairs local directory, retries startup, or exits without offering settings reset", async () => {
      const diag = makeStartupDiagnostic({
        code: 3007,
        key: "client.local.database_corrupted",
        message: "Corrupted SQLite file",
        path: "/broken/library.db",
        detail: "header mismatch",
      })
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        startupFailedState({ startupError: diag, canPickLibraryDir: true })
      )
      tauriTestHost.onInvoke("pick_library_dir", () => "/repaired/library")
      tauriTestHost.onInvoke("repair_local_library_root", () =>
        readyLocalState({ configuredLibraryRoot: "/repaired/library" })
      )
      tauriTestHost.onInvoke("retry_startup", () =>
        startupFailedState({ startupError: diag })
      )
      tauriTestHost.onInvoke("exit_app", () => undefined)

      const { user } = renderWithProviders(<DesktopStartupErrorScreen />, {
        withRuntime: true,
      })

      expect(await screen.findByText("Error Code: 3007")).toBeInTheDocument()
      expect(screen.getByText("Corrupted SQLite file")).toBeInTheDocument()
      expect(screen.getByText("/broken/library.db")).toBeInTheDocument()
      expect(screen.getByText("header mismatch")).toBeInTheDocument()
      expect(
        screen.queryByRole("button", { name: "Reset Settings" })
      ).not.toBeInTheDocument()

      await user.click(
        screen.getByRole("button", { name: "Choose Another Folder" })
      )
      await waitFor(() => {
        expect(
          tauriTestHost.invokeCalls("repair_local_library_root")[0]?.args
        ).toEqual({ path: "/repaired/library" })
      })

      await user.click(screen.getByRole("button", { name: "Retry Opening" }))
      expect(tauriTestHost.invokeCalls("retry_startup")).toHaveLength(1)

      await user.click(screen.getByRole("button", { name: "Exit App" }))
      expect(tauriTestHost.invokeCalls("exit_app")).toHaveLength(1)
    })

    it("renders both Choose Another Folder and Reset Settings for corrupted config and switches locale", async () => {
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        startupFailedState({
          canPickLibraryDir: true,
          startupError: makeStartupDiagnostic({
            key: "client.config.invalid",
            message: "Malformed settings.json",
          }),
        })
      )
      tauriTestHost.onInvoke("reset_corrupted_settings", () =>
        readyLocalState()
      )
      tauriTestHost.onInvoke("set_app_locale", (args) =>
        startupFailedState({
          canPickLibraryDir: true,
          locale: args?.locale as "zh" | "en",
          startupError: makeStartupDiagnostic({ key: "client.config.invalid" }),
        })
      )

      const { user } = renderWithProviders(<DesktopStartupErrorScreen />, {
        withRuntime: true,
      })

      const resetBtn = await screen.findByRole("button", {
        name: "Reset Settings",
      })
      expect(
        screen.getByRole("button", { name: "Choose Another Folder" })
      ).toBeInTheDocument()

      await user.click(resetBtn)
      await waitFor(() => {
        expect(
          tauriTestHost.invokeCalls("reset_corrupted_settings")
        ).toHaveLength(1)
      })

      await user.click(screen.getByRole("button", { name: "中文" }))
      expect(tauriTestHost.invokeCalls("set_app_locale")[0]!.args).toEqual({
        locale: "zh",
      })
    })
  })

  describe("MobileStartupErrorScreen", () => {
    it("omits folder picker on Android corrupted config and supports reset settings, locale toggle, retry, and exit", async () => {
      tauriTestHost.setPlatform("android")
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        startupFailedState({
          canPickLibraryDir: false,
          startupError: makeStartupDiagnostic({
            code: 3002,
            key: "client.config.invalid",
            message: "Malformed settings.json",
          }),
        })
      )
      tauriTestHost.onInvoke("reset_corrupted_settings", () =>
        readyLocalState({ canPickLibraryDir: false })
      )
      tauriTestHost.onInvoke("set_app_locale", (args) =>
        startupFailedState({
          canPickLibraryDir: false,
          locale: args?.locale as "zh" | "en",
          startupError: makeStartupDiagnostic({ key: "client.config.invalid" }),
        })
      )
      tauriTestHost.onInvoke("retry_startup", () =>
        startupFailedState({ canPickLibraryDir: false, locale: "zh" })
      )
      tauriTestHost.onInvoke("exit_app", () => undefined)

      const { user } = renderWithProviders(<MobileStartupErrorScreen />, {
        withRuntime: true,
      })

      expect(await screen.findByText("Error Code: 3002")).toBeInTheDocument()
      expect(
        screen.queryByRole("button", { name: "Choose Another Folder" })
      ).not.toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "Reset Settings" }))
      await waitFor(() => {
        expect(
          tauriTestHost.invokeCalls("reset_corrupted_settings")
        ).toHaveLength(1)
      })

      await user.click(screen.getByRole("button", { name: "中文" }))
      expect(tauriTestHost.invokeCalls("set_app_locale")[0]!.args).toEqual({
        locale: "zh",
      })

      await user.click(screen.getByRole("button", { name: "重试打开" }))
      expect(tauriTestHost.invokeCalls("retry_startup")).toHaveLength(1)

      await user.click(screen.getByRole("button", { name: "退出应用" }))
      expect(tauriTestHost.invokeCalls("exit_app")).toHaveLength(1)
    })
  })

  describe("SettingsDialog", () => {
    it("disables save initially on desktop, applies theme live, tracks folder draft changes, saves settings, and exits on pending restart", async () => {
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        readyLocalState({
          canPickLibraryDir: true,
          defaultLibraryRoot: "/default/lib",
          configuredLibraryRoot: "/default/lib",
          pendingRestart: false,
        })
      )
      tauriTestHost.onInvoke("set_app_theme", (args) =>
        readyLocalState({
          canPickLibraryDir: true,
          defaultLibraryRoot: "/default/lib",
          configuredLibraryRoot: "/default/lib",
          theme: args?.theme as "green",
        })
      )
      tauriTestHost.onInvoke("pick_library_dir", () => "/picked/lib")
      tauriTestHost.onInvoke("update_settings", () =>
        readyLocalState({
          canPickLibraryDir: true,
          defaultLibraryRoot: "/default/lib",
          configuredLibraryRoot: "/picked/lib",
          theme: "green",
          pendingRestart: true,
        })
      )
      tauriTestHost.onInvoke("exit_app", () => undefined)

      const onOpenChange = vi.fn()
      const { user } = renderWithProviders(
        <SettingsDialog open onOpenChange={onOpenChange} />,
        { withRuntime: true }
      )

      expect(await screen.findByRole("dialog")).toBeInTheDocument()

      expect(screen.getByRole("button", { name: "Close" })).toBeInTheDocument()
      const saveBtn = screen.getByRole("button", { name: "Save" })
      expect(saveBtn).toBeDisabled()

      const defaultTheme = screen.getByRole("radio", { name: "Snow" })
      await waitFor(() => {
        expect(document.documentElement.dataset.theme).toBe("default")
      })
      expect(defaultTheme).toHaveAttribute("aria-checked", "true")

      await user.click(screen.getByRole("radio", { name: "Mint" }))
      await waitFor(() => {
        expect(document.documentElement.dataset.theme).toBe("green")
      })
      expect(tauriTestHost.invokeCalls("set_app_theme")[0]!.args).toEqual({
        theme: "green",
      })
      expect(screen.getByRole("radio", { name: "Mint" })).toHaveAttribute(
        "aria-checked",
        "true"
      )

      await user.click(screen.getByRole("button", { name: "Change Folder" }))
      expect(await screen.findByText("/picked/lib")).toBeInTheDocument()
      expect(saveBtn).toBeEnabled()

      await user.click(screen.getByRole("button", { name: "Reset to Default" }))
      expect(screen.getByText("/default/lib")).toBeInTheDocument()
      expect(saveBtn).toBeDisabled()

      await user.click(screen.getByRole("button", { name: "Change Folder" }))
      expect(await screen.findByText("/picked/lib")).toBeInTheDocument()
      expect(saveBtn).toBeEnabled()

      await user.click(saveBtn)
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("update_settings")).toHaveLength(1)
      })
      expect(tauriTestHost.invokeCalls("update_settings")[0]!.args).toEqual({
        request: {
          locale: null,
          localLibraryRoot: "/picked/lib",
        },
      })

      expect(
        await screen.findByText(
          "Changes will take effect after restarting the app."
        )
      ).toBeInTheDocument()

      await user.click(screen.getByRole("button", { name: "Exit App" }))
      expect(tauriTestHost.invokeCalls("exit_app")).toHaveLength(1)
    })

    it("resets RegionStore and reconnects subscriptions when SettingsDialog switches library folder", async () => {
      const libBefore = new FakeLibrary().seedBooks([
        makeBook({ id: "b-before", title: "Old Root Book" }),
      ])
      tauriTestHost.attachLibrary(libBefore)
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        readyLocalState({
          canPickLibraryDir: true,
          defaultLibraryRoot: "/old/lib",
          configuredLibraryRoot: "/old/lib",
        })
      )
      tauriTestHost.onInvoke("pick_library_dir", () => "/new/lib")

      const libAfter = new FakeLibrary().seedBooks([
        makeBook({ id: "b-after", title: "New Root Book" }),
      ])
      tauriTestHost.onInvoke("update_settings", () => {
        tauriTestHost.attachLibrary(libAfter)
        return readyLocalState({
          canPickLibraryDir: true,
          defaultLibraryRoot: "/old/lib",
          configuredLibraryRoot: "/new/lib",
        })
      })

      const unsubscribe = subscribeRegion({ kind: "bookshelf" }, () => {})
      try {
        await waitFor(() => {
          expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
            "b-before"
          )
        })

        const { user } = renderWithProviders(
          <SettingsDialog open onOpenChange={() => {}} />,
          { withRuntime: true }
        )

        await screen.findByRole("dialog")
        await user.click(screen.getByRole("button", { name: "Change Folder" }))
        await screen.findByText("/new/lib")
        await user.click(screen.getByRole("button", { name: "Save" }))

        await waitFor(() => {
          expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe(
            "b-after"
          )
        })
      } finally {
        unsubscribe()
      }
    })

    it("hides library folder picker and omits Save and Close buttons on mobile while applying language and theme live", async () => {
      tauriTestHost.setPlatform("android")
      tauriTestHost.onInvoke("get_bootstrap_state", () =>
        readyLocalState({
          canPickLibraryDir: false,
          locale: "en",
          theme: "default",
        })
      )
      tauriTestHost.onInvoke("set_app_theme", (args) =>
        readyLocalState({
          canPickLibraryDir: false,
          locale: "en",
          theme: args?.theme as "green",
        })
      )
      tauriTestHost.onInvoke("set_app_locale", (args) =>
        readyLocalState({
          canPickLibraryDir: false,
          locale: args?.locale as "zh" | "en",
          theme: "green",
        })
      )

      const onOpenChange = vi.fn()
      const { user } = renderWithProviders(
        <SettingsDialog open onOpenChange={onOpenChange} />,
        { withRuntime: true }
      )

      expect(await screen.findByRole("dialog")).toBeInTheDocument()
      expect(screen.queryByText("Library Folder")).not.toBeInTheDocument()
      expect(
        screen.queryByRole("button", { name: "Change Folder" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("button", { name: "Save" })
      ).not.toBeInTheDocument()
      expect(
        screen.queryByRole("button", { name: "Close" })
      ).not.toBeInTheDocument()

      await user.click(screen.getByRole("radio", { name: "Mint" }))
      await waitFor(() => {
        expect(document.documentElement.dataset.theme).toBe("green")
      })
      expect(tauriTestHost.invokeCalls("set_app_theme")[0]!.args).toEqual({
        theme: "green",
      })

      await user.click(screen.getByRole("button", { name: "简体中文" }))
      await waitFor(() => {
        expect(tauriTestHost.invokeCalls("set_app_locale")[0]?.args).toEqual({
          locale: "zh",
        })
      })
      expect(
        await screen.findByRole("heading", { name: "设置" })
      ).toBeInTheDocument()
    })

    it("discovers self-hosted server, binds bound_remote with RegionStore reset and zero fetch, and logs out back to unbound_local", async () => {
      const serverUrl = "https://sync.shiro.example"
      const discovery = { serverUrl, systemInfo: { server_id: "srv-home-1", protocol_version: 1 } }
      const localLib = new FakeLibrary()
        .seedBooks([makeBook({ id: "b-local", title: "Local Shelf Book" })])
        .setServerDiscovery(serverUrl, discovery)
      const remoteLib = new FakeLibrary()
        .seedBooks([makeBook({ id: "b-remote", title: "Remote Synced Book" })])
        .setServerDiscovery(serverUrl, discovery)

      tauriTestHost.attachLibrary(localLib)
      tauriTestHost.onInvoke("get_bootstrap_state", () => localLib.buildBootstrapState())
      tauriTestHost.onInvoke("sync_login", async (args) => {
        const commandId = extractInvokeCommandId(args)
        if (!commandId) throw new Error("Missing sync_login commandId")
        const input = (args?.input ?? {}) as { readonly serverUrl?: string; readonly username?: string; readonly password?: string }
        const nextState = await remoteLib.syncLogin(
          { serverUrl: input.serverUrl ?? "", username: input.username ?? "", password: input.password ?? "" },
          commandId
        )
        tauriTestHost.attachLibrary(remoteLib)
        tauriTestHost.onInvoke("sync_logout", async (logoutArgs) => {
          const logoutCmdId = extractInvokeCommandId(logoutArgs)
          if (!logoutCmdId) throw new Error("Missing sync_logout commandId")
          const localState = await localLib.syncLogout(logoutCmdId)
          tauriTestHost.attachLibrary(localLib)
          return localState
        })
        return nextState
      })

      const fetchSpy = vi.spyOn(globalThis, "fetch")
      const unsubscribe = subscribeRegion({ kind: "bookshelf" }, () => {})
      try {
        await waitFor(() => {
          expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("b-local")
        })

        const { user } = renderWithProviders(<SettingsDialog open onOpenChange={() => {}} />, { withRuntime: true })
        const dialog = await screen.findByRole("dialog")
        await user.click(within(dialog).getByRole("tab", { name: "Workspace" }))

        await user.type(within(dialog).getByLabelText("Server URL"), serverUrl)
        await user.click(within(dialog).getByRole("button", { name: "Discover server" }))
        expect(await within(dialog).findByText(`Server detected (${serverUrl})`)).toBeInTheDocument()
        expect(within(dialog).getByText("srv-home-1 · v1")).toBeInTheDocument()
        expect(tauriTestHost.invokeCalls("sync_discover_server").map((c) => c.args)).toEqual([{ serverUrl }])

        await user.type(within(dialog).getByLabelText("Username"), "alice")
        await user.type(within(dialog).getByLabelText("Password"), "secret-pass")
        await user.click(within(dialog).getByRole("button", { name: "Sign in and bind" }))
        expect(await within(dialog).findByText(`Bound to ${serverUrl}`)).toBeInTheDocument()
        expect(within(dialog).getByText("Online (synced)")).toBeInTheDocument()
        expect(extractInvokeCommandId(tauriTestHost.invokeCalls("sync_login")[0]?.args)).toBeTruthy()
        await waitFor(() => {
          expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("b-remote")
        })

        await user.click(within(dialog).getByRole("button", { name: "Sign out" }))
        expect(within(dialog).getByText("Sign out and switch to local mode?")).toBeInTheDocument()
        await user.click(within(dialog).getByRole("button", { name: "Sign out and use local" }))
        expect(await within(dialog).findByText("Switched back to local-only mode")).toBeInTheDocument()
        expect(within(dialog).getByText("Current workspace: Local library")).toBeInTheDocument()
        expect(extractInvokeCommandId(tauriTestHost.invokeCalls("sync_logout")[0]?.args)).toBeTruthy()
        await waitFor(() => {
          expect(getRegionSnapshot({ kind: "bookshelf" })?.[0]?.id).toBe("b-local")
        })
        expect(fetchSpy).not.toHaveBeenCalled()
      } finally {
        unsubscribe()
        fetchSpy.mockRestore()
      }
    })

    it("lists conflict inbox notices and dismisses them via conflictInboxDismiss", async () => {
      const library = new FakeLibrary().seedConflictInbox([
        makeConflictInboxItem({ command_id: "cmd-conflict-1", error_code: "library.book.title_conflict" }),
        makeConflictInboxItem({ command_id: "cmd-conflict-2", error_code: "library.tag.name_conflict" }),
      ])

      const { user } = renderWithProviders(<SettingsDialog open onOpenChange={() => {}} />, { withRuntime: true, library })
      const dialog = await screen.findByRole("dialog")
      const conflictTab = within(dialog).getByRole("tab", { name: /Conflict inbox/ })
      expect(within(conflictTab).getByText("2")).toBeInTheDocument()

      await user.click(conflictTab)
      expect(await within(dialog).findByText("2 conflict notices")).toBeInTheDocument()
      expect(tauriTestHost.invokeCalls("conflict_inbox_list")).toHaveLength(1)
      expect(within(dialog).getByText("library.book.title_conflict")).toBeInTheDocument()

      const firstRow = within(dialog).getByText("cmd-conflict-1").closest("li")!
      await user.click(within(firstRow).getByRole("button", { name: "Dismiss" }))
      await waitFor(() => {
        expect(within(dialog).queryByText("cmd-conflict-1")).not.toBeInTheDocument()
      })
      expect(within(dialog).getByText("1 conflict notices")).toBeInTheDocument()
      const dismissCalls = tauriTestHost.invokeCalls("conflict_inbox_dismiss")
      expect(dismissCalls.map((c) => c.args)).toEqual([{ commandId: expect.any(String), targetCmdId: "cmd-conflict-1" }])
      expect(extractInvokeCommandId(dismissCalls[0]?.args)).toBeTruthy()

      const secondRow = within(dialog).getByText("cmd-conflict-2").closest("li")!
      await user.click(within(secondRow).getByRole("button", { name: "Dismiss" }))
      expect(await within(dialog).findByText("No unresolved sync conflicts")).toBeInTheDocument()
      expect(library.getConflictInbox()).toEqual([])
    })
  })
})
