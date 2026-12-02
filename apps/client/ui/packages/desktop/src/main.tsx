import { StrictMode, Suspense, lazy } from "react"
import { createRoot } from "react-dom/client"
import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { ErrorBoundary } from "@shiro/ui-shared/components/error-boundary"
import { setAppLocaleOverride, type Locale } from "@shiro/ui-shared/lib/i18n"
import "./index.css"

const LazyDesktopApp = lazy(() => import("./DesktopApp.tsx"))

const LazyDesktopReaderApp = lazy(() =>
  import("./reader/DesktopReaderApp.tsx").then((mod) => ({
    default: mod.DesktopReaderApp,
  }))
)

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 30_000,
      refetchOnWindowFocus: false,
      retry: false,
    },
  },
})

function resolveReaderWindowId(): string | null {
  if (typeof window === "undefined") return null
  const params = new URLSearchParams(window.location.search)
  if (params.get("window") !== "reader") return null
  const windowId = params.get("windowId")?.trim()
  return windowId && windowId.length > 0 ? windowId : null
}

function resolveInitialLocale(): Locale | null {
  if (typeof window === "undefined") return null
  const locale = new URLSearchParams(window.location.search).get("locale")
  return locale === "zh" || locale === "en" ? locale : null
}

function render() {
  const initialLocale = resolveInitialLocale()
  if (initialLocale) {
    setAppLocaleOverride(initialLocale)
  }
  const readerWindowId = resolveReaderWindowId()
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <ErrorBoundary>
        <QueryClientProvider client={queryClient}>
          <Suspense fallback={null}>
            {readerWindowId ? (
              <LazyDesktopReaderApp windowId={readerWindowId} />
            ) : (
              <LazyDesktopApp />
            )}
          </Suspense>
        </QueryClientProvider>
      </ErrorBoundary>
    </StrictMode>
  )
}

render()
