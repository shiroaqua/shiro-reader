import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react"
import {
  commands,
  events,
  type BootstrapStateDto_Serialize,
  type UpdateSettingsRequest_Deserialize,
} from "@shiro/ui-shared/api/bindings"
import { reportUnknownIpcError } from "@shiro/ui-shared/api/ipc-error"
import {
  normalizeWorkspaceSwitchTarget,
  setCoverUrlBase,
} from "@shiro/ui-shared/api/ipc-helpers"
import { resetBookImportState } from "@shiro/ui-shared/features/books/book-import-store"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  markRustErrorHandled,
  notifyLocalError,
  notifyRustError,
  type RustErrorEvent,
} from "@shiro/ui-shared/lib/error-notifications"
import { setAppLocaleOverride, type Locale } from "@shiro/ui-shared/lib/i18n"
import { applyAppTheme, type AppTheme } from "@shiro/ui-shared/lib/theme"
import type {
  ConflictInboxItem,
  ServerDiscoveryInfo,
  SyncLoginInput,
  SyncStatusSnapshot,
  WorkspaceBindingInfo,
  WorkspaceSwitchTarget,
} from "@shiro/ui-shared/lib/types"

type BootstrapState = BootstrapStateDto_Serialize
type UpdateSettingsRequest = UpdateSettingsRequest_Deserialize

async function runRuntimeCommand<T>(action: () => Promise<T>): Promise<T> {
  try {
    return await action()
  } catch (error) {
    reportUnknownIpcError(error)
    throw error
  }
}
import {
  handleWorkspaceSwitchReset,
  resetRegionStore,
  useConflictInbox,
  useSyncStatus,
} from "@shiro/ui-shared/region"

const DEFAULT_WORKSPACE_BINDING: WorkspaceBindingInfo = {
  mode: "unbound_local",
}

const DEFAULT_SYNC_STATUS: SyncStatusSnapshot = {
  connection: { state: "offline_local_only" },
}

function workspaceBindingKey(binding: WorkspaceBindingInfo): string {
  if (binding.mode === "unbound_local") {
    return "unbound_local"
  }
  return `bound_remote:${binding.server_id}:${binding.user_id}:${binding.server_url}`
}

function syncStatusEqual(
  left: SyncStatusSnapshot | undefined,
  right: SyncStatusSnapshot | undefined
): boolean {
  if (left === right) return true
  if (!left || !right) return false
  const a = left.connection
  const b = right.connection
  if (a.state !== b.state) return false
  switch (a.state) {
    case "catching_up":
      return b.state === "catching_up" && a.target_seq === b.target_seq
    case "local_rebasing":
      return b.state === "local_rebasing" && a.target_seq === b.target_seq
    case "online_full_duplex":
      return (
        b.state === "online_full_duplex" &&
        a.active_reading === b.active_reading &&
        a.clock_drift_paused === b.clock_drift_paused
      )
    default:
      return true
  }
}

export interface AppRuntimeContextValue {
  isLoading: boolean
  bootstrap: BootstrapState | null
  readonly workspaceBinding: WorkspaceBindingInfo
  readonly syncStatus: SyncStatusSnapshot
  readonly conflictInboxCount: number
  readonly discoverServer: (serverUrl: string) => Promise<ServerDiscoveryInfo>
  readonly loginAndBind: (input: SyncLoginInput) => Promise<void>
  readonly logoutToLocal: () => Promise<void>
  readonly switchWorkspace: (target: WorkspaceSwitchTarget) => Promise<void>
  updateSettings: (request: UpdateSettingsRequest) => Promise<BootstrapState>
  changeLocale: (locale: Locale) => Promise<BootstrapState>
  changeTheme: (theme: AppTheme) => Promise<BootstrapState>
  pickLibraryDir: () => Promise<string | null>
  repairLibraryRoot: (path: string) => Promise<BootstrapState>
  resetCorruptedSettings: () => Promise<BootstrapState>
  retryStartup: () => Promise<BootstrapState | void>
  exitApp: () => Promise<void>
}

const AppRuntimeContext = createContext<AppRuntimeContextValue | undefined>(
  undefined
)

