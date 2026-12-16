import type { BookmarkItem } from "@shiro/ui-shared/features/reader/contracts/annotations"
import type {
  BootstrapStateDto_Serialize as BootstrapState,
  ImportPanelSnapshotDto_Serialize as ImportPanelSnapshot,
  ImportTaskDto_Serialize as ImportTask,
  StartupDiagnostic_Serialize as StartupDiagnostic,
} from "@shiro/ui-shared/api/bindings"
import type { CommandErrorPayload } from "@shiro/ui-shared/api/ipc-error"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import type {
  ArchivedBook,
  ArchivedBookItem,
  ArchivedGroupItem,
  Book,
  BookDetail,
  BookGroup,
  BookLatestPosition,
  BookMetadata,
  BookNavigationLocator,
  BookTag,
  BookTagIndexEntry,
  ConflictInboxItem,
  CrossDeviceProgressPrompt,
  DeviceBookProgress,
  GroupTreeNode,
  SyncStatusSnapshot,
  Tag,
  TagTreeNode,
  TagValueRule,
  UUID,
} from "@shiro/ui-shared/lib/types"

let idCounter = 0

export function nextId(prefix = "id"): string {
  idCounter += 1
  return `${prefix}-${idCounter}`
}

export function resetBuilderIds() {
  idCounter = 0
}

import {
  LANGUAGE_VALUE_REGEX,
  PRESET_TAG_VALUE_REGEXES,
  presetTagValueRegex,
  presetTagValueRule,
} from "@shiro/ui-shared/lib/tag-value-patterns"

export {
  LANGUAGE_VALUE_REGEX,
  PRESET_TAG_VALUE_REGEXES,
  presetTagValueRegex,
  presetTagValueRule,
}

export interface CatalogErrorSpec {
  readonly code: number
  readonly zh: string
  readonly en: string
}

