import { invoke, isTauri } from "@tauri-apps/api/core"
import { listen, type UnlistenFn } from "@tauri-apps/api/event"
import { notifyLocalError, type RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import type { AppTheme } from "@shiro/ui-shared/lib/theme"
import type {
  Book,
  BookMetadata,
  EditableBookMetadata,
  BookTag,
  Tag,
  TagDefinitionInput,
  TagTreeNode,
  TrashedBook,
  UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"

export const RUST_ERROR_EVENT = "shiro://error"
export const RUST_RUNTIME_STATE_EVENT = "shiro://runtime-state"
export const RUST_IMPORT_STATE_EVENT = "shiro://import-state"
export const RUST_IMPORT_OPEN_UI_EVENT = "shiro://import-open-ui"

export type StartupPhase = "ready" | "startup_failed"

export interface CommandErrorPayload {
  operationId: string
  errorId: string
  code: number
  key: string
  itemId: string | null
}

export interface StartupDiagnostic {
  errorId: string
  code: number
  key: string
  message: string
  detail: string | null
  path: string | null
}

export interface BootstrapState {
  phase: StartupPhase
  pendingRestart: boolean
  locale: Locale
  theme: AppTheme
  configuredLibraryRoot: string
  defaultLibraryRoot: string
  canPickLibraryDir: boolean
  canImportBooks: boolean
  coverUrlBase: string
  startupError: StartupDiagnostic | null
  bufferedErrors: RustErrorEvent[]
}

export interface UpdateSettingsRequest {
  locale: Locale | null
  localLibraryRoot: string | null
}

export interface RestoreBooksItemResult {
  bookId: string
  restored: boolean
  error: CommandErrorPayload | null
}

export interface RestoreBooksResult {
  operationId: string
  restoredIds: string[]
  failed: RestoreBooksItemResult[]
  skippedIds: string[]
}

export type ImportActiveStage = "staging" | "finalizing"

export type ImportTaskStatus =
  | { state: "queued" }
  | {
      state: "active"
      stage: ImportActiveStage
      progressPercent: number
      bytesProcessed: number
      totalBytes: number | null
      speedBytesPerSec: number | null
      etaSeconds: number | null
    }
  | {
      state: "succeeded"
      bookId: string
      title: string
    }
  | {
      state: "failed"
      error: RustErrorEvent
    }

export interface ImportTask {
  id: number
  fileName: string
  status: ImportTaskStatus
}

export interface ImportSessionStats {
  total: number
  remaining: number
  active: number
  succeeded: number
  failed: number
}

export interface ImportPanelSnapshot {
  revision: number
  visible: boolean
  concurrency: number
  completedCounter: number
  stats: ImportSessionStats
  hasDismissibleErrors: boolean
  tasks: ImportTask[]
}

let activeCoverUrlBase = "shiro-cover://localhost/book/"

export function isTauriRuntime(): boolean {
  return isTauri()
}

export function setCoverUrlBase(urlBase: string) {
  if (urlBase.trim().length > 0) {
    activeCoverUrlBase = urlBase.endsWith("/") ? urlBase : `${urlBase}/`
  }
}

export function getBookCoverProtocolUrl(bookId: string): string {
  return `${activeCoverUrlBase}${encodeURIComponent(bookId)}`
}

export function isCommandErrorPayload(
  value: unknown
): value is CommandErrorPayload {
  if (typeof value !== "object" || value === null) return false
  const record = value as Record<string, unknown>
  return (
    typeof record["operationId"] === "string" &&
    typeof record["errorId"] === "string" &&
    typeof record["code"] === "number" &&
    typeof record["key"] === "string" &&
    (record["itemId"] === null || typeof record["itemId"] === "string")
  )
}

export class CommandError extends Error {
  readonly payload: CommandErrorPayload

  constructor(payload: CommandErrorPayload) {
    super(payload.key)
    this.name = "CommandError"
    this.payload = payload
  }
}

async function invokeTauri<T>(
  command: string,
  args?: Record<string, unknown>
): Promise<T> {
  try {
    return await invoke<T>(command, args)
  } catch (error) {
    if (isCommandErrorPayload(error)) {
      throw new CommandError(error)
    }
    notifyLocalError("local.common.error.unknown")
    throw error
  }
}

export function listenRustErrors(
  handler: (event: RustErrorEvent) => void
): Promise<UnlistenFn> {
  return listen<RustErrorEvent>(RUST_ERROR_EVENT, (event) => {
    handler(event.payload)
  })
}

export function listenRuntimeState(
  handler: (state: BootstrapState) => void
): Promise<UnlistenFn> {
  return listen<BootstrapState>(RUST_RUNTIME_STATE_EVENT, (event) => {
    handler(event.payload)
  })
}

export function listenImportState(
  handler: (snapshot: ImportPanelSnapshot) => void
): Promise<UnlistenFn> {
  return listen<ImportPanelSnapshot>(RUST_IMPORT_STATE_EVENT, (event) => {
    handler(event.payload)
  })
}

export function listenImportOpenUi(handler: () => void): Promise<UnlistenFn> {
  return listen<void>(RUST_IMPORT_OPEN_UI_EVENT, () => {
    handler()
  })
}

export const tauriBridge = {
  // Lifecycle, settings & platform
  getBootstrapState: () => invoke<BootstrapState>("get_bootstrap_state"),
  updateSettings: (request: UpdateSettingsRequest) =>
    invokeTauri<BootstrapState>("update_settings", { request }),
  setAppLocale: (locale: Locale) =>
    invokeTauri<BootstrapState>("set_app_locale", { locale }),
  setAppTheme: (theme: AppTheme) =>
    invokeTauri<BootstrapState>("set_app_theme", { theme }),
  pickLibraryDir: () => invokeTauri<string | null>("pick_library_dir"),
  repairLocalLibraryRoot: (path: string) =>
    invokeTauri<BootstrapState>("repair_local_library_root", { path }),
  resetCorruptedSettings: () =>
    invokeTauri<BootstrapState>("reset_corrupted_settings"),
  retryStartup: () => invokeTauri<BootstrapState>("retry_startup"),
  exitApp: () => invokeTauri<void>("exit_app"),
  triggerLongPressHaptic: () => invoke<void>("trigger_long_press_haptic"),

  // Bookshelf & trash
  booksList: () => invokeTauri<Book[]>("books_list"),
  bookRename: (id: string, title: string) =>
    invokeTauri<void>("book_rename", { id, title }),
  bookMetadataGet: (id: string) =>
    invokeTauri<BookMetadata>("book_metadata_get", { id }),
  bookMetadataEdit: (id: string, metadata: EditableBookMetadata) =>
    invokeTauri<void>("book_metadata_edit", { id, metadata }),
  booksDelete: (ids: string[]) => invokeTauri<void>("books_delete", { ids }),
  trashList: () => invokeTauri<TrashedBook[]>("trash_list"),
  trashRestore: (ids: string[]) =>
    invokeTauri<RestoreBooksResult>("trash_restore", { ids }),
  trashPermanentlyDelete: (ids: string[]) =>
    invokeTauri<void>("trash_permanently_delete", { ids }),

  // Tags & book-tag bindings
  tagsList: () => invokeTauri<TagTreeNode[]>("tags_list"),
  tagDefine: (definition: TagDefinitionInput) =>
    invokeTauri<Tag>("tag_define", {
      name: definition.name,
      parentId: definition.parent_id,
      color: definition.color,
      valueType: definition.value_type,
    }),
  tagRename: (id: string, name: string) =>
    invokeTauri<void>("tag_rename", { id, name }),
  tagRecolor: (id: string, color: string) =>
    invokeTauri<void>("tag_recolor", { id, color }),
  tagMove: (id: string, parentId: string | null) =>
    invokeTauri<void>("tag_move", { id, parentId }),
  tagUndefine: (id: string, strategy: UndefineTagStrategy) =>
    invokeTauri<void>("tag_undefine", { id, strategy }),
  bookTagsList: (bookId: string) =>
    invokeTauri<BookTag[]>("book_tags_list", { bookId }),
  bookTagBind: (bookId: string, binding: BookTag) =>
    invokeTauri<void>("book_tag_bind", {
      bookId,
      tagId: binding.tag_id,
      value: binding.value,
    }),
  bookTagUnbind: (bookId: string, tagId: string) =>
    invokeTauri<void>("book_tag_unbind", { bookId, tagId }),

  // Concurrent local book import queue
  listenImportState,
  listenImportOpenUi,
  importGetState: () => invokeTauri<ImportPanelSnapshot>("import_get_state"),
  importPickAndEnqueue: () =>
    invokeTauri<ImportPanelSnapshot>("import_pick_and_enqueue"),
  importEnqueuePaths: (paths: string[]) =>
    invokeTauri<ImportPanelSnapshot>("import_enqueue_paths", { paths }),
  importRetryTask: (taskId: number) =>
    invokeTauri<ImportPanelSnapshot>("import_retry_task", { taskId }),
  importCancelTask: (taskId: number) =>
    invokeTauri<ImportPanelSnapshot>("import_cancel_task", { taskId }),
  importCancelAll: () => invokeTauri<ImportPanelSnapshot>("import_cancel_all"),
  importDismissTask: (taskId: number) =>
    invokeTauri<ImportPanelSnapshot>("import_dismiss_task", { taskId }),
  importDismissErrors: () =>
    invokeTauri<ImportPanelSnapshot>("import_dismiss_errors"),
  importSetConcurrency: (concurrency: number) =>
    invokeTauri<ImportPanelSnapshot>("import_set_concurrency", { concurrency }),
  importConsumePendingOpenUi: () =>
    invokeTauri<boolean>("import_consume_pending_open_ui"),
  importSetMobileUiOpen: (open: boolean) =>
    invokeTauri<void>("import_set_mobile_ui_open", { open }),
}