export function AppRuntimeProvider({
  children,
  replayBuffered = true,
  listenGlobalErrors = true,
  errorFilter,
}: {
  children: ReactNode
  replayBuffered?: boolean | undefined
  listenGlobalErrors?: boolean | undefined
  errorFilter?: ((event: RustErrorEvent) => boolean) | undefined
}) {
  const storeSyncStatus = useSyncStatus()
  const storeConflictInbox = useConflictInbox()
  const [bootstrap, setBootstrap] = useState<BootstrapState | null>(null)
  const [syncTracker, setSyncTracker] = useState<{
    readonly prevStore: SyncStatusSnapshot
    readonly liveStoreActive: boolean
    readonly pendingReset: boolean
    readonly directStatus: SyncStatusSnapshot | null
  }>({
    prevStore: storeSyncStatus,
    liveStoreActive: false,
    pendingReset: false,
    directStatus: null,
  })
  const [conflictTracker, setConflictTracker] = useState<{
    readonly prevStore: readonly ConflictInboxItem[]
    readonly liveStoreActive: boolean
    readonly pendingReset: boolean
  }>({
    prevStore: storeConflictInbox,
    liveStoreActive: false,
    pendingReset: false,
  })
  const [isLoading, setIsLoading] = useState(true)
  const [bootAttempt, setBootAttempt] = useState(0)
  const lastPhaseRef = useRef<BootstrapState["phase"] | null>(null)
  const lastLibraryRootRef = useRef<string | null>(null)
  const lastWorkspaceKeyRef = useRef<string | null>(null)
  const lastBootstrapSyncRef = useRef<SyncStatusSnapshot | undefined>(undefined)
  const lastBootstrapConflictCountRef = useRef<number | undefined>(undefined)
  const workspaceResetCountRef = useRef(0)
  const errorFilterRef = useRef(errorFilter)
  useLayoutEffect(() => {
    errorFilterRef.current = errorFilter
  }, [errorFilter])

  if (syncTracker.pendingReset) {
    setSyncTracker({
      prevStore: storeSyncStatus,
      liveStoreActive: false,
      pendingReset: false,
      directStatus: syncTracker.directStatus,
    })
  } else if (syncTracker.prevStore !== storeSyncStatus) {
    setSyncTracker({
      prevStore: storeSyncStatus,
      liveStoreActive: true,
      pendingReset: false,
      directStatus: null,
    })
  }

  if (conflictTracker.pendingReset) {
    setConflictTracker({
      prevStore: storeConflictInbox,
      liveStoreActive: false,
      pendingReset: false,
    })
  } else if (conflictTracker.prevStore !== storeConflictInbox) {
    setConflictTracker({
      prevStore: storeConflictInbox,
      liveStoreActive: true,
      pendingReset: false,
    })
  }

  const applyBootstrap = useCallback(
    (
      next: BootstrapState,
      shouldReplayBuffered = false,
      options?: { readonly forceWorkspaceReset?: boolean | undefined }
    ) => {
      setAppLocaleOverride(next.locale)
      applyAppTheme(next.theme)
      setCoverUrlBase(next.coverUrlBase)

      const prevPhase = lastPhaseRef.current
      const prevRoot = lastLibraryRootRef.current
      const prevWorkspaceKey = lastWorkspaceKeyRef.current
      const nextBinding = next.workspaceBinding ?? DEFAULT_WORKSPACE_BINDING
      const nextWorkspaceKey = workspaceBindingKey(nextBinding)
      const leavingReady = prevPhase === "ready" && next.phase !== "ready"
      const enteringReady =
        prevPhase !== null && prevPhase !== "ready" && next.phase === "ready"
      const activeLibrarySwitched =
        prevRoot !== null &&
        prevRoot !== next.configuredLibraryRoot &&
        !next.pendingRestart
      const workspaceSwitched =
        (prevWorkspaceKey !== null && prevWorkspaceKey !== nextWorkspaceKey) ||
        Boolean(options?.forceWorkspaceReset)

      if (workspaceSwitched) {
        handleWorkspaceSwitchReset()
        workspaceResetCountRef.current += 1
        setSyncTracker((prev) => ({
          ...prev,
          liveStoreActive: false,
          pendingReset: true,
          directStatus: null,
        }))
        setConflictTracker((prev) => ({
          ...prev,
          liveStoreActive: false,
          pendingReset: true,
        }))
      } else {
        if (leavingReady || enteringReady || activeLibrarySwitched) {
          resetRegionStore()
        }
        if (
          next.syncStatus !== undefined &&
          !syncStatusEqual(lastBootstrapSyncRef.current, next.syncStatus)
        ) {
          setSyncTracker((prev) => ({
            ...prev,
            liveStoreActive: false,
            pendingReset: true,
            directStatus: null,
          }))
        }
        if (
          next.conflictInboxCount !== undefined &&
          lastBootstrapConflictCountRef.current !== next.conflictInboxCount
        ) {
          setConflictTracker((prev) => ({
            ...prev,
            liveStoreActive: false,
            pendingReset: true,
          }))
        }
      }

      if (leavingReady || activeLibrarySwitched || workspaceSwitched) {
        resetBookImportState()
      }
      lastPhaseRef.current = next.phase
      lastLibraryRootRef.current = next.configuredLibraryRoot
      lastWorkspaceKeyRef.current = nextWorkspaceKey
      lastBootstrapSyncRef.current = next.syncStatus
      lastBootstrapConflictCountRef.current = next.conflictInboxCount

      if (shouldReplayBuffered) {
        if (next.phase === "startup_failed" && next.startupError) {
          markRustErrorHandled(next.startupError.errorId)
        }
        for (const buffered of next.bufferedErrors) {
          notifyRustError(buffered)
        }
      }
      setBootstrap(next)
    },
    []
  )

  useEffect(() => {
    let active = true
    let unlistenError: (() => void) | undefined
    let unlistenState: (() => void) | undefined
    let unlistenSync: (() => void) | undefined

    const boot = async () => {
      try {
        // Register event listeners BEFORE requesting bootstrap state so no early events are lost.
        // Isolate listener registration errors so a single listener failure never skips bootstrap locale/theme loading.
        if (listenGlobalErrors) {
          try {
            unlistenError = await events.shiroError.listen(({ payload: event }) => {
              if (!active) return
              if (errorFilterRef.current && !errorFilterRef.current(event)) return
              notifyRustError(event)
            })
            if (!active) {
              unlistenError()
              return
            }
          } catch {
            // Continue bootstrapping runtime state even if error listener registration fails.
          }
        }
        try {
          unlistenState = await events.shiroRuntimeState.listen(({ payload: state }) => {
            if (!active) return
            applyBootstrap(state, false)
          })
          if (!active) {
            unlistenState()
            return
          }
        } catch {
          // Continue fetching initial bootstrap state so locale and theme still apply.
        }
        try {
          unlistenSync = await events.shiroSyncState.listen(({ payload: status }) => {
            if (!active) return
            setSyncTracker((prev) => ({
              ...prev,
              liveStoreActive: false,
              pendingReset: true,
              directStatus: status,
            }))
          })
          if (!active) {
            unlistenSync()
            return
          }
        } catch {
          // Continue bootstrapping runtime state even if sync state listener registration fails.
        }
        const initial = await commands.getBootstrapState()
        if (!active) return
        applyBootstrap(initial, replayBuffered)
      } catch {
        if (active && listenGlobalErrors) {
          notifyLocalError("local.common.error.unknown")
        }
      } finally {
        if (active) setIsLoading(false)
      }
    }

    void boot()
    return () => {
      active = false
      unlistenError?.()
      unlistenState?.()
      unlistenSync?.()
    }
  }, [applyBootstrap, bootAttempt, replayBuffered, listenGlobalErrors])

  const updateSettings = useCallback(
    async (request: UpdateSettingsRequest) => {
      const next = await runRuntimeCommand(() => commands.updateSettings(request))
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const changeLocale = useCallback(
    async (locale: Locale) => {
      const next = await runRuntimeCommand(() => commands.setAppLocale(locale))
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const changeTheme = useCallback(
    async (theme: AppTheme) => {
      const next = await runRuntimeCommand(() => commands.setAppTheme(theme))
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const pickLibraryDir = useCallback(
    () => runRuntimeCommand(() => commands.pickLibraryDir()),
    []
  )

  const repairLibraryRoot = useCallback(
    async (path: string) => {
      const next = await runRuntimeCommand(() => commands.repairLocalLibraryRoot(path))
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const resetCorruptedSettings = useCallback(async () => {
    const next = await runRuntimeCommand(() => commands.resetCorruptedSettings())
    applyBootstrap(next)
    return next
  }, [applyBootstrap])

  const retryStartup = useCallback(async () => {
    if (!bootstrap) {
      setIsLoading(true)
      setBootAttempt((attempt) => attempt + 1)
      return
    }
    const next = await runRuntimeCommand(() => commands.retryStartup())
    applyBootstrap(next)
    return next
  }, [applyBootstrap, bootstrap])

  const discoverServer = useCallback(
    (serverUrl: string) =>
      runRuntimeCommand(() => commands.syncDiscoverServer(serverUrl)),
    []
  )

  const loginAndBind = useCallback(
    async (input: SyncLoginInput) => {
      const resetCountBefore = workspaceResetCountRef.current
      const next = await runRuntimeCommand(() =>
        commands.syncLogin(createCommandId(), {
          serverUrl: input.serverUrl,
          username: input.username,
          password: input.password,
          deviceModel: input.deviceModel?.trim() || "ShiroReader",
          deviceAlias: input.deviceAlias ?? null,
        })
      )
      applyBootstrap(next, false, {
        forceWorkspaceReset: workspaceResetCountRef.current === resetCountBefore,
      })
    },
    [applyBootstrap]
  )

  const logoutToLocal = useCallback(async () => {
    const resetCountBefore = workspaceResetCountRef.current
    const next = await runRuntimeCommand(() => commands.syncLogout(createCommandId()))
    applyBootstrap(next, false, {
      forceWorkspaceReset: workspaceResetCountRef.current === resetCountBefore,
    })
  }, [applyBootstrap])

  const switchWorkspace = useCallback(
    async (target: WorkspaceSwitchTarget) => {
      const resetCountBefore = workspaceResetCountRef.current
      const next = await runRuntimeCommand(() =>
        commands.syncSwitchWorkspace(
          createCommandId(),
          normalizeWorkspaceSwitchTarget(target)
        )
      )
      applyBootstrap(next, false, {
        forceWorkspaceReset: workspaceResetCountRef.current === resetCountBefore,
      })
    },
    [applyBootstrap]
  )

  const exitApp = useCallback(() => runRuntimeCommand(() => commands.exitApp()), [])

  const workspaceBinding: WorkspaceBindingInfo =
    bootstrap?.workspaceBinding ?? DEFAULT_WORKSPACE_BINDING

  useEffect(() => {
    if (workspaceBinding.mode !== "bound_remote") return
    const notifyOnline = () => {
      void commands.syncNotifyNetworkOnline().catch(() => {})
    }
    const onVisibilityChange = () => {
      if (document.visibilityState === "visible" && navigator.onLine) {
        notifyOnline()
      }
    }
    window.addEventListener("online", notifyOnline)
    document.addEventListener("visibilitychange", onVisibilityChange)
    return () => {
      window.removeEventListener("online", notifyOnline)
      document.removeEventListener("visibilitychange", onVisibilityChange)
    }
  }, [workspaceBinding.mode])

  const hasLiveStoreSync =
    !syncTracker.pendingReset &&
    (syncTracker.liveStoreActive || syncTracker.prevStore !== storeSyncStatus)
  const syncStatus: SyncStatusSnapshot = hasLiveStoreSync
    ? storeSyncStatus
    : (syncTracker.directStatus ??
      bootstrap?.syncStatus ??
      storeSyncStatus ??
      DEFAULT_SYNC_STATUS)
  const hasLiveStoreConflict =
    !conflictTracker.pendingReset &&
    (conflictTracker.liveStoreActive ||
      conflictTracker.prevStore !== storeConflictInbox)
  const conflictInboxCount = hasLiveStoreConflict
    ? storeConflictInbox.length
    : (bootstrap?.conflictInboxCount ?? storeConflictInbox.length)

  return (
    <AppRuntimeContext.Provider
      value={{
        isLoading,
        bootstrap,
        workspaceBinding,
        syncStatus,
        conflictInboxCount,
        discoverServer,
        loginAndBind,
        logoutToLocal,
        switchWorkspace,
        updateSettings,
        changeLocale,
        changeTheme,
        pickLibraryDir,
        repairLibraryRoot,
        resetCorruptedSettings,
        retryStartup,
        exitApp,
      }}
    >
      {children}
    </AppRuntimeContext.Provider>
  )
}

export function useAppRuntime() {
  const context = useContext(AppRuntimeContext)
  if (!context) {
    throw new Error("useAppRuntime must be used within AppRuntimeProvider")
  }
  return context
}

export function useOptionalAppRuntime() {
  return useContext(AppRuntimeContext) ?? null
}
