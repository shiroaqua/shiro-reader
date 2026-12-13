import { type Channel, invoke } from "@tauri-apps/api/core"
import { listen, type UnlistenFn } from "@tauri-apps/api/event"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import {
  notifyLocalError,
  type RustErrorEvent,
} from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import type { AppTheme } from "@shiro/ui-shared/lib/theme"
import type {
  BookEvictionNotice,
  BookTag,
  ConflictInboxItem,
  CrossDeviceProgressPrompt,
  DirtyBookMetadataPatch,
  ServerDiscoveryInfo,
  SyncStatusSnapshot,
  TagDefinitionInput,
  UndefineTagStrategy,
  UUID,
  WorkspaceBindingInfo,
} from "@shiro/ui-shared/lib/types"
import type {
  LibraryRegion,
  LibraryRegionFrame,
} from "@shiro/ui-shared/region/types"

export const RUST_ERROR_EVENT = "shiro://error"
export const RUST_RUNTIME_STATE_EVENT = "shiro://runtime-state"
export const RUST_IMPORT_STATE_EVENT = "shiro://import-state"
export const RUST_SYNC_STATE_EVENT = "shiro://sync-state"
export const RUST_CLIENT_NOTIFICATION_EVENT = "shiro://client-notification"
export const RUST_BOOK_EVICTION_EVENT = "shiro://book-eviction"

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
  workspaceBinding: WorkspaceBindingInfo
  syncStatus: SyncStatusSnapshot
  conflictInboxCount: number
}

export interface UpdateSettingsRequest {
  locale: Locale | null
  localLibraryRoot: string | null
}

export interface GroupCreateInput {
  id: UUID
  name: string
  parent_id: string | null
}

export interface ManualMergeBooksInput {
  readonly keepBookId: UUID
  readonly mergeBookIds: readonly UUID[]
}

export interface ManualMergeGroupsInput {
  readonly keepGroupId: UUID
  readonly mergeGroupIds: readonly UUID[]
}

export interface ManualMergeTagsInput {
  readonly keepTagId: UUID
  readonly mergeTagIds: readonly UUID[]
}

export interface SyncLoginInput {
  readonly serverUrl: string
  readonly username: string
  readonly password: string
  readonly upgradeLocalWorkspace: boolean
  readonly deviceModel?: string | undefined
  readonly deviceAlias?: string | null | undefined
}

export type WorkspaceSwitchTarget =
  | WorkspaceBindingInfo
  | { readonly mode: "unbound_local" }
  | {
      readonly mode: "bound_remote"
      readonly server_id: UUID
      readonly user_id: UUID
    }

export interface CasTransferProgress {
  readonly totalPending: number
  readonly completed: number
}

