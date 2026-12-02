import { Dialog as DialogPrimitive } from "@base-ui/react/dialog"
import { isTauriRuntime } from "@shiro/ui-shared/api/tauri-bridge"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import {
  closeMobileImportPanel,
  useBookImportState,
} from "@shiro/ui-shared/features/books/book-import-store"
import { ImportPanelBody } from "@shiro/ui-shared/features/books/import-panel-body"
import { useBackHandler } from "@shiro/ui-shared/hooks/use-back-handler"
import { BACK_PRIORITY } from "@shiro/ui-shared/lib/back-navigation"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"

function isWithinErrorAlerts(target: EventTarget | null): boolean {
  return (
    target instanceof Element && target.closest("[data-error-alerts]") !== null
  )
}

export function MobileImportScreen() {
  const { t } = useTranslation()
  const runtime = useOptionalAppRuntime()
  const isTauri = runtime ? runtime.isTauri : isTauriRuntime()
  const bootstrap = runtime?.bootstrap ?? null
  const { importQueue, mobileOpen, optionsOpen } = useBookImportState()

  const shouldRender =
    (!isTauri ||
      (bootstrap?.canImportBooks === true && bootstrap.phase === "ready")) &&
    mobileOpen &&
    importQueue.visible

  useBackHandler(shouldRender, BACK_PRIORITY.importOverlay, () => {
    closeMobileImportPanel()
  })

  return (
    <DialogPrimitive.Root
      open={shouldRender}
      onOpenChange={(open, eventDetails) => {
        if (open) return
        if (
          eventDetails.reason === "outside-press" ||
          eventDetails.reason === "focus-out"
        ) {
          const event = eventDetails.event
          const relatedTarget =
            "relatedTarget" in event
              ? (event.relatedTarget as EventTarget | null)
              : null
          if (
            isWithinErrorAlerts(event.target) ||
            isWithinErrorAlerts(relatedTarget)
          ) {
            eventDetails.cancel()
            return
          }
        }
        closeMobileImportPanel()
      }}
    >
      <DialogPrimitive.Portal>
        <DialogPrimitive.Popup
          data-import-panel=""
          aria-label={t("local.import.panel.title")}
          className="fixed inset-0 z-[90] flex flex-col bg-background text-foreground outline-none"
        >
          <ImportPanelBody
            importQueue={importQueue}
            optionsOpen={optionsOpen}
            variant="fullscreen"
            dismissLabel={t("local.import.panel.close")}
            onDismiss={closeMobileImportPanel}
          />
        </DialogPrimitive.Popup>
      </DialogPrimitive.Portal>
    </DialogPrimitive.Root>
  )
}
