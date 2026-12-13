import { useEffect } from "react"
import { AppRuntimeProvider } from "@shiro/ui-shared/context/app-runtime-context"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"
import { DesktopReaderChrome } from "./DesktopReaderChrome"

export interface DesktopReaderAppProps {
  readonly windowId: string
}

function isReaderDomainRustError(event: RustErrorEvent): boolean {
  return (
    event.key.startsWith("client.reader.") ||
    event.key.startsWith("reader.") ||
    event.key.startsWith("font.") ||
    event.key.startsWith("cover.") ||
    event.key.startsWith("cas.") ||
    event.key.startsWith("sync.adjudication.") ||
    event.key.startsWith("library.bookmark.") ||
    event.key.startsWith("library.highlight.") ||
    (event.code >= 2300 && event.code < 2500) ||
    (event.code >= 3000 && event.code < 4000) ||
    (event.code >= 4000 && event.code < 4200)
  )
}

export function DesktopReaderApp({ windowId }: DesktopReaderAppProps) {
  const { locale } = useTranslation()

  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en"
  }, [locale])

  return (
    <AppRuntimeProvider
      replayBuffered={false}
      listenGlobalErrors={true}
      errorFilter={isReaderDomainRustError}
    >
      <DesktopReaderChrome windowId={windowId} />
    </AppRuntimeProvider>
  )
}