const ERROR_CATALOG_DEFAULTS: Readonly<Record<string, CatalogErrorSpec>> = {
  "library.book.invalid_id": {
    code: 2001,
    zh: "书籍 ID 无效。",
    en: "Invalid book ID.",
  },
  "library.book.missing_title": {
    code: 2002,
    zh: "请输入书籍标题。",
    en: "Please enter a book title.",
  },
  "library.book.invalid_title_format": {
    code: 2003,
    zh: "书籍标题格式无效。",
    en: "Invalid book title format.",
  },
  "library.book.not_found": {
    code: 2006,
    zh: "书籍不存在。",
    en: "Book not found.",
  },
  "library.book.title_conflict": {
    code: 2007,
    zh: "已存在同名书籍。",
    en: "A book with this title already exists.",
  },
  "library.book.title_unchanged": {
    code: 2008,
    zh: "书籍标题未发生变化。",
    en: "The book title has not changed.",
  },
  "library.book.already_archived": {
    code: 2009,
    zh: "书籍已在回收站中。",
    en: "The book is already in the recycle bin.",
  },
  "library.book.not_archived": {
    code: 2010,
    zh: "书籍不在回收站中，无法恢复。",
    en: "The book is not in the recycle bin and cannot be restored.",
  },
  "library.book.invalid_publisher": {
    code: 2011,
    zh: "出版商格式无效。",
    en: "Invalid book publisher format.",
  },
  "library.book.invalid_published_date": {
    code: 2012,
    zh: "出版日期格式无效。",
    en: "Invalid book published date format.",
  },
  "library.book.invalid_language": {
    code: 2013,
    zh: "语言标签格式无效。",
    en: "Invalid book language tag format.",
  },
  "library.book.invalid_description": {
    code: 2014,
    zh: "书籍简介格式无效。",
    en: "Invalid book description format.",
  },
  "library.book.invalid_identifier": {
    code: 2015,
    zh: "图书编号格式无效或校验失败。",
    en: "Invalid book identifier.",
  },
  "library.book.invalid_subtitle": {
    code: 2021,
    zh: "副标题格式无效。",
    en: "Invalid book subtitle format.",
  },
  "library.book.invalid_author": {
    code: 2022,
    zh: "作者格式无效。",
    en: "Invalid book author format.",
  },
  "library.book.archived_with_group": {
    code: 2023,
    zh: "该书籍随所属分组一同在回收站中，请直接恢复或清理该分组。",
    en: "This book was moved to the recycle bin as part of a group. Restore or delete the group instead.",
  },
  "library.book.file.not_found": {
    code: 2105,
    zh: "书籍文件不存在。",
    en: "Book file not found.",
  },
  "library.book.file.unsupported": {
    code: 2106,
    zh: "不支持此书籍文件格式。",
    en: "This book file format is not supported.",
  },
  "library.tag.missing_name": {
    code: 2202,
    zh: "请输入标签名称。",
    en: "Please enter a tag name.",
  },
  "library.tag.invalid_name_format": {
    code: 2203,
    zh: "标签名称只能包含文字、数字和点号。",
    en: "Tag names can only contain letters, numbers, and periods.",
  },
  "library.tag.name_unchanged": {
    code: 2204,
    zh: "标签名称未发生变化。",
    en: "The tag name has not changed.",
  },
  "library.tag.invalid_color": {
    code: 2205,
    zh: "标签颜色格式无效，请使用 #RRGGBB。",
    en: "Invalid tag color. Use the #RRGGBB format.",
  },
  "library.tag.color_unchanged": {
    code: 2206,
    zh: "标签颜色未发生变化。",
    en: "The tag color has not changed.",
  },
  "library.tag.value_required": {
    code: 2209,
    zh: "请填写标签值。",
    en: "Please enter a tag value.",
  },
  "library.tag.value_not_allowed": {
    code: 2210,
    zh: "此标签不允许填写值。",
    en: "This tag does not allow a value.",
  },
  "library.tag.value_regex_mismatch": {
    code: 2211,
    zh: "标签值不符合指定格式。",
    en: "The tag value does not match the required pattern.",
  },
  "library.tag.not_found": {
    code: 2214,
    zh: "标签不存在。",
    en: "Tag not found.",
  },
  "library.tag.parent_not_found": {
    code: 2215,
    zh: "父标签不存在，请刷新后重试。",
    en: "Parent tag not found. Please refresh and try again.",
  },
  "library.tag.invalid_move": {
    code: 2216,
    zh: "不能将标签移动到自身或其子标签下。",
    en: "A tag cannot be moved under itself or one of its descendants.",
  },
  "library.tag.sibling_name_conflict": {
    code: 2218,
    zh: "同级标签不能使用相同名称。",
    en: "Tags at the same level must have different names.",
  },
  "library.group.invalid_id": {
    code: 2251,
    zh: "分组 ID 无效。",
    en: "Invalid group ID.",
  },
  "library.group.missing_name": {
    code: 2252,
    zh: "请输入分组名称。",
    en: "Please enter a group name.",
  },
  "library.group.invalid_name_format": {
    code: 2253,
    zh: "分组名称格式无效，不能包含斜杠、反斜杠、控制字符或首尾空白。",
    en: "Invalid group name. Names cannot contain slashes, backslashes, control characters, or leading/trailing whitespace.",
  },
  "library.group.name_unchanged": {
    code: 2254,
    zh: "分组名称未发生变化。",
    en: "The group name has not changed.",
  },
  "library.group.not_found": {
    code: 2255,
    zh: "分组不存在。",
    en: "Group not found.",
  },
  "library.group.parent_not_found": {
    code: 2256,
    zh: "父分组不存在，请刷新后重试。",
    en: "Parent group not found. Please refresh and try again.",
  },
  "library.group.invalid_move": {
    code: 2257,
    zh: "不能将分组移动到自身或其子分组下。",
    en: "A group cannot be moved under itself or one of its descendants.",
  },
  "library.group.sibling_name_conflict": {
    code: 2258,
    zh: "同级分组不能使用相同名称。",
    en: "Groups at the same level must have different names.",
  },
  "library.group.already_archived": {
    code: 2259,
    zh: "分组已在回收站中。",
    en: "The group is already in the recycle bin.",
  },
  "library.group.not_archived": {
    code: 2260,
    zh: "分组不在回收站中。",
    en: "The group is not in the recycle bin.",
  },
  "library.group.archived_with_parent": {
    code: 2261,
    zh: "该子分组随父分组一同在回收站中，请直接恢复或清理顶层归档分组。",
    en: "This subgroup was moved to the recycle bin with a parent group. Restore or delete the top-level archived group instead.",
  },
  "client.config.invalid": {
    code: 3002,
    zh: "客户端配置文件损坏或格式无效，请检查或重新完成设置。",
    en: "The client configuration file is corrupted or invalid.",
  },
  "client.config.save_failed": {
    code: 3003,
    zh: "保存客户端设置失败，请检查配置目录写入权限。",
    en: "Failed to save client settings. Check directory write permissions.",
  },
  "client.runtime.not_ready": {
    code: 3005,
    zh: "书库尚未就绪，请先处理启动错误。",
    en: "The library runtime is not ready. Resolve the startup error first.",
  },
  "client.local.root_invalid": {
    code: 3006,
    zh: "本地书库目录无效、无法访问或缺少写入权限。",
    en: "The local library directory is invalid, inaccessible, or not writable.",
  },
  "client.local.database_corrupted": {
    code: 3007,
    zh: "本地书库数据库损坏或格式无效，已阻止静默新建空书库，请修复或更换目录。",
    en: "The local library database is corrupted or invalid. No empty library was created; repair or select another directory.",
  },
  "client.local.startup_failed": {
    code: 3008,
    zh: "本地书库初始化失败，请查看详情后重试或更换书库目录。",
    en: "Failed to initialize the local library. Review the details, retry, or choose another directory.",
  },
  "common.internal_server_error": {
    code: 9002,
    zh: "内部处理失败，请稍后重试。",
    en: "Internal error. Please try again later.",
  },
  "common.unknown_error": {
    code: 9999,
    zh: "发生未知错误，请重试。",
    en: "An unknown error occurred. Please try again later.",
  },
}

