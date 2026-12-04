import { createPortal } from "react-dom"
import { ApiErrorAlerts } from "@shiro/ui-shared/components/api-error-alerts"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { useImportPanelState } from "@shiro/ui-shared/features/books/book-import-store"
import { ImportPanel } from "./components/import-panel"

export function DesktopOverlayDock() {
  const runtime = useOptionalAppRuntime()
  const bootstrap = runtime?.bootstrap ?? null

  const canImportBooks =
    bootstrap?.canImportBooks === true && bootstrap.phase === "ready"

  useImportPanelState(canImportBooks)

  return createPortal(
    <div
      data-floating-dock=""
      className="pointer-events-none fixed right-4 bottom-4 z-[100] flex max-h-[calc(100dvh-2rem)] w-max max-w-[calc(100vw-2rem)] flex-col items-end gap-3"
    >
      <ApiErrorAlerts />
      <ImportPanel />
    </div>,
    document.body
  )
}
