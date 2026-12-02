import { StrictMode, Suspense, lazy } from "react"
import { createRoot } from "react-dom/client"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { ErrorBoundary } from "@shiro/ui-shared/components/error-boundary"
import "./index.css"

const LazyMobileApp = lazy(() => import("./MobileApp.tsx"))

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      refetchOnWindowFocus: false,
      retry: false,
    },
  },
})

function render() {
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <QueryClientProvider client={queryClient}>
          <Suspense fallback={null}>
            <LazyMobileApp />
          </Suspense>
        </QueryClientProvider>
      </ErrorBoundary>
    </StrictMode>
  )
}

render()
