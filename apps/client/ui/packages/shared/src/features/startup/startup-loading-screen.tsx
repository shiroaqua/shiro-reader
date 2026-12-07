import { LoaderCircle } from "lucide-react"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"

/** Full-screen placeholder shown while the app runtime bootstraps. */
export function StartupLoadingScreen() {
  const { t } = useTranslation()
  return (
    <div className="flex min-h-dvh items-center justify-center bg-background">
      <div className="flex flex-col items-center gap-3">
        <LoaderCircle
          aria-hidden="true"
          className="size-7 animate-spin text-accent-foreground"
        />
        <span className="text-sm text-muted-foreground">
          {t("local.common.loading")}
        </span>
      </div>
    </div>
  )
}
