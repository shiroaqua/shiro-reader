import { StrictMode, Suspense, lazy } from "react"
import { createRoot } from "react-dom/client"
import { ErrorBoundary } from "@shiro/ui-shared/components/error-boundary"
import "./index.css"

const LazyMobileApp = lazy(() => import("./MobileApp.tsx"))

function render() {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <Suspense fallback={null}>
          <LazyMobileApp />
        </Suspense>
      </ErrorBoundary>
    </StrictMode>
  )
}

render()
