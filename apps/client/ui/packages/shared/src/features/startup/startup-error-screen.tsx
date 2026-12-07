import { useState } from "react"
import {
  AlertTriangle,
  FolderOpen,
  LoaderCircle,
  Power,
  RotateCcw,
} from "lucide-react"
import { BrandMark } from "@shiro/ui-shared/components/brand-mark"
import { Alert, AlertDescription, AlertTitle } from "@shiro/ui-shared/components/ui/alert"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { useTranslation, type Locale } from "@shiro/ui-shared/lib/i18n"

const LOCALE_OPTIONS: readonly ToggleGroupOption<Locale>[] = [
  { value: "zh", label: "中文" },
  { value: "en", label: "EN" },
]

export interface StartupErrorScreenProps {
  /**
   * Whether this platform offers a native folder picker to repair the library
   * root. The button is shown only when the host also reports
   * `canPickLibraryDir`.
   */
  readonly allowPickLibraryDir: boolean
}

/** Recovery screen shown when the local library fails to start. */
export function StartupErrorScreen({
  allowPickLibraryDir,
}: StartupErrorScreenProps) {
  const { t, locale } = useTranslation()
  const {
    bootstrap,
    changeLocale,
    exitApp,
    pickLibraryDir,
    repairLibraryRoot,
    resetCorruptedSettings,
    retryStartup,
  } = useAppRuntime()
  const [busy, setBusy] = useState(false)

  const diagnostic = bootstrap?.startupError
  const canPickDir =
    allowPickLibraryDir && (bootstrap?.canPickLibraryDir ?? false)
  const canResetSettings = diagnostic?.key === "client.config.invalid"

  const handleLocale = async (nextLocale: Locale) => {
    try {
      await changeLocale(nextLocale)
    } catch {
      // Host emits localized error event.
    }
  }

  const runBusy = async (action: () => Promise<unknown>) => {
    if (busy) return
    setBusy(true)
    try {
      await action()
    } catch {
      // Host emits localized error event; remain on recovery screen.
    } finally {
      setBusy(false)
    }
  }

  const handleRepairDir = () =>
    runBusy(async () => {
      const picked = await pickLibraryDir()
      if (picked) {
        await repairLibraryRoot(picked)
      }
    })

  const handleRetry = () => runBusy(retryStartup)

  const handleResetSettings = () => runBusy(resetCorruptedSettings)

  return (
    <div className="flex min-h-dvh items-center justify-center overflow-y-auto bg-background pt-[max(1rem,env(safe-area-inset-top))] pr-[max(1rem,env(safe-area-inset-right))] pb-[max(1rem,env(safe-area-inset-bottom))] pl-[max(1rem,env(safe-area-inset-left))]">
      <div className="flex w-full max-w-lg flex-col gap-6 rounded-2xl bg-card p-5 sm:p-6">
        <div className="flex items-start justify-between gap-3">
          <div className="flex min-w-0 items-start gap-3">
            <BrandMark className="size-10 rounded-xl" />
            <div className="grid min-w-0 gap-1">
              <h1 className="text-lg font-semibold tracking-tight text-foreground">
                {t("local.startup_error.title")}
              </h1>
              <p className="text-sm text-muted-foreground">
                {t("local.startup_error.subtitle")}
              </p>
            </div>
          </div>
          <ToggleGroup
            value={locale}
            onValueChange={(next) => void handleLocale(next)}
            options={LOCALE_OPTIONS}
            disabled={busy}
            aria-label={t("local.settings.language")}
            className="shrink-0"
            itemClassName="h-6 px-2 pointer-coarse:h-8"
          />
        </div>

        <Alert variant="destructive">
          <AlertTriangle />
          <AlertTitle>
            {diagnostic
              ? `${t("local.startup_error.code")}: ${diagnostic.code}`
              : t("local.common.error")}
          </AlertTitle>
          <AlertDescription className="space-y-2">
            <p>{diagnostic?.message ?? t("local.common.error.unknown")}</p>
            {diagnostic?.path && (
              <div className="text-xs">
                <span className="font-medium">
                  {t("local.startup_error.path")}:{" "}
                </span>
                <span className="font-mono break-all">{diagnostic.path}</span>
              </div>
            )}
            {diagnostic?.detail && (
              <details className="text-xs opacity-85">
                <summary className="cursor-pointer font-medium">
                  {t("local.startup_error.detail")}
                </summary>
                <pre className="mt-1 overflow-x-auto font-mono whitespace-pre-wrap">
                  {diagnostic.detail}
                </pre>
              </details>
            )}
          </AlertDescription>
        </Alert>

        <div className="flex flex-wrap gap-2">
          {canPickDir && (
            <Button
              type="button"
              onClick={() => void handleRepairDir()}
              disabled={busy}
            >
              {busy ? <LoaderCircle className="animate-spin" /> : <FolderOpen />}
              {t("local.startup_error.choose_dir")}
            </Button>
          )}

          {canResetSettings && (
            <Button
              type="button"
              variant="secondary"
              onClick={() => void handleResetSettings()}
              disabled={busy}
            >
              {t("local.startup_error.reset_settings")}
            </Button>
          )}

          <Button
            type="button"
            variant="soft"
            onClick={() => void handleRetry()}
            disabled={busy}
          >
            <RotateCcw />
            {t("local.startup_error.retry")}
          </Button>

          <Button
            type="button"
            variant="destructive"
            className="ml-auto"
            onClick={() => void exitApp()}
          >
            <Power />
            {t("local.startup_error.exit")}
          </Button>
        </div>
      </div>
    </div>
  )
}