export function resolveCatalogError(
  key: string,
  fallbackKey = "library.book.not_found"
): CatalogErrorSpec {
  return (
    ERROR_CATALOG_DEFAULTS[key] ??
    ERROR_CATALOG_DEFAULTS[fallbackKey] ?? {
      code: 2006,
      zh: "书籍不存在。",
      en: "Book not found.",
    }
  )
}

export function makeBook(overrides: Partial<Book> = {}): Book {
  const id = overrides.id ?? nextId("book")
  const timestamp = overrides.updated_at ?? "2026-01-15T10:00:00.000Z"
  return {
    id,
    title: `Book ${id}`,
    file_hash: `hash-${id}`,
    book_type: "EPUB",
    file_size: 1_048_576,
    page_count: 120,
    group_id: null,
    created_at: overrides.created_at ?? timestamp,
    updated_at: timestamp,
    ...overrides,
  }
}

export const buildBook = makeBook

export function makeBookMetadata(
  overrides: Partial<BookMetadata> = {}
): BookMetadata {
  const bookId = overrides.book_id ?? nextId("book")
  const timestamp = overrides.updated_at ?? "2026-01-15T10:00:00.000Z"
  return {
    book_id: bookId,
    subtitle: null,
    authors: [],
    publisher: null,
    published_date: null,
    language: null,
    description: null,
    identifier: null,
    book_type: "EPUB",
    file_size: 1_048_576,
    created_at: overrides.created_at ?? timestamp,
    updated_at: timestamp,
    ...overrides,
  }
}

export const buildBookMetadata = makeBookMetadata

export function makeArchivedBook(
  overrides: Partial<ArchivedBook> = {}
): ArchivedBook {
  const book = makeBook(overrides)
  return {
    ...book,
    archived_at: overrides.archived_at ?? "2026-01-20T12:00:00.000Z",
    ...overrides,
  }
}

export const buildArchivedBook = makeArchivedBook

export function makeArchivedBookItem(
  overrides: Partial<ArchivedBook> = {}
): ArchivedBookItem {
  return {
    kind: "book",
    ...makeArchivedBook(overrides),
  }
}

export const buildArchivedBookItem = makeArchivedBookItem

export function makeArchivedGroupItem(
  overrides: Partial<Omit<ArchivedGroupItem, "kind">> = {}
): ArchivedGroupItem {
  const id = overrides.id ?? nextId("group")
  const timestamp = overrides.updated_at ?? "2026-01-15T10:00:00.000Z"
  return {
    kind: "group",
    id,
    name: `Group ${id}`,
    parent_id: null,
    created_at: overrides.created_at ?? timestamp,
    updated_at: timestamp,
    archived_at: overrides.archived_at ?? "2026-01-20T12:00:00.000Z",
    child_group_count: 0,
    book_count: 0,
    preview_book_ids: [],
    ...overrides,
  }
}

export const buildArchivedGroupItem = makeArchivedGroupItem

export function makeBookGroup(
  overrides: Partial<BookGroup> = {}
): BookGroup {
  const id = overrides.id ?? nextId("group")
  const timestamp = overrides.updated_at ?? "2026-01-15T10:00:00.000Z"
  return {
    id,
    name: `Group ${id}`,
    parent_id: null,
    created_at: overrides.created_at ?? timestamp,
    updated_at: timestamp,
    ...overrides,
  }
}

export const buildBookGroup = makeBookGroup

export function makeGroupTreeNode(
  overrides: Partial<GroupTreeNode> = {}
): GroupTreeNode {
  const { children = [], ...groupOverrides } = overrides
  const group = makeBookGroup(groupOverrides)
  return {
    ...group,
    children: children.map((child) => ({
      ...child,
      parent_id: child.parent_id ?? group.id,
    })),
  }
}

