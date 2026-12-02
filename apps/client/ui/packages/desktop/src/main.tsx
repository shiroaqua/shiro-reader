import { StrictMode, Suspense, lazy } from "react"
import { createRoot, type Root } from "react-dom/client"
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

export function resolveReaderWindowId(
  search: string | undefined = typeof window !== "undefined"
    ? window.location.search
    : undefined
): string | null {
  if (search === undefined) return null
  const params = new URLSearchParams(search)
  if (params.get("window") !== "reader") return null
  const windowId = params.get("windowId")?.trim()
  return windowId && windowId.length > 0 ? windowId : null
}

export function resolveInitialLocale(
  search: string | undefined = typeof window !== "undefined"
    ? window.location.search
    : undefined
): Locale | null {
  if (search === undefined) return null
  const locale = new URLSearchParams(search).get("locale")
  return locale === "zh" || locale === "en" ? locale : null
}

export function renderDesktopEntrypoint(
  rootElement: HTMLElement | null = typeof document !== "undefined"
    ? document.getElementById("root")
    : null
): Root | null {
  if (!rootElement) return null
  const initialLocale = resolveInitialLocale()
  if (initialLocale) {
    setAppLocaleOverride(initialLocale)
  }
  const readerWindowId = resolveReaderWindowId()
  const root = createRoot(rootElement)
  root.render(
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
  return root
}

renderDesktopEntrypoint()
