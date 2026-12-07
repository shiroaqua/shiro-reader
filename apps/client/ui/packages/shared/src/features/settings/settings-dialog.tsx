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
import { Field } from "@shiro/ui-shared/components/ui/label"
import {
  ToggleGroup,
  type ToggleGroupOption,
} from "@shiro/ui-shared/components/ui/toggle-group"
import { useAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { isMobilePlatform } from "@shiro/ui-shared/hooks/use-mobile"
import { useTranslation, type Locale } from "@shiro/ui-shared/lib/i18n"
import { APP_THEME_LABEL_KEYS, APP_THEMES, type AppTheme } from "@shiro/ui-shared/lib/theme"
import { cn } from "cn"

const LOCALE_OPTIONS: readonly ToggleGroupOption<Locale>[] = [
  { value: "zh", label: "简体中文" },
  { value: "en", label: "English" },
]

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
  const localeLabelId = useId()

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

      <div className="flex flex-col gap-5 py-1">
        {bootstrap.pendingRestart && (
          <Alert>
            <AlertCircle />
            <AlertDescription className="flex flex-wrap items-center justify-between gap-2">
              <span>{t("local.settings.pending_restart")}</span>
              <Button
                type="button"
                size="xs"
                variant="secondary"
                onClick={() => void exitApp()}
              >
                <Power />
                {t("local.settings.exit_to_restart")}
              </Button>
            </AlertDescription>
          </Alert>
        )}

        <Field>
          <span id={localeLabelId} className="text-sm font-medium">
            {t("local.settings.language")}
          </span>
          <ToggleGroup<Locale>
            aria-labelledby={localeLabelId}
            value={locale}
            onValueChange={(next) => void handleLocale(next)}
            options={LOCALE_OPTIONS}
            size="default"
          />
        </Field>

        <Field>
          <span id={themeLabelId} className="text-sm font-medium">
            {t("local.settings.theme")}
          </span>
          <div
            role="radiogroup"
            aria-labelledby={themeLabelId}
            className="grid grid-cols-5 gap-1"
          >
            {APP_THEMES.map((option) => {
              const selected = option === bootstrap.theme
              return (
                <Button
                  key={option}
                  type="button"
                  variant="ghost"
                  role="radio"
                  aria-checked={selected}
                  data-theme={option}
                  disabled={saving}
                  onClick={() => void handleTheme(option)}
                  className="h-auto min-w-0 flex-col gap-1.5 px-1 py-2 text-xs font-normal"
                >
                  <span
                    aria-hidden="true"
                    className={cn(
                      "flex size-8 items-center justify-center rounded-full bg-primary text-primary-foreground transition-shadow",
                      selected && "ring-2 ring-primary ring-offset-2 ring-offset-popover"
                    )}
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
                </Button>
              )
            })}
          </div>
        </Field>

        {/* Local library directory (desktop only) */}
        {canPickDir && (
          <Field>
            <span className="text-sm font-medium">
              {t("local.settings.library_dir")}
            </span>
            <div className="rounded-lg bg-muted px-3 py-2 text-xs break-all text-muted-foreground">
              {libraryRootDraft || bootstrap.defaultLibraryRoot}
            </div>
            <div className="flex flex-wrap gap-2">
              <Button
                type="button"
                size="xs"
                variant="secondary"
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
          </Field>
        )}
      </div>

      {showFooter && (
        <DialogFooter>
          {showCloseButton && (
            <DialogClose
              render={
                <Button
                  type="button"
                  variant="soft"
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