export type ClientNotificationEvent =
  | {
      readonly event: "sync_status_updated"
      readonly payload: SyncStatusSnapshot
    }
  | {
      readonly event: "conflict_inbox_updated"
      readonly payload: ConflictInboxItem[]
    }
  | {
      readonly event: "cross_device_progress"
      readonly payload: CrossDeviceProgressPrompt
    }
  | {
      readonly event: "cas_transfer_progress"
      readonly payload: CasTransferProgress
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

interface ConflictInboxItemWire {
  readonly commandId?: UUID | undefined
  readonly command_id?: UUID | undefined
  readonly errorKey?: string | undefined
  readonly errorCode?: number | string | undefined
  readonly error_code?: number | string | undefined
  readonly detectedAt?: string | number | undefined
  readonly detected_at?: string | number | undefined
}

interface CasTransferProgressWire {
  readonly totalPending?: number | undefined
  readonly total_pending?: number | undefined
  readonly completed: number
}

type ClientNotificationEventWire =
  | {
      readonly event: "sync_status_updated"
      readonly payload: SyncStatusSnapshot
    }
  | {
      readonly event: "conflict_inbox_updated"
      readonly payload: readonly ConflictInboxItemWire[]
    }
  | {
      readonly event: "cross_device_progress"
      readonly payload: CrossDeviceProgressPrompt
    }
  | {
      readonly event: "cas_transfer_progress"
      readonly payload: CasTransferProgressWire
    }

interface NormalizedBookMetadataPatch {
  subtitle?: string | null
  authors?: string[]
  publisher?: string | null
  published_date?: string | null
  language?: string | null
  description?: string | null
  identifier?: string | null
}

function normalizeOptionalMetadataField(
  value: string | null | undefined
): string | null | undefined {
  if (value === undefined) return undefined
  if (value === null) return null
  return value.trim().length === 0 ? null : value
}

function normalizeBookMetadataPatch(
  metadata: DirtyBookMetadataPatch
): NormalizedBookMetadataPatch {
  const patch: NormalizedBookMetadataPatch = {}
  const subtitle = normalizeOptionalMetadataField(metadata.subtitle)
  if (subtitle !== undefined) patch.subtitle = subtitle
  if (metadata.authors !== undefined) patch.authors = [...metadata.authors]
  const publisher = normalizeOptionalMetadataField(metadata.publisher)
  if (publisher !== undefined) patch.publisher = publisher
  const publishedDate = normalizeOptionalMetadataField(metadata.published_date)
  if (publishedDate !== undefined) patch.published_date = publishedDate
  const language = normalizeOptionalMetadataField(metadata.language)
  if (language !== undefined) patch.language = language
  const description = normalizeOptionalMetadataField(metadata.description)
  if (description !== undefined) patch.description = description
  const identifier = normalizeOptionalMetadataField(metadata.identifier)
  if (identifier !== undefined) patch.identifier = identifier
  return patch
}

function parseDetectedAt(value: string | number | undefined): number {
  if (typeof value === "number") {
    return Number.isFinite(value) ? value : 0
  }
  if (typeof value === "string") {
    const trimmed = value.trim()
    if (trimmed.length === 0) return 0
    const numeric = Number(trimmed)
    if (Number.isFinite(numeric)) {
      return numeric
    }
    const parsedDate = Date.parse(trimmed)
    return Number.isFinite(parsedDate) ? parsedDate : 0
  }
  return 0
}

function normalizeConflictInboxItem(
  raw: ConflictInboxItemWire
): ConflictInboxItem {
  const commandId = raw.commandId ?? raw.command_id ?? ""
  const errorCode =
    typeof raw.errorKey === "string" && raw.errorKey.length > 0
      ? raw.errorKey
      : typeof raw.error_code === "string"
        ? raw.error_code
        : raw.errorCode !== undefined
          ? String(raw.errorCode)
          : raw.error_code !== undefined
            ? String(raw.error_code)
            : ""
  return {
    command_id: commandId,
    error_code: errorCode,
    detected_at: parseDetectedAt(raw.detectedAt ?? raw.detected_at),
  }
}

function normalizeClientNotificationEvent(
  raw: ClientNotificationEventWire
): ClientNotificationEvent {
  switch (raw.event) {
    case "sync_status_updated":
      return { event: "sync_status_updated", payload: raw.payload }
    case "conflict_inbox_updated":
      return {
        event: "conflict_inbox_updated",
        payload: raw.payload.map(normalizeConflictInboxItem),
      }
    case "cross_device_progress":
      return { event: "cross_device_progress", payload: raw.payload }
    case "cas_transfer_progress":
      return {
        event: "cas_transfer_progress",
        payload: {
          totalPending:
            raw.payload.totalPending ?? raw.payload.total_pending ?? 0,
          completed: raw.payload.completed,
        },
      }
  }
}

function normalizeWorkspaceSwitchTarget(
  target: WorkspaceSwitchTarget
):
  | { readonly mode: "unbound_local" }
  | {
      readonly mode: "bound_remote"
      readonly server_id: UUID
      readonly user_id: UUID
    } {
  if (target.mode === "unbound_local") {
    return { mode: "unbound_local" }
  }
  return {
    mode: "bound_remote",
    server_id: target.server_id,
    user_id: target.user_id,
  }
}

export function listenImportState(
  handler: (snapshot: ImportPanelSnapshot) => void
): Promise<UnlistenFn> {
  return listen<ImportPanelSnapshot>(RUST_IMPORT_STATE_EVENT, (event) => {
    handler(event.payload)
  })
}

export function listenSyncState(
  handler: (status: SyncStatusSnapshot) => void
): Promise<UnlistenFn> {
  return listen<SyncStatusSnapshot>(RUST_SYNC_STATE_EVENT, (event) => {
    handler(event.payload)
  })
}

export function listenClientNotifications(
  handler: (event: ClientNotificationEvent) => void
): Promise<UnlistenFn> {
  return listen<ClientNotificationEventWire>(
    RUST_CLIENT_NOTIFICATION_EVENT,
    (event) => {
      handler(normalizeClientNotificationEvent(event.payload))
    }
  )
}

export function listenBookEviction(
  handler: (notice: BookEvictionNotice) => void
): Promise<UnlistenFn> {
  return listen<BookEvictionNotice>(RUST_BOOK_EVICTION_EVENT, (event) => {
    handler(event.payload)
  })
}

export interface TauriBridge {
  // Lifecycle, settings & platform
  getBootstrapState: () => Promise<BootstrapState>
  updateSettings: (request: UpdateSettingsRequest) => Promise<BootstrapState>
  setAppLocale: (locale: Locale) => Promise<BootstrapState>
  setAppTheme: (theme: AppTheme) => Promise<BootstrapState>
  pickLibraryDir: () => Promise<string | null>
  repairLocalLibraryRoot: (path: string) => Promise<BootstrapState>
  resetCorruptedSettings: () => Promise<BootstrapState>
  retryStartup: () => Promise<BootstrapState>
  exitApp: () => Promise<void>
  triggerLongPressHaptic: () => Promise<void>

  // Reactive library region subscription session
  librarySessionConnect: (
    channel: Channel<LibraryRegionFrame>
  ) => Promise<void>
  librarySubscribe: (region: LibraryRegion) => Promise<void>
  libraryUnsubscribe: (region: LibraryRegion) => Promise<void>

  // Bookshelf & archive write commands
  bookRename: (id: UUID, title: string, commandId: UUID) => Promise<void>
  bookMetadataEdit: (
    id: UUID,
    patch: DirtyBookMetadataPatch,
    commandId: UUID
  ) => Promise<void>
  booksArchive: (ids: readonly UUID[], commandId: UUID) => Promise<void>
  booksMoveToGroup: (
    bookIds: readonly UUID[],
    groupId: UUID | null,
    commandId: UUID
  ) => Promise<void>
  archivedBooksRestore: (
    ids: readonly UUID[],
    commandId: UUID
  ) => Promise<void>
  archivedBooksPurge: (ids: readonly UUID[], commandId: UUID) => Promise<void>

  // Book groups & archived group write commands
  groupCreate: (input: GroupCreateInput, commandId: UUID) => Promise<void>
  groupRename: (id: UUID, name: string, commandId: UUID) => Promise<void>
  groupMove: (
    id: UUID,
    parentId: UUID | null,
    commandId: UUID
  ) => Promise<void>
  groupDissolve: (id: UUID, commandId: UUID) => Promise<void>
  groupArchive: (id: UUID, commandId: UUID) => Promise<void>
  archivedGroupsRestore: (
    ids: readonly UUID[],
    commandId: UUID
  ) => Promise<void>
  archivedGroupsPurge: (ids: readonly UUID[], commandId: UUID) => Promise<void>

  // Tags & book-tag binding write commands
  tagDefine: (
    definition: TagDefinitionInput,
    commandId: UUID
  ) => Promise<void>
  tagRename: (id: UUID, name: string, commandId: UUID) => Promise<void>
  tagRecolor: (id: UUID, color: string, commandId: UUID) => Promise<void>
  tagMove: (id: UUID, parentId: UUID | null, commandId: UUID) => Promise<void>
  tagUndefine: (
    id: UUID,
    strategy: UndefineTagStrategy,
    commandId: UUID
  ) => Promise<void>
  bookTagBind: (
    bookId: UUID,
    binding: BookTag,
    commandId: UUID
  ) => Promise<void>
  bookTagUnbind: (
    bookId: UUID,
    tagId: UUID,
    commandId: UUID
  ) => Promise<void>

  // Manual merge, conflict inbox & sync/workspace proxy commands
  mergeBooks: (input: ManualMergeBooksInput, commandId: UUID) => Promise<void>
  mergeGroups: (
    input: ManualMergeGroupsInput,
    commandId: UUID
  ) => Promise<void>
  mergeTags: (input: ManualMergeTagsInput, commandId: UUID) => Promise<void>
  conflictInboxList: () => Promise<ConflictInboxItem[]>
  conflictInboxDismiss: (
    targetCommandId: UUID,
    commandId: UUID
  ) => Promise<void>
  syncDiscoverServer: (serverUrl: string) => Promise<ServerDiscoveryInfo>
  syncLogin: (
    input: SyncLoginInput,
    commandId: UUID
  ) => Promise<BootstrapState>
  syncLogout: (commandId: UUID) => Promise<BootstrapState>
  syncSwitchWorkspace: (
    target: WorkspaceSwitchTarget,
    commandId: UUID
  ) => Promise<BootstrapState>
  syncTriggerNow: () => Promise<void>
  syncGetStatus: () => Promise<SyncStatusSnapshot>
  listenSyncState: (
    handler: (status: SyncStatusSnapshot) => void
  ) => Promise<UnlistenFn>
  listenClientNotifications: (
    handler: (event: ClientNotificationEvent) => void
  ) => Promise<UnlistenFn>
  listenBookEviction: (
    handler: (notice: BookEvictionNotice) => void
  ) => Promise<UnlistenFn>

  // Concurrent local book import queue
  listenImportState: (
    handler: (snapshot: ImportPanelSnapshot) => void
  ) => Promise<UnlistenFn>
  importGetState: () => Promise<ImportPanelSnapshot>
  importPickAndEnqueue: () => Promise<ImportPanelSnapshot>
  importEnqueuePaths: (paths: string[]) => Promise<ImportPanelSnapshot>
  importRetryTask: (taskId: number) => Promise<ImportPanelSnapshot>
  importCancelTask: (taskId: number) => Promise<ImportPanelSnapshot>
  importCancelAll: () => Promise<ImportPanelSnapshot>
  importDismissTask: (taskId: number) => Promise<ImportPanelSnapshot>
  importDismissErrors: () => Promise<ImportPanelSnapshot>
  importClearCompleted: () => Promise<ImportPanelSnapshot>
  importSetConcurrency: (concurrency: number) => Promise<ImportPanelSnapshot>
}

export const tauriBridge: TauriBridge = {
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
  bookRename: (id: UUID, title: string, commandId: UUID) =>
    invokeTauri<void>("book_rename", { commandId, id, title }),
  bookMetadataEdit: (
    id: UUID,
    patch: DirtyBookMetadataPatch,
    commandId: UUID
  ) =>
    invokeTauri<void>("book_metadata_edit", {
      commandId,
      id,
      patch: normalizeBookMetadataPatch(patch),
    }),
  booksArchive: (ids: readonly UUID[], commandId: UUID) =>
    invokeTauri<void>("books_archive", { commandId, ids }),
  booksMoveToGroup: (
    bookIds: readonly UUID[],
    groupId: UUID | null,
    commandId: UUID
  ) =>
    invokeTauri<void>("books_move_to_group", { commandId, bookIds, groupId }),
  archivedBooksRestore: (ids: readonly UUID[], commandId: UUID) =>
    invokeTauri<void>("archived_books_restore", { commandId, ids }),
  archivedBooksPurge: (ids: readonly UUID[], commandId: UUID) =>
    invokeTauri<void>("archived_books_purge", { commandId, ids }),

  // Book groups & archived group write commands
  groupCreate: (input: GroupCreateInput, commandId: UUID) =>
    invokeTauri<void>("group_create", {
      commandId,
      id: input.id,
      name: input.name,
      parentId: input.parent_id,
    }),
  groupRename: (id: UUID, name: string, commandId: UUID) =>
    invokeTauri<void>("group_rename", { commandId, id, name }),
  groupMove: (id: UUID, parentId: UUID | null, commandId: UUID) =>
    invokeTauri<void>("group_move", { commandId, id, parentId }),
  groupDissolve: (id: UUID, commandId: UUID) =>
    invokeTauri<void>("group_dissolve", { commandId, id }),
  groupArchive: (id: UUID, commandId: UUID) =>
    invokeTauri<void>("group_archive", { commandId, id }),
  archivedGroupsRestore: (ids: readonly UUID[], commandId: UUID) =>
    invokeTauri<void>("archived_groups_restore", { commandId, ids }),
  archivedGroupsPurge: (ids: readonly UUID[], commandId: UUID) =>
    invokeTauri<void>("archived_groups_purge", { commandId, ids }),

  // Tags & book-tag binding write commands
  tagDefine: (definition: TagDefinitionInput, commandId: UUID) =>
    invokeTauri<void>("tag_define", {
      commandId,
      id: definition.id,
      name: definition.name,
      parentId: definition.parent_id,
      color: definition.color,
      valueRule: definition.value_rule,
    }),
  tagRename: (id: UUID, name: string, commandId: UUID) =>
    invokeTauri<void>("tag_rename", { commandId, id, name }),
  tagRecolor: (id: UUID, color: string, commandId: UUID) =>
    invokeTauri<void>("tag_recolor", { commandId, id, color }),
  tagMove: (id: UUID, parentId: UUID | null, commandId: UUID) =>
    invokeTauri<void>("tag_move", { commandId, id, parentId }),
  tagUndefine: (
    id: UUID,
    strategy: UndefineTagStrategy,
    commandId: UUID
  ) => invokeTauri<void>("tag_undefine", { commandId, id, strategy }),
  bookTagBind: (bookId: UUID, binding: BookTag, commandId: UUID) =>
    invokeTauri<void>("book_tag_bind", {
      commandId,
      bookId,
      tagId: binding.tag_id,
      value: binding.value,
    }),
  bookTagUnbind: (bookId: UUID, tagId: UUID, commandId: UUID) =>
    invokeTauri<void>("book_tag_unbind", { commandId, bookId, tagId }),

  // Manual merge, conflict inbox & sync/workspace proxy commands
  mergeBooks: async (input: ManualMergeBooksInput, commandId: UUID) => {
    for (const [index, sourceBookId] of input.mergeBookIds.entries()) {
      const itemCommandId = index === 0 ? commandId : createCommandId()
      await invokeTauri<void>("merge_books", {
        input: {
          commandId: itemCommandId,
          sourceBookId,
          targetBookId: input.keepBookId,
        },
      })
    }
  },
  mergeGroups: async (input: ManualMergeGroupsInput, commandId: UUID) => {
    for (const [index, sourceGroupId] of input.mergeGroupIds.entries()) {
      const itemCommandId = index === 0 ? commandId : createCommandId()
      await invokeTauri<void>("merge_groups", {
        input: {
          commandId: itemCommandId,
          sourceGroupId,
          targetGroupId: input.keepGroupId,
        },
      })
    }
  },
  mergeTags: async (input: ManualMergeTagsInput, commandId: UUID) => {
    for (const [index, sourceTagId] of input.mergeTagIds.entries()) {
      const itemCommandId = index === 0 ? commandId : createCommandId()
      await invokeTauri<void>("merge_tags", {
        input: {
          commandId: itemCommandId,
          sourceTagId,
          targetTagId: input.keepTagId,
        },
      })
    }
  },
  conflictInboxList: async () => {
    const items = await invokeTauri<ConflictInboxItemWire[]>(
      "conflict_inbox_list"
    )
    return items.map(normalizeConflictInboxItem)
  },
  conflictInboxDismiss: (targetCommandId: UUID, commandId: UUID) =>
    invokeTauri<void>("conflict_inbox_dismiss", {
      commandId,
      targetCmdId: targetCommandId,
    }),
  syncDiscoverServer: (serverUrl: string) =>
    invokeTauri<ServerDiscoveryInfo>("sync_discover_server", { serverUrl }),
  syncLogin: (input: SyncLoginInput, commandId: UUID) =>
    invokeTauri<BootstrapState>("sync_login", {
      commandId,
      input: {
        serverUrl: input.serverUrl,
        username: input.username,
        password: input.password,
        deviceModel: input.deviceModel?.trim() || "ShiroReader",
        deviceAlias: input.deviceAlias ?? null,
      },
    }),
  syncLogout: (commandId: UUID) =>
    invokeTauri<BootstrapState>("sync_logout", { commandId }),
  syncSwitchWorkspace: (target: WorkspaceSwitchTarget, commandId: UUID) =>
    invokeTauri<BootstrapState>("sync_switch_workspace", {
      commandId,
      target: normalizeWorkspaceSwitchTarget(target),
    }),
  syncTriggerNow: () => invokeTauri<void>("sync_trigger_now"),
  syncGetStatus: () => invokeTauri<SyncStatusSnapshot>("sync_get_status"),
  listenSyncState,
  listenClientNotifications,
  listenBookEviction,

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
