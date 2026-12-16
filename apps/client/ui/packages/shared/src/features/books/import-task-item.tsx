import { memo } from "react"
import {
  CheckCircle2,
  CircleAlert,
  Clock,
  LoaderCircle,
  RotateCcw,
  X,
} from "lucide-react"
import type {
  ImportActiveStage,
  ImportTaskDto_Serialize as ImportTask,
} from "@shiro/ui-shared/api/bindings"
import { Button } from "@shiro/ui-shared/components/ui/button"
import {
  cancelImportTask,
  dismissImportTask,
  retryImportTask,
} from "@shiro/ui-shared/features/books/book-import-store"
import { formatByteSize, formatEtaSeconds } from "@shiro/ui-shared/lib/format"
import { useTranslation, type LocalTranslationKey } from "@shiro/ui-shared/lib/i18n"

const STAGE_LABEL_KEYS: Record<ImportActiveStage, LocalTranslationKey> = {
  staging: "local.import.stage.staging",
  finalizing: "local.import.stage.finalizing",
}

export const ImportTaskItem = memo(function ImportTaskItem({
  task,
}: {
  task: ImportTask
}) {
  const { t } = useTranslation()
  const { status } = task

  const progressText =
    status.state === "active"
      ? [
          `${t(STAGE_LABEL_KEYS[status.stage])} ${status.progressPercent}%`,
          status.speedBytesPerSec !== null
            ? `${formatByteSize(status.speedBytesPerSec)}/s`
            : null,
          status.etaSeconds !== null
            ? formatEtaSeconds(status.etaSeconds)
            : null,
        ]
          .filter((segment): segment is string => segment !== null)
          .join(" · ")
      : null

  return (
    <div
      data-import-task={task.id}
      className="flex flex-col gap-1.5 rounded-xl bg-muted p-2.5 text-xs"
    >
      <div className="flex items-start gap-2">
        <span className="mt-0.5 shrink-0" aria-hidden="true">
          {status.state === "queued" && (
            <Clock className="size-3.5 text-muted-foreground" />
          )}
          {status.state === "active" && (
            <LoaderCircle className="size-3.5 animate-spin text-foreground" />
          )}
          {status.state === "succeeded" && (
            <CheckCircle2 className="size-3.5 text-success" />
          )}
          {status.state === "failed" && (
            <CircleAlert className="size-3.5 text-destructive" />
          )}
        </span>

        <div className="min-w-0 flex-1">
          <p className="wrap-anywhere font-medium leading-snug text-foreground">
            {task.fileName}
          </p>
          {status.state === "queued" && (
            <p className="mt-0.5 text-2xs text-muted-foreground">
              {t("local.import.stage.queued")}
            </p>
          )}
          {status.state === "succeeded" && (
            <p className="mt-0.5 text-2xs text-success">
              {t("local.import.stage.succeeded")}
            </p>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-0.5">
          {(status.state === "queued" || status.state === "active") && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("local.import.task.cancel")}
              title={t("local.import.task.cancel")}
              onClick={() => void cancelImportTask(task.id)}
            >
              <X />
            </Button>
          )}
          {status.state === "succeeded" && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("local.import.task.dismiss")}
              title={t("local.import.task.dismiss")}
              onClick={() => void dismissImportTask(task.id)}
            >
              <X />
            </Button>
          )}
          {status.state === "failed" && (
            <>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t("local.import.task.retry")}
                title={t("local.import.task.retry")}
                onClick={() => void retryImportTask(task.id)}
              >
                <RotateCcw />
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t("local.import.task.dismiss")}
                title={t("local.import.task.dismiss")}
                onClick={() => void dismissImportTask(task.id)}
              >
                <X />
              </Button>
            </>
          )}
        </div>
      </div>

      {status.state === "active" && progressText !== null && (
        <div
          role="progressbar"
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={status.progressPercent}
          aria-label={task.fileName}
          className="relative h-5 w-full overflow-hidden rounded-full bg-primary/30"
        >
          <div
            className="h-full rounded-full bg-primary transition-[width] duration-150"
            style={{
              width: `${Math.min(100, Math.max(0, status.progressPercent))}%`,
            }}
          />
          <span className="absolute inset-0 flex items-center justify-center truncate px-2 text-2xs font-medium text-primary-foreground tabular-nums">
            {progressText}
          </span>
        </div>
      )}

      {status.state === "failed" && (
        <p className="wrap-anywhere text-2xs leading-snug text-destructive">
          {status.error.message}
        </p>
      )}
    </div>
  )
})