export const buildGroupTreeNode = makeGroupTreeNode

export function makeBookDetail(
  overrides: Partial<BookDetail> & { readonly book_id?: string | undefined } = {}
): BookDetail {
  const { book_id, metadata: metadataOverride, tags, ...rest } = overrides
  const resolvedBookId =
    metadataOverride?.book_id ?? book_id ?? nextId("book")
  const metadata = makeBookMetadata({
    book_id: resolvedBookId,
    ...metadataOverride,
  })
  return {
    title: `Book ${resolvedBookId}`,
    file_hash: `hash-${resolvedBookId}`,
    group_id: null,
    metadata,
    tags: tags ? tags.map((tag) => ({ ...tag })) : [],
    ...rest,
  }
}

export const buildBookDetail = makeBookDetail

export function makeBookTagIndexEntry(
  overrides: Partial<BookTagIndexEntry> = {}
): BookTagIndexEntry {
  const bookId = overrides.book_id ?? nextId("book")
  return {
    book_id: bookId,
    tags: overrides.tags ? overrides.tags.map((tag) => ({ ...tag })) : [],
  }
}

export const buildBookTagIndexEntry = makeBookTagIndexEntry

export function makeTag(overrides: Partial<Tag> = {}): Tag {
  const id = overrides.id ?? nextId("tag")
  const timestamp = overrides.updated_at ?? "2026-01-15T10:00:00.000Z"
  const valueRule: TagValueRule = overrides.value_rule ?? {
    kind: "flag_only",
  }
  return {
    id,
    name: `tag_${id}`,
    parent_id: null,
    color: "#75a9cc",
    created_at: overrides.created_at ?? timestamp,
    updated_at: timestamp,
    ...overrides,
    value_rule: valueRule,
  }
}

export const buildTag = makeTag

export function makeTagNode(overrides: Partial<TagTreeNode> = {}): TagTreeNode {
  const { children = [], ...tagOverrides } = overrides
  const tag = makeTag(tagOverrides)
  return {
    ...tag,
    children: children.map((child) => ({
      ...child,
      parent_id: child.parent_id ?? tag.id,
    })),
  }
}

export const buildTagNode = makeTagNode

export function makeBookTag(
  tagId: string,
  value: string | null = null
): BookTag {
  return { tag_id: tagId, value }
}

export const buildBookTag = makeBookTag

export function makeCommandErrorPayload(
  overrides: Partial<CommandErrorPayload> = {}
): CommandErrorPayload {
  const key = overrides.key ?? "library.book.not_found"
  const spec = resolveCatalogError(key)
  return {
    operationId: nextId("op"),
    errorId: nextId("err"),
    code: spec.code,
    key,
    itemId: null,
    ...overrides,
  }
}

export function makeRustErrorEvent(
  overrides: Partial<RustErrorEvent> = {}
): RustErrorEvent {
  const key = overrides.key ?? "common.internal_server_error"
  const locale: Locale = overrides.locale ?? "en"
  const spec = resolveCatalogError(key, "common.internal_server_error")
  return {
    operationId: nextId("op"),
    errorId: nextId("err"),
    code: spec.code,
    key,
    locale,
    message: spec[locale],
    itemId: null,
    ...overrides,
  }
}

export function makeStartupDiagnostic(
  overrides: Partial<StartupDiagnostic> = {}
): StartupDiagnostic {
  const key = overrides.key ?? "client.local.database_corrupted"
  const spec = resolveCatalogError(key, "client.local.database_corrupted")
  return {
    errorId: nextId("diag"),
    code: spec.code,
    key,
    message: spec.en,
    detail: "SQLITE_CORRUPT: malformed header",
    path: "/tmp/library/library.db",
    ...overrides,
  }
}

export function makeImportTask(
  overrides: Partial<ImportTask> = {}
): ImportTask {
  return {
    id: 1,
    fileName: "book.epub",
    status: { state: "queued" },
    ...overrides,
  }
}

export function makeImportSnapshot(
  overrides: Partial<ImportPanelSnapshot> = {}
): ImportPanelSnapshot {
  const tasks = overrides.tasks ?? []
  const active = tasks.filter((task) => task.status.state === "active").length
  const queued = tasks.filter((task) => task.status.state === "queued").length
  const succeeded = tasks.filter(
    (task) => task.status.state === "succeeded"
  ).length
  const failed = tasks.filter((task) => task.status.state === "failed").length
  return {
    revision: 1,
    visible: tasks.length > 0,
    concurrency: 4,
    completedCounter: succeeded,
    stats: {
      total: active + queued + succeeded + failed,
      remaining: active + queued,
      active,
      succeeded,
      failed,
    },
    hasDismissibleErrors: failed > 0,
    tasks,
    ...overrides,
  }
}

