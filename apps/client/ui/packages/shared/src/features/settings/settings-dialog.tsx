import { useId, useState } from "react"
import {
  AlertCircle,
  Check,
  FolderOpen,
  LoaderCircle,
  Power,
} from "lucide-react"
import { Alert, AlertDescription } from "@shiro/ui-shared/components/ui/alert"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@shiro/ui-shared/components/ui/dialog"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useTranslation, type Locale } from "@shiro/ui-shared/lib/i18n"
import { APP_THEME_LABEL_KEYS, APP_THEMES, type AppTheme } from "@shiro/ui-shared/lib/theme"
import { cn } from "cn"

export function SettingsDialog({
  open,
  onOpenChange,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
}) {
  const { bootstrap } = useAppRuntime()
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90dvh] overflow-y-auto sm:max-w-lg">
        {open && bootstrap && (
          <SettingsForm
            key={bootstrap.configuredLibraryRoot}
            onClose={() => onOpenChange(false)}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

function SettingsForm({ onClose }: { onClose: () => void }) {
  const { t, locale } = useTranslation()
  const {
    bootstrap,
    changeLocale,
    changeTheme,
    updateSettings,
    pickLibraryDir,
    exitApp,
  } = useAppRuntime()
  const themeLabelId = useId()

  const [libraryRootDraft, setLibraryRootDraft] = useState(
    bootstrap?.configuredLibraryRoot ?? ""
  )
  const [saving, setSaving] = useState(false)

  if (!bootstrap) return null

  const isMobile = isMobilePlatform()
  const showCloseButton = !isMobile
  const canPickDir = bootstrap.canPickLibraryDir
  const showFooter = showCloseButton || canPickDir

  const isDirty =
    canPickDir && libraryRootDraft.trim() !== bootstrap.configuredLibraryRoot

  const handleLocale = async (nextLocale: Locale) => {
    try {
      await changeLocale(nextLocale)
    } catch {
      // Host emits localized error event.
    }
  }

  const handleTheme = async (nextTheme: AppTheme) => {
    if (nextTheme === bootstrap.theme) return
    try {
      await changeTheme(nextTheme)
    } catch {
      // Host emits localized error event.
    }
  }

  const handlePickDir = async () => {
    try {
      const picked = await pickLibraryDir()
      if (picked) setLibraryRootDraft(picked)
    } catch {
      // Host emits localized error event.
    }
  }

  const handleSave = async () => {
    if (saving || !canPickDir) return
    setSaving(true)
    try {
      await updateSettings({
        locale: null,
        localLibraryRoot:
          libraryRootDraft.trim() === bootstrap.defaultLibraryRoot
            ? ""
            : libraryRootDraft.trim(),
      })
    } catch {
      // Host emits localized error event; preserve user drafts.
    } finally {
      setSaving(false)
    }
  }

  return (
    <>
      <DialogHeader>
        <DialogTitle>{t("local.settings.title")}</DialogTitle>
      </DialogHeader>

      <div className="space-y-4 py-1">
        {bootstrap.pendingRestart && (
          <Alert>
            <AlertCircle />
            <AlertDescription className="flex flex-wrap items-center justify-between gap-2">
              <span>{t("local.settings.pending_restart")}</span>
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => void exitApp()}
              >
                <Power />
                {t("local.settings.exit_to_restart")}
              </Button>
            </AlertDescription>
          </Alert>
        )}

        {/* Language */}
        <div className="space-y-1.5">
          <span className="block text-sm font-medium">
            {t("local.settings.language")}
          </span>
          <div className="grid grid-cols-2 gap-2">
            <Button
              type="button"
              size="sm"
              variant={locale === "zh" ? "default" : "outline"}
              onClick={() => void handleLocale("zh")}
            >
              简体中文
            </Button>
            <Button
              type="button"
              size="sm"
              variant={locale === "en" ? "default" : "outline"}
              onClick={() => void handleLocale("en")}
            >
              English
            </Button>
          </div>
        </div>

        {/* Color theme */}
        <div className="space-y-1.5 border-t pt-3">
          <span id={themeLabelId} className="block text-sm font-medium">
            {t("local.settings.theme")}
          </span>
          <div
            role="radiogroup"
            aria-labelledby={themeLabelId}
            className="grid grid-cols-5 gap-2"
          >
            {APP_THEMES.map((option) => {
              const selected = option === bootstrap.theme
              return (
                <button
                  key={option}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  data-theme={option}
                  disabled={saving}
                  onClick={() => void handleTheme(option)}
                  className={cn(
                    "flex min-w-0 flex-col items-center gap-1.5 rounded-md border bg-card px-1 py-2 text-xs transition-colors outline-none focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 disabled:opacity-50",
                    selected
                      ? "border-primary ring-1 ring-primary"
                      : "hover:bg-muted/60"
                  )}
                >
                  <span
                    aria-hidden="true"
                    className="flex size-7 items-center justify-center rounded-full bg-primary text-primary-foreground ring-1 ring-border"
                  >
                    {selected && <Check className="size-4" />}
                  </span>
                  <span
                    className={cn(
                      "max-w-full truncate",
                      selected
                        ? "font-medium text-foreground"
                        : "text-muted-foreground"
                    )}
                  >
                    {t(APP_THEME_LABEL_KEYS[option])}
                  </span>
                </button>
              )
            })}
          </div>
        </div>

        {/* Local library directory (desktop only) */}
        {canPickDir && (
          <div className="space-y-2 border-t pt-3">
            <span className="block text-sm font-medium">
              {t("local.settings.library_dir")}
            </span>
            <div className="rounded-md border bg-muted/40 px-2.5 py-1.5 text-xs break-all">
              {libraryRootDraft || bootstrap.defaultLibraryRoot}
            </div>
            <div className="flex flex-wrap gap-2">
              <Button
                type="button"
                size="xs"
                variant="outline"
                onClick={() => void handlePickDir()}
                disabled={saving}
              >
                <FolderOpen />
                {t("local.settings.pick_dir")}
              </Button>
              {libraryRootDraft !== bootstrap.defaultLibraryRoot && (
                <Button
                  type="button"
                  size="xs"
                  variant="ghost"
                  onClick={() =>
                    setLibraryRootDraft(bootstrap.defaultLibraryRoot)
                  }
                  disabled={saving}
                >
                  {t("local.settings.reset_dir")}
                </Button>
              )}
            </div>
          </div>
        )}
      </div>

      {showFooter && (
        <DialogFooter>
          {showCloseButton && (
            <DialogClose
              render={
                <Button
                  type="button"
                  variant="outline"
                  onClick={onClose}
                  disabled={saving}
                />
              }
            >
              {t("local.common.close")}
            </DialogClose>
          )}
          {canPickDir && (
            <Button
              type="button"
              onClick={() => void handleSave()}
              disabled={saving || !isDirty}
            >
              {saving && <LoaderCircle className="animate-spin" />}
              {saving ? t("local.settings.saving") : t("local.settings.save")}
            </Button>
          )}
        </DialogFooter>
      )}
    </>
  )
}
