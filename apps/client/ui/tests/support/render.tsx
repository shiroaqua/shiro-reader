import type { ReactElement } from "react"
import { render, type RenderOptions } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { DesktopApp } from "@shiro/desktop-ui/DesktopApp"
import { MobileApp } from "@shiro/mobile-ui/MobileApp"
import type {
  BootstrapStateDto_Serialize as BootstrapState,
} from "@shiro/ui-shared/api/bindings"
import { ApiErrorAlerts } from "@shiro/ui-shared/components/api-error-alerts"
import { AppRuntimeProvider } from "@shiro/ui-shared/context/app-runtime-context"
import { setAppLocaleOverride, type Locale } from "@shiro/ui-shared/lib/i18n"
import type {
  SyncStatusSnapshot,
  WorkspaceBindingInfo,
} from "@shiro/ui-shared/lib/types"
import {
  resetClientNotificationStoresForTest,
  resetRegionStoreForTest,
} from "@shiro/ui-shared/region"
import { makeSyncStatus, readyLocalState } from "./builders"
import type { FakeLibrary } from "./fake-library"
import { tauriTestHost } from "./mock-tauri"

const DEFAULT_WORKSPACE_BINDING: WorkspaceBindingInfo = {
  mode: "unbound_local",
}

function withRuntimeBootstrapDefaults(
  base: BootstrapState,
  overrides: {
    readonly workspaceBinding?: WorkspaceBindingInfo | undefined
    readonly syncStatus?: SyncStatusSnapshot | undefined
    readonly conflictInboxCount?: number | undefined
  }
): BootstrapState {
  return {
    ...base,
    workspaceBinding:
      overrides.workspaceBinding ??
      base.workspaceBinding ??
      DEFAULT_WORKSPACE_BINDING,
    syncStatus:
      overrides.syncStatus ?? base.syncStatus ?? makeSyncStatus(),
    conflictInboxCount:
      overrides.conflictInboxCount ?? base.conflictInboxCount ?? 0,
  }
}

function resolveBootstrapProvider(options: {
  readonly bootstrap?: BootstrapState | (() => Promise<BootstrapState>) | undefined
  readonly workspaceBinding?: WorkspaceBindingInfo | undefined
  readonly syncStatus?: SyncStatusSnapshot | undefined
  readonly conflictInboxCount?: number | undefined
  readonly library?: FakeLibrary | undefined
}): () => BootstrapState | Promise<BootstrapState> {
  const {
    bootstrap,
    workspaceBinding,
    syncStatus,
    conflictInboxCount,
    library,
  } = options
  const overrides = { workspaceBinding, syncStatus, conflictInboxCount }

  if (typeof bootstrap === "function") {
    return async () => withRuntimeBootstrapDefaults(await bootstrap(), overrides)
  }
  if (bootstrap) {
    return () => withRuntimeBootstrapDefaults(bootstrap, overrides)
  }
  if (library) {
    return () =>
      withRuntimeBootstrapDefaults(library.buildBootstrapState(), overrides)
  }
  return () => withRuntimeBootstrapDefaults(readyLocalState(), overrides)
}

export interface ProviderRenderOptions extends Omit<RenderOptions, "wrapper"> {
  locale?: Locale | undefined
  withRuntime?: boolean | undefined
  withErrorAlerts?: boolean | undefined
  bootstrap?: BootstrapState | (() => Promise<BootstrapState>) | undefined
  workspaceBinding?: WorkspaceBindingInfo | undefined
  syncStatus?: SyncStatusSnapshot | undefined
  conflictInboxCount?: number | undefined
  library?: FakeLibrary | undefined
  userEventOptions?: Parameters<typeof userEvent.setup>[0]
}

export function renderWithProviders(
  ui: ReactElement,
  options: ProviderRenderOptions = {}
) {
  const {
    locale = "en",
    withRuntime = false,
    withErrorAlerts = false,
    bootstrap,
    workspaceBinding,
    syncStatus,
    conflictInboxCount,
    library,
    userEventOptions,
    ...renderOptions
  } = options

  if (library) {
    resetRegionStoreForTest()
    resetClientNotificationStoresForTest()
    tauriTestHost.attachLibrary(library)
  }

  const hasExplicitBootstrap =
    bootstrap !== undefined ||
    workspaceBinding !== undefined ||
    syncStatus !== undefined ||
    conflictInboxCount !== undefined

  if (
    hasExplicitBootstrap ||
    (withRuntime && !tauriTestHost.hasInvokeHandler("get_bootstrap_state"))
  ) {
    tauriTestHost.onInvoke(
      "get_bootstrap_state",
      resolveBootstrapProvider({
        bootstrap,
        workspaceBinding,
        syncStatus,
        conflictInboxCount,
        library,
      })
    )
  }

  setAppLocaleOverride(locale)
  const user = userEvent.setup(userEventOptions)

  const content = withRuntime ? (
    <AppRuntimeProvider>{ui}</AppRuntimeProvider>
  ) : (
    ui
  )

  const result = render(
    withErrorAlerts ? (
      <>
        {content}
        <ApiErrorAlerts />
      </>
    ) : (
      content
    ),
    renderOptions
  )

  return {
    user,
    ...result,
  }
}

export interface AppRenderOptions {
  bootstrap?: BootstrapState | (() => Promise<BootstrapState>) | undefined
  workspaceBinding?: WorkspaceBindingInfo | undefined
  syncStatus?: SyncStatusSnapshot | undefined
  conflictInboxCount?: number | undefined
  library?: FakeLibrary | undefined
  locale?: Locale | undefined
  userEventOptions?: Parameters<typeof userEvent.setup>[0]
}

function renderTargetApp(
  element: ReactElement,
  options: AppRenderOptions = {}
) {
  const {
    bootstrap,
    workspaceBinding,
    syncStatus,
    conflictInboxCount,
    library,
    locale = "en",
    userEventOptions,
  } = options

  if (library) {
    resetRegionStoreForTest()
    resetClientNotificationStoresForTest()
    tauriTestHost.attachLibrary(library)
  }

  tauriTestHost.onInvoke(
    "get_bootstrap_state",
    resolveBootstrapProvider({
      bootstrap,
      workspaceBinding,
      syncStatus,
      conflictInboxCount,
      library,
    })
  )

  setAppLocaleOverride(locale)
  const user = userEvent.setup(userEventOptions)

  const result = render(element)

  return {
    user,
    ...result,
  }
}

export function renderDesktopApp(options: AppRenderOptions = {}) {
  return renderTargetApp(<DesktopApp />, options)
}

export function renderMobileApp(options: AppRenderOptions = {}) {
  return renderTargetApp(<MobileApp />, options)
}
