import { Suspense, lazy, useEffect, useRef } from "react"
import { createPortal } from "react-dom"
import type {
  BootstrapStateDto_Serialize as BootstrapState,
} from "@shiro/ui-shared/api/bindings"
import { ApiErrorAlerts } from "@shiro/ui-shared/components/api-error-alerts"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import { useImportPanelState } from "@shiro/ui-shared/features/books/book-import-store"
import {
  mobileReaderStore,
  useMobileReaderStore,
} from "./reader/mobile-reader-store"
import { MobileImportScreen } from "./screens/ImportScreen"

const LazyMobileReaderOverlay = lazy(() =>
  import("./reader/MobileReaderOverlay").then((mod) => ({
    default: mod.MobileReaderOverlay,
  }))
)

export function MobileOverlayHost() {
  const runtime = useOptionalAppRuntime()
  const bootstrap = runtime?.bootstrap ?? null
  const readerState = useMobileReaderStore()

  const prevPhaseRef = useRef<BootstrapState["phase"] | null>(null)

  useEffect(() => {
    const nextPhase = bootstrap?.phase ?? null
    const leavingReady =
      prevPhaseRef.current === "ready" && nextPhase !== "ready"

    if (leavingReady) {
      mobileReaderStore.closeAllTabs()
    }

    prevPhaseRef.current = nextPhase
  }, [bootstrap?.phase])

  const canImportBooks =
    bootstrap?.canImportBooks === true && bootstrap.phase === "ready"

  useImportPanelState(canImportBooks)

  const shouldMountReader = readerState.isOpen || readerState.tabs.length > 0

  return (
    <>
      {shouldMountReader && (
        <Suspense fallback={null}>
          <LazyMobileReaderOverlay />
        </Suspense>
      )}
      <MobileImportScreen />
      {createPortal(
        <div
          data-floating-dock=""
          style={{
            bottom:
              "calc(1rem + var(--shiro-safe-bottom, env(safe-area-inset-bottom, 0px)))",
          }}
          className="pointer-events-none fixed right-4 z-[100] flex max-h-[calc(100dvh-2rem)] w-max max-w-[calc(100vw-2rem)] flex-col items-end gap-3"
        >
          <ApiErrorAlerts />
        </div>,
        document.body
      )}
    </>
  )
}
