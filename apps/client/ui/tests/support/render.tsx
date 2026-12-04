import type { ReactElement } from "react"
import { render, type RenderOptions } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { DesktopApp } from "@shiro/desktop-ui/DesktopApp"
import { MobileApp } from "@shiro/mobile-ui/MobileApp"
import type { BootstrapState } from "@shiro/ui-shared/api/tauri-bridge"
import { ApiErrorAlerts } from "@shiro/ui-shared/components/api-error-alerts"
import { AppRuntimeProvider } from "@shiro/ui-shared/context/app-runtime-context"
import { setAppLocaleOverride, type Locale } from "@shiro/ui-shared/lib/i18n"
import { resetRegionStoreForTest } from "@shiro/ui-shared/region"
import { readyLocalState } from "./builders"
import type { FakeLibrary } from "./fake-library"
import { tauriTestHost } from "./mock-tauri"

export interface ProviderRenderOptions extends Omit<RenderOptions, "wrapper"> {
  locale?: Locale | undefined
  withRuntime?: boolean | undefined
  withErrorAlerts?: boolean | undefined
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
    userEventOptions,
    ...renderOptions
  } = options

  if (withRuntime && !tauriTestHost.hasInvokeHandler("get_bootstrap_state")) {
    tauriTestHost.onInvoke("get_bootstrap_state", () => readyLocalState())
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
  library?: FakeLibrary | undefined
  locale?: Locale | undefined
  userEventOptions?: Parameters<typeof userEvent.setup>[0]
}

function renderTargetApp(
  element: ReactElement,
  options: AppRenderOptions = {}
) {
  const {
    bootstrap = readyLocalState(),
    library,
    locale = "en",
    userEventOptions,
  } = options

  tauriTestHost.onInvoke("get_bootstrap_state", () =>
    typeof bootstrap === "function" ? bootstrap() : bootstrap
  )
  if (library) {
    resetRegionStoreForTest()
    tauriTestHost.attachLibrary(library)
  }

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