export function makeBootstrapState(
  overrides: Partial<BootstrapState> = {}
): BootstrapState {
  return {
    phase: "ready",
    pendingRestart: false,
    locale: "en",
    theme: "default",
    configuredLibraryRoot: "/tmp/shiro-library",
    defaultLibraryRoot: "/tmp/shiro-library",
    canPickLibraryDir: true,
    canImportBooks: true,
    coverUrlBase: "shiro-cover://localhost/book/",
    startupError: null,
    bufferedErrors: [],
    workspaceBinding: { mode: "unbound_local" },
    syncStatus: makeSyncStatus(),
    conflictInboxCount: 0,
    ...overrides,
  }
}

const DEFAULT_BOOK_NAV_LOCATOR: BookNavigationLocator = {
  kind: "epub",
  spine_index: 0,
  href: "OEBPS/ch1.xhtml",
  target: { kind: "cfi", cfi: "/6/2!/4/2/1:0" },
}

export function makeConflictInboxItem(
  overrides: Partial<ConflictInboxItem> = {}
): ConflictInboxItem {
  const errorKey = overrides.errorKey ?? "library.book.title_conflict"
  const spec = resolveCatalogError(errorKey)
  return {
    commandId: overrides.commandId ?? createCommandId(),
    errorCode: spec.code,
    errorKey,
    detectedAt: String(Date.parse("2026-01-20T12:00:00.000Z")),
    ...overrides,
  }
}

export function makeSyncStatus(
  overrides: Partial<SyncStatusSnapshot> = {}
): SyncStatusSnapshot {
  return {
    connection: { state: "offline_local_only" },
    ...overrides,
  }
}

export function makeDeviceBookProgress(
  overrides: Partial<DeviceBookProgress> = {}
): DeviceBookProgress {
  const deviceId = overrides.deviceId ?? nextId("device")
  return {
    deviceId,
    deviceModel: "ShiroReader Desktop",
    deviceAlias: "Office Laptop",
    platform: "linux",
    updatedAt: "2026-01-21T08:00:00.000Z",
    locator: DEFAULT_BOOK_NAV_LOCATOR,
    progression: 0.42,
    ...overrides,
  }
}

export function makeCrossDeviceProgressPrompt(
  overrides: Partial<CrossDeviceProgressPrompt> = {}
): CrossDeviceProgressPrompt {
  return {
    bookId: overrides.bookId ?? nextId("book"),
    newerRemoteDevices: overrides.newerRemoteDevices ?? [
      makeDeviceBookProgress(),
    ],
    ...overrides,
  }
}

export function makeBookLatestPosition(
  overrides: Partial<BookLatestPosition> = {}
): BookLatestPosition {
  return {
    bookId: overrides.bookId ?? nextId("book"),
    updatedAt: "2026-01-20T12:00:00.000Z",
    locator: DEFAULT_BOOK_NAV_LOCATOR,
    progression: 0.25,
    ...overrides,
  }
}

export function makeMultiBookmarksAtLocator(
  bookId: UUID = nextId("book"),
  locator: BookmarkItem["locator"] = {
    kind: "epub",
    spine_index: 0,
    href: "OEBPS/ch1.xhtml",
    target: { kind: "cfi", cfi: "/6/2!/4/2/1:0" },
  },
  count = 2,
  options: {
    readonly labels?: readonly (string | null)[] | undefined
    readonly progression?: number | null | undefined
  } = {}
): BookmarkItem[] {
  const safeCount = Math.max(0, count)
  return Array.from({ length: safeCount }, (_, index) => {
    const timestamp = new Date(
      Date.UTC(2026, 0, 20, 12, 0, index)
    ).toISOString()
    const label =
      options.labels !== undefined
        ? (options.labels[index] ?? null)
        : `Bookmark ${index + 1}`
    return {
      id: createCommandId(),
      book_id: bookId,
      locator: structuredClone(locator),
      progression: options.progression ?? 0.25,
      label,
      created_at: timestamp,
      updated_at: timestamp,
    }
  })
}

export function readyLocalState(
  overrides: Partial<BootstrapState> = {}
): BootstrapState {
  return makeBootstrapState({
    phase: "ready",
    ...overrides,
  })
}

export function startupFailedState(
  overrides: Partial<BootstrapState> = {}
): BootstrapState {
  return makeBootstrapState({
    phase: "startup_failed",
    startupError: makeStartupDiagnostic(),
    ...overrides,
  })
}
