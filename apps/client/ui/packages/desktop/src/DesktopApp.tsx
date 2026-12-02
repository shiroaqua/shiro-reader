import { useEffect } from "react"
import {
  AppRuntimeProvider,
  useAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { translateLocal, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { DesktopOverlayDock } from "./DesktopOverlayDock"
import { DesktopDashboardScreen } from "./screens/Dashboard"
import { DesktopStartupErrorScreen } from "./screens/StartupError"

function DesktopLoadingScreen() {
  const { t } = useTranslation()
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background">
      <div className="flex flex-col items-center gap-3">
        <div className="size-8 animate-spin rounded-full border-2 border-primary/20 border-t-primary" />
        <span className="text-sm text-muted-foreground">
          {t("local.common.loading")}
        </span>
      </div>
    </div>
  )
}

function DesktopContent() {
  const { isLoading, bootstrap } = useAppRuntime()

  if (isLoading) {
    return <DesktopLoadingScreen />
  }
  if (!bootstrap) return <DesktopStartupErrorScreen />

  switch (bootstrap.phase) {
    case "startup_failed":
      return <DesktopStartupErrorScreen />
    case "ready":
      return <DesktopDashboardScreen />
  }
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
