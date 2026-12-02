import { isTauriRuntime } from "@shiro/ui-shared/api/tauri-bridge"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import {
  setImportPanelExpanded,
  useBookImportState,
} from "@shiro/ui-shared/features/books/book-import-store"
import { ImportPanelBody } from "@shiro/ui-shared/features/books/import-panel-body"
import { ImportPanelMinimizedButton } from "./import-panel-fab"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"

export function ImportPanel() {
  const { t } = useTranslation()
  const runtime = useOptionalAppRuntime()
  const isTauri = runtime ? runtime.isTauri : isTauriRuntime()
  const bootstrap = runtime?.bootstrap ?? null
  const { importQueue, expanded, optionsOpen } = useBookImportState()

  const shouldRender =
    (!isTauri ||
      (bootstrap?.canImportBooks === true && bootstrap.phase === "ready")) &&
    importQueue.visible

  if (!shouldRender) return null

  return (
    <div data-import-panel="" className="pointer-events-auto shrink-0">
      {!expanded ? (
        <ImportPanelMinimizedButton
          remaining={importQueue.stats.remaining}
          failed={importQueue.stats.failed}
          label={t("local.import.panel.expand")}
          onExpand={() => setImportPanelExpanded(true)}
        />
      ) : (
        <ImportPanelBody
          importQueue={importQueue}
          optionsOpen={optionsOpen}
          variant="floating"
          dismissLabel={t("local.import.panel.minimize")}
          onDismiss={() => setImportPanelExpanded(false)}
        />
      )}
    </div>
  )
}
