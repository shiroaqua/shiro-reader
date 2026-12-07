import { useEffect } from "react"
import {
  AppRuntimeProvider,
  useAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { StartupLoadingScreen } from "@shiro/ui-shared/features/startup/startup-loading-screen"
import { translateLocal, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { MobileOverlayHost } from "./MobileOverlayHost"
import { useAndroidBackButton } from "./hooks/use-android-back-button"
import { MobileDashboardScreen } from "./screens/Dashboard"
import { MobileStartupErrorScreen } from "./screens/StartupError"

function MobileContent() {
  const { isLoading, bootstrap } = useAppRuntime()

  if (isLoading) {
    return <StartupLoadingScreen />
  }
  if (!bootstrap) return <MobileStartupErrorScreen />

  switch (bootstrap.phase) {
    case "startup_failed":
      return <MobileStartupErrorScreen />
    case "ready":
      return <MobileDashboardScreen />
  }
}

function MobileAppShell() {
  const { locale } = useTranslation()
  useAndroidBackButton()

  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en"
    document.title = translateLocal("local.app.name", locale)
  }, [locale])

  return (
    <>
      <MobileContent />
      <MobileOverlayHost />
    </>
  )
}

export function MobileApp() {
  return (
    <AppRuntimeProvider>
      <MobileAppShell />
    </AppRuntimeProvider>
  )
}

export default MobileApp
