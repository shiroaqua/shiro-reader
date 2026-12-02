import { LoaderCircle, Upload } from "lucide-react"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { useOptionalAppRuntime } from "@shiro/ui-shared/context/app-runtime-context"
import {
  pickAndEnqueueBooks,
  useBookImportState,
} from "@shiro/ui-shared/features/books/book-import-store"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"

export function ImportBookButton() {
  const { t } = useTranslation()
  const runtime = useOptionalAppRuntime()
  const bootstrap = runtime?.bootstrap ?? null
  const { pickerOpening } = useBookImportState()

  if (bootstrap?.canImportBooks === false) {
    return null
  }

  return (
    <Button
      type="button"
      size="sm"
      disabled={pickerOpening}
      aria-busy={pickerOpening}
      onClick={() => void pickAndEnqueueBooks()}
    >
      {pickerOpening ? (
        <LoaderCircle aria-hidden="true" className="animate-spin" />
      ) : (
        <Upload aria-hidden="true" />
      )}
      {t("local.book.import")}
    </Button>
  )
}
