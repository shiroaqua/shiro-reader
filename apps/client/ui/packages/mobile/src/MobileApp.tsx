import { useEffect } from "react"
import {
  AppRuntimeProvider,
  useAppRuntime,
} from "@shiro/ui-shared/context/app-runtime-context"
import { translateLocal, useTranslation } from "@shiro/ui-shared/lib/i18n"
import { MobileOverlayHost } from "./MobileOverlayHost"
import { useAndroidBackButton } from "./hooks/use-android-back-button"
import { MobileDashboardScreen } from "./screens/Dashboard"
import { MobileStartupErrorScreen } from "./screens/StartupError"

function MobileLoadingScreen() {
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

function MobileContent() {
  const { isLoading, bootstrap } = useAppRuntime()

  if (isLoading) {
    return <MobileLoadingScreen />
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
