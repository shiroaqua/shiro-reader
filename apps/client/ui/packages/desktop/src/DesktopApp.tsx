import type { ReactNode } from "react"
import { useEffect } from "react"
import {
  AppRuntimeProvider,
  useAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { StartupLoadingScreen } from "@shiro/ui-shared/features/startup/startup-loading-screen"
import { translateLocal, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { DesktopOverlayDock } from "./DesktopOverlayDock"
import { WindowControls } from "./components/window-controls"
import { DesktopDashboardScreen } from "./screens/Dashboard"
import { DesktopStartupErrorScreen } from "./screens/StartupError"

function DesktopContent() {
  const { isLoading, bootstrap } = useAppRuntime()

  if (isLoading) {
    return (
      <DesktopStartupFrame>
        <StartupLoadingScreen />
      </DesktopStartupFrame>
    )
  }
  const startupError = (
    <DesktopStartupFrame>
      <DesktopStartupErrorScreen />
    </DesktopStartupFrame>
  )
  if (!bootstrap) return startupError

  switch (bootstrap.phase) {
    case "startup_failed":
      return startupError
    case "ready":
      return <DesktopDashboardScreen />
  }
}

/** Draggable title bar with window controls for screens shown before the dashboard. */
function DesktopStartupFrame({ children }: { readonly children: ReactNode }) {
  return (
    <>
      <header
        data-tauri-drag-region=""
        className="fixed inset-x-0 top-0 z-50 flex h-10 items-center justify-end px-2 select-none"
      >
        <WindowControls />
      </header>
      {children}
    </>
  )
}

function DesktopAppShell() {
  const { locale } = useTranslation()

  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en"
    document.title = translateLocal("local.app.name", locale)
  }, [locale])

  return (
    <>
      <DesktopContent />
      <DesktopOverlayDock />
    </>
  )
}

export function DesktopApp() {
  return (
    <AppRuntimeProvider>
      <DesktopAppShell />
    </AppRuntimeProvider>
  )
}

export default DesktopApp
