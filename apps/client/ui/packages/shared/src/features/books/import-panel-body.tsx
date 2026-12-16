import { useId, useState } from "react"
import { Ban, ChevronDown, Inbox, ListX, Settings, Trash2, X } from "lucide-react"
import type {
  ImportPanelSnapshotDto_Serialize as ImportPanelSnapshot,
} from "@shiro/ui-shared/api/bindings"
import { Button } from "@shiro/ui-shared/components/ui/button"
import { Input } from "@shiro/ui-shared/components/ui/input"
import { Label } from "@shiro/ui-shared/components/ui/label"
import {
  cancelAllImports,
  clearCompletedImports,
  dismissImportErrors,
  setImportConcurrency,
  toggleImportOptions,
} from "@shiro/ui-shared/features/books/book-import-store"
import { ImportTaskItem } from "@shiro/ui-shared/features/books/import-task-item"
import { useTranslation } from "@shiro/ui-shared/lib/i18n"

const MAX_RENDERED_TASKS = 100

function parseStrictPositiveInt(raw: string): number | null {
  const trimmed = raw.trim()
  if (!/^\d+$/.test(trimmed)) return null
  const parsed = Number(trimmed)
  return Number.isSafeInteger(parsed) ? parsed : null
}

export function ImportPanelBody({
  importQueue,
  optionsOpen,
  variant,
  dismissLabel,
  onDismiss,
}: {
  importQueue: ImportPanelSnapshot
  optionsOpen: boolean
  variant: "floating" | "fullscreen"
  dismissLabel: string
  onDismiss: () => void
}) {
  const { t } = useTranslation()
  const concurrencyInputId = useId()
  const [draftConcurrency, setDraftConcurrency] = useState<string | null>(null)

  const processed = Math.max(
    0,
    importQueue.stats.total - importQueue.stats.remaining
  )
  const hasTasks = importQueue.stats.total > 0
  const hasSucceededTasks = importQueue.tasks.some(
    (task) => task.status.state === "succeeded"
  )
  const canClearCompleted =
    importQueue.stats.remaining === 0 && hasSucceededTasks
  const visibleTasks = importQueue.tasks.slice(0, MAX_RENDERED_TASKS)
  const hiddenCount = Math.max(0, importQueue.tasks.length - MAX_RENDERED_TASKS)
  const concurrencyValue =
    optionsOpen && draftConcurrency !== null
      ? draftConcurrency
      : String(importQueue.concurrency)

  const commitConcurrency = (raw: string) => {
    setDraftConcurrency(null)
    const parsed = parseStrictPositiveInt(raw)
    if (parsed === null) return
    const clamped = Math.min(16, Math.max(1, parsed))
    if (clamped !== importQueue.concurrency) void setImportConcurrency(clamped)
  }

  return (
    <section
      aria-label={t("local.import.panel.title")}
      className={
        variant === "fullscreen"
          ? "flex h-full min-h-0 w-full flex-col bg-background text-foreground"
          : "flex w-84 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-2xl bg-popover text-popover-foreground shadow-overlay"
      }
    >
      <header
        className={
          variant === "fullscreen"
            ? "flex items-start justify-between gap-2 border-b px-4 py-3"
            : "flex items-start justify-between gap-2 border-b px-3 py-2.5"
        }
      >
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h2 className="truncate text-sm font-semibold">
              {t("local.import.panel.title")}
            </h2>
            {hasTasks && (
              <span className="text-xs text-muted-foreground tabular-nums">
                {t("local.import.panel.progress_summary")
                  .replace("{done}", String(processed))
                  .replace("{total}", String(importQueue.stats.total))}
              </span>
            )}
          </div>
          {hasTasks && (
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2.5 text-2xs text-muted-foreground tabular-nums">
              <span>
                {t("local.import.panel.stat_succeeded").replace(
                  "{count}",
                  String(importQueue.stats.succeeded)
                )}
              </span>
              {importQueue.stats.failed > 0 && (
                <span className="font-medium text-destructive">
                  {t("local.import.panel.stat_failed").replace(
                    "{count}",
                    String(importQueue.stats.failed)
                  )}
                </span>
              )}
            </div>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          <Button
            type="button"
            variant={optionsOpen ? "secondary" : "ghost"}
            size="icon-xs"
            aria-label={t("local.import.panel.settings")}
            title={t("local.import.panel.settings")}
            aria-expanded={optionsOpen}
            onClick={() => {
              setDraftConcurrency(null)
              toggleImportOptions()
            }}
          >
            <Settings />
          </Button>
          {importQueue.hasDismissibleErrors && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("local.import.panel.clear_errors")}
              title={t("local.import.panel.clear_errors")}
              onClick={() => void dismissImportErrors()}
            >
              <Trash2 />
            </Button>
          )}
          {canClearCompleted && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("local.import.panel.clear_completed")}
              title={t("local.import.panel.clear_completed")}
              onClick={() => void clearCompletedImports()}
            >
              <ListX />
            </Button>
          )}
          {importQueue.stats.remaining > 0 && (
            <Button
              type="button"
              variant="ghost"
              size="icon-xs"
              aria-label={t("local.import.panel.cancel_all")}
              title={t("local.import.panel.cancel_all")}
              onClick={() => void cancelAllImports()}
            >
              <Ban />
            </Button>
          )}
          <Button
            type="button"
            variant="ghost"
            size="icon-xs"
            aria-label={dismissLabel}
            title={dismissLabel}
            onClick={onDismiss}
          >
            {variant === "fullscreen" ? <X /> : <ChevronDown />}
          </Button>
        </div>
      </header>

      {optionsOpen && (
        <div
          className={
            variant === "fullscreen"
              ? "mx-3 mt-3 flex items-center justify-between gap-3 rounded-xl bg-muted px-3 py-2.5 text-xs"
              : "mx-2.5 mt-2.5 flex items-center justify-between gap-3 rounded-xl bg-muted px-3 py-2 text-xs"
          }
        >
          <Label
            htmlFor={concurrencyInputId}
            className="flex-col items-start gap-0 text-xs"
          >
            <span className="font-medium text-foreground">
              {t("local.import.panel.concurrency")}
            </span>
            <span className="text-2xs font-normal text-muted-foreground">
              {t("local.import.panel.concurrency_hint")}
            </span>
          </Label>
          <Input
            id={concurrencyInputId}
            type="text"
            inputMode="numeric"
            value={concurrencyValue}
            onChange={(e) => {
              const raw = e.target.value
              setDraftConcurrency(raw)
              const parsed = parseStrictPositiveInt(raw)
              if (parsed !== null && parsed >= 1 && parsed <= 16) {
                if (parsed !== importQueue.concurrency) {
                  void setImportConcurrency(parsed)
                }
              }
            }}
            onBlur={() => commitConcurrency(concurrencyValue)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitConcurrency(concurrencyValue)
              if (e.key === "Escape") setDraftConcurrency(null)
            }}
            className="h-7 w-16 bg-card text-center text-xs tabular-nums"
          />
        </div>
      )}

      <div
        className={
          variant === "fullscreen"
            ? "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-3"
            : "flex max-h-72 flex-col gap-2 overflow-y-auto p-2.5"
        }
      >
        {visibleTasks.length === 0 ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-2 py-8 text-center text-muted-foreground">
            <Inbox aria-hidden="true" className="size-10 opacity-40" />
            <p className="text-sm">{t("local.import.panel.empty")}</p>
          </div>
        ) : (
          <>
            {visibleTasks.map((task) => (
              <ImportTaskItem key={task.id} task={task} />
            ))}
            {hiddenCount > 0 && (
              <p className="py-1 text-center text-2xs text-muted-foreground tabular-nums">
                {t("local.import.panel.more_queued").replace(
                  "{count}",
                  String(hiddenCount)
                )}
              </p>
            )}
          </>
        )}
      </div>
    </section>
  )
}
