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
  listenRuntimeState,
  listenRustErrors,
  setCoverUrlBase,
  tauriBridge,
  type BootstrapState,
  type UpdateSettingsRequest,
} from "@shiro/ui-shared/api/tauri-bridge"
import { resetBookImportState } from "@shiro/ui-shared/features/books/book-import-store"
import {
  markRustErrorHandled,
  notifyLocalError,
  notifyRustError,
  type RustErrorEvent,
} from "@shiro/ui-shared/lib/error-notifications"
import { setAppLocaleOverride, type Locale } from "@shiro/ui-shared/lib/i18n"
import { applyAppTheme, type AppTheme } from "@shiro/ui-shared/lib/theme"
import { resetRegionStore } from "@shiro/ui-shared/region"

interface AppRuntimeContextValue {
  isLoading: boolean
  bootstrap: BootstrapState | null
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
  const [bootstrap, setBootstrap] = useState<BootstrapState | null>(null)
  const [isLoading, setIsLoading] = useState(true)
  const [bootAttempt, setBootAttempt] = useState(0)
  const lastPhaseRef = useRef<BootstrapState["phase"] | null>(null)
  const lastLibraryRootRef = useRef<string | null>(null)
  const errorFilterRef = useRef(errorFilter)
  useLayoutEffect(() => {
    errorFilterRef.current = errorFilter
  }, [errorFilter])

  const applyBootstrap = useCallback(
    (next: BootstrapState, shouldReplayBuffered = false) => {
      setAppLocaleOverride(next.locale)
      applyAppTheme(next.theme)
      setCoverUrlBase(next.coverUrlBase)

      const prevPhase = lastPhaseRef.current
      const prevRoot = lastLibraryRootRef.current
      const leavingReady = prevPhase === "ready" && next.phase !== "ready"
      const enteringReady =
        prevPhase !== null && prevPhase !== "ready" && next.phase === "ready"
      const activeLibrarySwitched =
        prevRoot !== null &&
        prevRoot !== next.configuredLibraryRoot &&
        !next.pendingRestart

      if (leavingReady || enteringReady || activeLibrarySwitched) {
        resetRegionStore()
      }
      if (leavingReady || activeLibrarySwitched) {
        resetBookImportState()
      }
      lastPhaseRef.current = next.phase
      lastLibraryRootRef.current = next.configuredLibraryRoot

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

    const boot = async () => {
      try {
        // Register event listeners BEFORE requesting bootstrap state so no early events are lost.
        // Isolate listener registration errors so a single listener failure never skips bootstrap locale/theme loading.
        if (listenGlobalErrors) {
          try {
            unlistenError = await listenRustErrors((event) => {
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
          unlistenState = await listenRuntimeState((state) => {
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
        const initial = await tauriBridge.getBootstrapState()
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
    }
  }, [applyBootstrap, bootAttempt, replayBuffered, listenGlobalErrors])

  const updateSettings = useCallback(
    async (request: UpdateSettingsRequest) => {
      const next = await tauriBridge.updateSettings(request)
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const changeLocale = useCallback(
    async (locale: Locale) => {
      const next = await tauriBridge.setAppLocale(locale)
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const changeTheme = useCallback(
    async (theme: AppTheme) => {
      const next = await tauriBridge.setAppTheme(theme)
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const pickLibraryDir = useCallback(() => tauriBridge.pickLibraryDir(), [])

  const repairLibraryRoot = useCallback(
    async (path: string) => {
      const next = await tauriBridge.repairLocalLibraryRoot(path)
      applyBootstrap(next)
      return next
    },
    [applyBootstrap]
  )

  const resetCorruptedSettings = useCallback(async () => {
    const next = await tauriBridge.resetCorruptedSettings()
    applyBootstrap(next)
    return next
  }, [applyBootstrap])

  const retryStartup = useCallback(async () => {
    if (!bootstrap) {
      setIsLoading(true)
      setBootAttempt((attempt) => attempt + 1)
      return
    }
    const next = await tauriBridge.retryStartup()
    applyBootstrap(next)
    return next
  }, [applyBootstrap, bootstrap])

  const exitApp = useCallback(() => tauriBridge.exitApp(), [])

  return (
    <AppRuntimeContext.Provider
      value={{
        isLoading,
        bootstrap,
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
