import { type Channel, invoke } from "@tauri-apps/api/core"
import { listen, type UnlistenFn } from "@tauri-apps/api/event"
import {
  notifyLocalError,
  type RustErrorEvent,
} from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import type { AppTheme } from "@shiro/ui-shared/lib/theme"
import type {
  BookTag,
  EditableBookMetadata,
  TagDefinitionInput,
  UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"
import type {
  LibraryRegion,
  LibraryRegionFrame,
} from "@shiro/ui-shared/region/types"

export const RUST_ERROR_EVENT = "shiro://error"
export const RUST_RUNTIME_STATE_EVENT = "shiro://runtime-state"
export const RUST_IMPORT_STATE_EVENT = "shiro://import-state"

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

export interface GroupCreateInput {
  id?: string | undefined
  name: string
  parent_id: string | null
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

  // Reactive library region subscription session
  librarySessionConnect: (channel: Channel<LibraryRegionFrame>) =>
    invokeTauri<void>("library_session_connect", { channel }),
  librarySubscribe: (region: LibraryRegion) =>
    invokeTauri<void>("library_subscribe", { region }),
  libraryUnsubscribe: (region: LibraryRegion) =>
    invokeTauri<void>("library_unsubscribe", { region }),

  // Bookshelf & archive write commands
  bookRename: (id: string, title: string) =>
    invokeTauri<void>("book_rename", { id, title }),
  bookMetadataEdit: (id: string, metadata: EditableBookMetadata) =>
    invokeTauri<void>("book_metadata_edit", { id, metadata }),
  booksArchive: (ids: string[]) => invokeTauri<void>("books_archive", { ids }),
  booksMoveToGroup: (bookIds: string[], groupId: string | null) =>
    invokeTauri<void>("books_move_to_group", { bookIds, groupId }),
  archivedBooksRestore: (ids: string[]) =>
    invokeTauri<void>("archived_books_restore", { ids }),
  archivedBooksPurge: (ids: string[]) =>
    invokeTauri<void>("archived_books_purge", { ids }),

  // Book groups & archived group write commands
  groupCreate: (input: GroupCreateInput) => {
    const id = input.id ?? crypto.randomUUID()
    return invokeTauri<void>("group_create", {
      id,
      name: input.name,
      parentId: input.parent_id,
    })
  },
  groupRename: (id: string, name: string) =>
    invokeTauri<void>("group_rename", { id, name }),
  groupMove: (id: string, parentId: string | null) =>
    invokeTauri<void>("group_move", { id, parentId }),
  groupDissolve: (id: string) => invokeTauri<void>("group_dissolve", { id }),
  groupArchive: (id: string) => invokeTauri<void>("group_archive", { id }),
  archivedGroupsRestore: (ids: string[]) =>
    invokeTauri<void>("archived_groups_restore", { ids }),
  archivedGroupsPurge: (ids: string[]) =>
    invokeTauri<void>("archived_groups_purge", { ids }),

  // Tags & book-tag binding write commands
  tagDefine: (definition: TagDefinitionInput) => {
    const id = definition.id ?? crypto.randomUUID()
    return invokeTauri<void>("tag_define", {
      id,
      name: definition.name,
      parentId: definition.parent_id,
      color: definition.color,
      valueType: definition.value_type,
    })
  },
  tagRename: (id: string, name: string) =>
    invokeTauri<void>("tag_rename", { id, name }),
  tagRecolor: (id: string, color: string) =>
    invokeTauri<void>("tag_recolor", { id, color }),
  tagMove: (id: string, parentId: string | null) =>
    invokeTauri<void>("tag_move", { id, parentId }),
  tagUndefine: (id: string, strategy: UndefineTagStrategy) =>
    invokeTauri<void>("tag_undefine", { id, strategy }),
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
  importClearCompleted: () =>
    invokeTauri<ImportPanelSnapshot>("import_clear_completed"),
  importSetConcurrency: (concurrency: number) =>
    invokeTauri<ImportPanelSnapshot>("import_set_concurrency", { concurrency }),
}
