import type {
  BootstrapStateDto_Serialize as BootstrapState,
  ImportPanelSnapshotDto_Serialize as ImportPanelSnapshot,
} from "@shiro/ui-shared/api/bindings"
import {
  CommandError,
  isCommandErrorPayload,
  type CommandErrorPayload,
} from "@shiro/ui-shared/api/ipc-error"
import type {
  GroupCreateInput,
  ManualMergeBooksInput,
  ManualMergeGroupsInput,
  ManualMergeTagsInput,
} from "@shiro/ui-shared/api/library"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import { validateGroupName } from "@shiro/ui-shared/lib/group-tree"
import type {
  BookmarkItem,
  HighlightItem,
} from "@shiro/ui-shared/features/reader/contracts/annotations"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import {
  isValidTagName,
  isValueValid,
  tagHasValue,
} from "@shiro/ui-shared/lib/tag-value-patterns"
import {
  RESERVED_TEMP_NAME_PREFIX,
  type ArchivedBook,
  type ArchivedGroupItem,
  type ArchivedItem,
  type Book,
  type BookDetail,
  type BookGroup,
  type BookMetadata,
  type BookTag,
  type BookTagIndexEntry,
  type ConflictInboxItem,
  type DirtyBookMetadataPatch,
  type GroupTreeNode,
  type ServerDiscoveryInfo,
  type SyncLoginInput,
  type SyncStatusSnapshot,
  type Tag,
  type TagDefinitionInput,
  type TagTreeNode,
  type TagValueRule,
  type UndefineTagStrategy,
  type UUID,
  type WorkspaceBindingInfo,
  type WorkspaceSwitchTarget,
} from "@shiro/ui-shared/lib/types"
import type {
  ClientNotificationEvent,
  LibraryRegion,
  LibraryRegionFrame,
} from "@shiro/ui-shared/region/types"
import {
  makeBook,
  makeBootstrapState,
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeRustErrorEvent,
  makeSyncStatus,
  nextId,
} from "./builders"
import type {
  ChannelSink,
  LibraryRegionProvider,
  RegionHostController,
  RegionInvalidationOptions,
} from "./mock-tauri"

type ImportListener = (snapshot: ImportPanelSnapshot) => void
type RustErrorListener = (event: RustErrorEvent) => void
type SyncStateListener = (status: SyncStatusSnapshot) => void
type ClientNotificationListener = (event: ClientNotificationEvent) => void

export type FakeSyncLoginInput = Omit<SyncLoginInput, "upgradeLocalWorkspace"> & {
  readonly upgradeLocalWorkspace?: boolean | undefined
}

export type BookFormat = "EPUB" | "PDF"

function normalizeBookFormat(bookType: string): BookFormat {
  return bookType.toUpperCase() === "PDF" ? "PDF" : "EPUB"
}

function mergeOptionalMetadataField(
  current: string | null,
  next: string | null | undefined
): string | null {
  if (next === undefined) return current
  if (next === null) return null
  return next.trim().length === 0 ? null : next
}

function normalizeTagFields(tag: Tag): Tag {
  return {
    id: tag.id,
    name: tag.name,
    parent_id: tag.parent_id,
    color: tag.color,
    value_rule: tag.value_rule ?? { kind: "flag_only" },
    created_at: tag.created_at,
    updated_at: tag.updated_at,
  }
}

export class FakeLibrary implements LibraryRegionProvider {
  private books = new Map<string, Book>()
  private metadata = new Map<string, BookMetadata>()
  private archive = new Map<string, ArchivedBook>()
  private archivedGroups = new Map<string, ArchivedGroupItem>()
  private archivedGroupSubtrees = new Map<
    string,
    { childGroups: BookGroup[]; books: ArchivedBook[] }
  >()
  private groups = new Map<string, BookGroup>()
  private tags = new Map<string, Tag>()
  private bindings = new Map<string, Map<string, BookTag>>()
  private bookmarks = new Map<string, BookmarkItem[]>()
  private highlights = new Map<string, HighlightItem[]>()
  private regionHost: RegionHostController | null = null
  private importListeners = new Set<ImportListener>()
  private errorListeners = new Set<RustErrorListener>()
  private syncListeners = new Set<SyncStateListener>()
  private notificationListeners = new Set<ClientNotificationListener>()
  private emittedErrorIds = new Set<string>()
  private appliedCommandIds = new Set<UUID>()
  private recordedCommands: { readonly command: string; readonly commandId: UUID }[] =
    []
  private conflictInbox: ConflictInboxItem[] = []
  private workspaceBinding: WorkspaceBindingInfo = { mode: "unbound_local" }
  private syncStatus: SyncStatusSnapshot = makeSyncStatus()
  private serverRegistry = new Map<string, ServerDiscoveryInfo>()
  private locale: Locale = "en"
  private importSnapshot: ImportPanelSnapshot = makeImportSnapshot({
    revision: 0,
    visible: false,
    tasks: [],
  })
  private pickHandler?: () => Promise<ImportPanelSnapshot>
  private enqueuePathsHandler?: (
    paths: string[]
  ) => Promise<ImportPanelSnapshot>
  private coverBaseUrl = "shiro-cover://localhost/book/"

  bindRegionHost(host: RegionHostController) {
    this.regionHost = host
  }

  unbindRegionHost(host: RegionHostController) {
    if (this.regionHost === host) {
      this.regionHost = null
    }
  }

  setLocale(locale: Locale): this {
    this.locale = locale
    return this
  }

  seedBooks(items: readonly Book[]): this {
    const affectedRegions: LibraryRegion[] = [{ kind: "bookshelf" }]
    for (const book of items) {
      const bookType = normalizeBookFormat(book.book_type)
      const normalized: Book = {
        ...book,
        book_type: bookType,
        file_size: book.file_size ?? 1_048_576,
        group_id: book.group_id ?? null,
      }
      this.books.set(normalized.id, normalized)
      if (!this.metadata.has(normalized.id)) {
        this.metadata.set(normalized.id, {
          book_id: normalized.id,
          subtitle: null,
          authors: [],
          publisher: null,
          published_date: null,
          language: null,
          description: null,
          identifier: null,
          book_type: bookType,
          file_size: normalized.file_size,
          created_at: normalized.created_at,
          updated_at: normalized.updated_at,
        })
      }
      affectedRegions.push({ kind: "book_detail", bookId: normalized.id })
    }
    this.notifyInvalidation(affectedRegions)
    return this
  }

  seedMetadata(items: readonly BookMetadata[]): this {
    const affectedRegions: LibraryRegion[] = []
    for (const item of items) {
      this.metadata.set(item.book_id, {
        ...item,
        book_type: normalizeBookFormat(item.book_type),
        authors: [...item.authors],
      })
      affectedRegions.push({ kind: "book_detail", bookId: item.book_id })
    }
    this.notifyInvalidation(affectedRegions)
    return this
  }

  seedArchive(items: readonly ArchivedBook[]): this {
    const affectedRegions: LibraryRegion[] = [{ kind: "archived_items" }]
    for (const item of items) {
      const normalized: ArchivedBook = {
        ...item,
        book_type: normalizeBookFormat(item.book_type),
        file_size: item.file_size ?? 1_048_576,
        group_id: item.group_id ?? null,
      }
      this.archive.set(normalized.id, normalized)
      affectedRegions.push({ kind: "book_detail", bookId: normalized.id })
    }
    this.notifyInvalidation(affectedRegions)
    return this
  }

  seedArchivedGroups(items: readonly ArchivedGroupItem[]): this {
    for (const item of items) {
      this.archivedGroups.set(item.id, { ...item })
    }
    this.notifyInvalidation([{ kind: "archived_items" }])
    return this
  }

  seedGroups(nodes: readonly GroupTreeNode[]): this {
    const insert = (items: readonly GroupTreeNode[], parentId: string | null) => {
      for (const node of items) {
        const { children, ...group } = node
        this.groups.set(group.id, { ...group, parent_id: parentId })
        insert(children, group.id)
      }
    }
    insert(nodes, null)
    this.notifyInvalidation([{ kind: "group_tree" }])
    return this
  }

  seedTags(nodes: readonly TagTreeNode[]): this {
    const insert = (items: readonly TagTreeNode[], parentId: string | null) => {
      for (const node of items) {
        const { children, ...tag } = node
        this.tags.set(
          tag.id,
          normalizeTagFields({ ...tag, parent_id: parentId })
        )
        insert(children, tag.id)
      }
    }
    insert(nodes, null)
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
    return this
  }

  seedBindings(bookId: string, items: readonly BookTag[]): this {
    const map = new Map<string, BookTag>()
    for (const binding of items) {
      map.set(binding.tag_id, { ...binding })
    }
    this.bindings.set(bookId, map)
    this.notifyInvalidation([
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId },
    ])
    return this
  }

  seedBookmarks(bookId: string, items: readonly BookmarkItem[]): this {
    this.bookmarks.set(
      bookId,
      items.map((item) => structuredClone(item))
    )
    this.notifyInvalidation([{ kind: "book_bookmarks", bookId }])
    return this
  }

  seedHighlights(bookId: string, items: readonly HighlightItem[]): this {
    this.highlights.set(
      bookId,
      items.map((item) => structuredClone(item))
    )
    this.notifyInvalidation([{ kind: "book_highlights", bookId }])
    return this
  }

  completeLocalImport(
    bookOverrides: Partial<Book> = {},
    metadataOverrides?: Partial<BookMetadata>
  ): Book {
    const imported = makeBook({
      ...bookOverrides,
    })
    const normalized: Book = {
      ...imported,
      book_type: normalizeBookFormat(imported.book_type),
    }
    this.books.set(normalized.id, normalized)
    this.metadata.set(normalized.id, {
      book_id: normalized.id,
      subtitle: null,
      authors: [],
      publisher: null,
      published_date: null,
      language: null,
      description: null,
      identifier: null,
      book_type: normalized.book_type,
      file_size: normalized.file_size,
      created_at: normalized.created_at,
      updated_at: normalized.updated_at,
      ...metadataOverrides,
    })
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "book_detail", bookId: normalized.id },
    ])
    return { ...normalized }
  }

  setImportSnapshot(snapshot: ImportPanelSnapshot): this {
    this.importSnapshot = snapshot
    return this
  }

  emitImportSnapshot(snapshot: ImportPanelSnapshot): this {
    this.importSnapshot = snapshot
    for (const listener of [...this.importListeners]) {
      listener(snapshot)
    }
    return this
  }

  setPickHandler(handler: () => Promise<ImportPanelSnapshot>): this {
    this.pickHandler = handler
    return this
  }

  setEnqueuePathsHandler(
    handler: (paths: string[]) => Promise<ImportPanelSnapshot>
  ): this {
    this.enqueuePathsHandler = handler
    return this
  }

  setCoverBaseUrl(urlBase: string): this {
    this.coverBaseUrl = urlBase
    return this
  }

  /**
   * Simulates Rust `ErrorDispatcher::dispatch`: generates a paired
   * `CommandErrorPayload` + `RustErrorEvent`, synchronously emits
   * `shiro://error`, and returns a `CommandError` ready to throw.
   */
  dispatchCommandError(
    overrides: Partial<CommandErrorPayload> & {
      message?: string | undefined
    } = {}
  ): CommandError {
    const { message, ...payloadOverrides } = overrides
    const payload = makeCommandErrorPayload(payloadOverrides)
    this.emitPairedErrorIfNeeded(payload, message)
    return new CommandError(payload)
  }

  subscribeHostEvents(handlers: {
    onImportState: ImportListener
    onRustError: RustErrorListener
    onSyncState?: SyncStateListener | undefined
    onClientNotification?: ClientNotificationListener | undefined
  }): () => void {
    this.importListeners.add(handlers.onImportState)
    this.errorListeners.add(handlers.onRustError)
    if (handlers.onSyncState) {
      this.syncListeners.add(handlers.onSyncState)
    }
    if (handlers.onClientNotification) {
      this.notificationListeners.add(handlers.onClientNotification)
    }
    return () => {
      this.importListeners.delete(handlers.onImportState)
      this.errorListeners.delete(handlers.onRustError)
      if (handlers.onSyncState) {
        this.syncListeners.delete(handlers.onSyncState)
      }
      if (handlers.onClientNotification) {
        this.notificationListeners.delete(handlers.onClientNotification)
      }
    }
  }

  getRecordedCommandIds(command?: string): UUID[] {
    if (!command) {
      return this.recordedCommands.map((entry) => entry.commandId)
    }
    return this.recordedCommands
      .filter((entry) => entry.command === command)
      .map((entry) => entry.commandId)
  }

  hasAppliedCommandId(commandId: UUID): boolean {
    return this.appliedCommandIds.has(commandId)
  }

  seedConflictInbox(items: readonly ConflictInboxItem[]): this {
    this.conflictInbox = items.map((item) => ({ ...item }))
    this.emitClientNotification({
      event: "conflict_inbox_updated",
      payload: this.getConflictInbox(),
    })
    return this
  }

  getConflictInbox(): ConflictInboxItem[] {
    return this.conflictInbox.map((item) => ({ ...item }))
  }

  getWorkspaceBinding(): WorkspaceBindingInfo {
    return structuredClone(this.workspaceBinding)
  }

  setWorkspaceBinding(binding: WorkspaceBindingInfo): this {
    this.workspaceBinding = structuredClone(binding)
    return this
  }

  getSyncStatus(): SyncStatusSnapshot {
    return structuredClone(this.syncStatus)
  }

  setSyncStatus(status: SyncStatusSnapshot): this {
    this.syncStatus = structuredClone(status)
    return this
  }

  emitSyncStatus(status: SyncStatusSnapshot): this {
    this.syncStatus = structuredClone(status)
    for (const listener of [...this.syncListeners]) {
      listener(structuredClone(this.syncStatus))
    }
    this.emitClientNotification({
      event: "sync_status_updated",
      payload: structuredClone(this.syncStatus),
    })
    return this
  }

  emitClientNotification(event: ClientNotificationEvent): this {
    for (const listener of [...this.notificationListeners]) {
      listener(structuredClone(event))
    }
    return this
  }

  setServerDiscovery(serverUrl: string, info: ServerDiscoveryInfo): this {
    this.serverRegistry.set(serverUrl.trim(), structuredClone(info))
    return this
  }

  buildBootstrapState(
    overrides: Partial<BootstrapState> = {}
  ): BootstrapState {
    return makeBootstrapState({
      locale: this.locale,
      coverUrlBase: this.coverBaseUrl,
      workspaceBinding: this.getWorkspaceBinding(),
      syncStatus: this.getSyncStatus(),
      conflictInboxCount: this.conflictInbox.length,
      ...overrides,
    })
  }

  listenSyncState = async (
    handler: SyncStateListener
  ): Promise<() => void> => {
    this.syncListeners.add(handler)
    return () => {
      this.syncListeners.delete(handler)
    }
  }

  listenClientNotifications = async (
    handler: ClientNotificationListener
  ): Promise<() => void> => {
    this.notificationListeners.add(handler)
    return () => {
      this.notificationListeners.delete(handler)
    }
  }

  listenRustErrors = async (
    handler: RustErrorListener
  ): Promise<() => void> => {
    this.errorListeners.add(handler)
    return () => {
      this.errorListeners.delete(handler)
    }
  }

  getBooks(): Book[] {
    return [...this.books.values()].map((book) => ({ ...book }))
  }

  getArchive(): ArchivedBook[] {
    return [...this.archive.values()].map((item) => ({ ...item }))
  }

  getGroups(): BookGroup[] {
    return [...this.groups.values()].map((item) => ({ ...item }))
  }

  getArchivedGroups(): ArchivedGroupItem[] {
    return [...this.archivedGroups.values()].map((item) => ({ ...item }))
  }

  getTags(): Tag[] {
    return [...this.tags.values()].map((tag) => ({ ...tag }))
  }

  getTagTree(): TagTreeNode[] {
    return this.buildTagTree(null)
  }

  getBookTags(bookId: string): BookTag[] {
    return [...(this.bindings.get(bookId)?.values() ?? [])].map((item) => ({
      ...item,
    }))
  }

  getBookMetadata(id: string): BookMetadata | null {
    const book = this.books.get(id)
    if (!book) return null
    return this.ensureMetadataForBook(book)
  }

  getBookDetail(id: string): BookDetail | null {
    return this.projectBookDetail(id)
  }

  projectBookshelf(): Book[] {
    return this.getBooks()
  }

  projectArchivedItems(): ArchivedItem[] {
    return [
      ...[...this.archivedGroups.values()].map((item) => ({ ...item })),
      ...[...this.archive.values()].map((item) => ({
        kind: "book" as const,
        ...item,
      })),
    ]
  }

  projectGroupTree(): GroupTreeNode[] {
    return this.buildGroupTree(null)
  }

  projectTagTree(): TagTreeNode[] {
    return this.buildTagTree(null)
  }

  projectBookshelfTagIndex(): BookTagIndexEntry[] {
    const entries: BookTagIndexEntry[] = []
    for (const book of this.books.values()) {
      const tags = this.getBookTags(book.id)
      if (tags.length > 0) {
        entries.push({
          book_id: book.id,
          tags,
        })
      }
    }
    return entries
  }

  projectBookDetail(bookId: string): BookDetail | null {
    const book = this.books.get(bookId)
    if (!book) {
      return null
    }
    return {
      title: book.title,
      file_hash: book.file_hash,
      group_id: book.group_id,
      metadata: this.ensureMetadataForBook(book),
      tags: this.getBookTags(bookId),
    }
  }

  projectBookBookmarks(bookId: string): BookmarkItem[] {
    if (this.archive.has(bookId)) {
      return []
    }
    return (this.bookmarks.get(bookId) ?? []).map((item) =>
      structuredClone(item)
    )
  }

  projectBookHighlights(bookId: string): HighlightItem[] {
    if (this.archive.has(bookId)) {
      return []
    }
    return (this.highlights.get(bookId) ?? []).map((item) =>
      structuredClone(item)
    )
  }

  isBookArchived(bookId: string): boolean {
    return this.archive.has(bookId)
  }

  librarySessionConnect = async (
    channel: ChannelSink<LibraryRegionFrame>
  ): Promise<void> => {
    this.regionHost?.connectSession(channel)
  }

  librarySubscribe = async (region: LibraryRegion): Promise<void> => {
    this.regionHost?.subscribeRegion(region)
  }

  libraryUnsubscribe = async (region: LibraryRegion): Promise<void> => {
    this.regionHost?.unsubscribeRegion(region)
  }

  bookRename = async (
    id: string,
    title: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("book_rename", commandId)
    if (cmdId === null) return
    const current = this.requireBook(id)
    const trimmed = title.trim()
    if (!trimmed) {
      throw this.dispatchCommandError({
        key: "library.book.missing_title",
        itemId: id,
      })
    }
    if (trimmed.startsWith(RESERVED_TEMP_NAME_PREFIX)) {
      throw this.dispatchCommandError({
        key: "library.book.invalid_title_format",
        itemId: id,
      })
    }
    for (const existing of this.books.values()) {
      if (
        existing.id !== id &&
        existing.group_id === current.group_id &&
        existing.title === trimmed
      ) {
        throw this.dispatchCommandError({
          key: "library.book.title_conflict",
          itemId: id,
        })
      }
    }
    const updatedAt = new Date().toISOString()
    this.books.set(id, {
      ...current,
      title: trimmed,
      updated_at: updatedAt,
    })
    const meta = this.metadata.get(id)
    if (meta) {
      this.metadata.set(id, { ...meta, updated_at: updatedAt })
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "archived_items" },
      { kind: "book_detail", bookId: id },
    ])
  }

  bookMetadataEdit = async (
    id: string,
    patch: DirtyBookMetadataPatch,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("book_metadata_edit", commandId)
    if (cmdId === null) return
    const book = this.requireBook(id)
    const current = this.ensureMetadataForBook(book)
    this.metadata.set(id, {
      ...current,
      subtitle: mergeOptionalMetadataField(current.subtitle, patch.subtitle),
      authors:
        patch.authors !== undefined
          ? [...patch.authors]
          : [...current.authors],
      publisher: mergeOptionalMetadataField(current.publisher, patch.publisher),
      published_date: mergeOptionalMetadataField(
        current.published_date,
        patch.published_date
      ),
      language: mergeOptionalMetadataField(current.language, patch.language),
      description: mergeOptionalMetadataField(
        current.description,
        patch.description
      ),
      identifier: mergeOptionalMetadataField(
        current.identifier,
        patch.identifier
      ),
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "book_detail", bookId: id }])
  }

  booksArchive = async (
    ids: readonly string[],
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("books_archive", commandId)
    if (cmdId === null) return
    const selected = ids.map((id) => this.requireBook(id))
    const archivedAt = new Date().toISOString()
    const affectedRegions: LibraryRegion[] = [
      { kind: "bookshelf" },
      { kind: "archived_items" },
      { kind: "bookshelf_tag_index" },
    ]
    for (const book of selected) {
      this.books.delete(book.id)
      this.archive.set(book.id, { ...book, archived_at: archivedAt })
      affectedRegions.push(
        { kind: "book_detail", bookId: book.id },
        { kind: "book_bookmarks", bookId: book.id },
        { kind: "book_highlights", bookId: book.id }
      )
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(affectedRegions)
  }

  archivedBooksRestore = async (
    ids: readonly string[],
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand(
      "archived_books_restore",
      commandId
    )
    if (cmdId === null) return
    const operationId = nextId("op")
    for (const id of ids) {
      const archived = this.archive.get(id)
      if (!archived) {
        const key = this.books.has(id)
          ? "library.book.not_archived"
          : "library.book.not_found"
        this.dispatchCommandError({
          operationId,
          key,
          itemId: id,
        })
        continue
      }
      let restoredTitle: string
      const targetGroupId =
        archived.group_id !== null && this.groups.has(archived.group_id)
          ? archived.group_id
          : null
      try {
        restoredTitle = this.resolveRestoreTitle(
          archived.title,
          targetGroupId,
          operationId,
          id
        )
      } catch (error) {
        if (error instanceof CommandError) {
          continue
        }
        throw error
      }
      const { archived_at: archivedAt, ...book } = archived
      this.archive.delete(id)
      this.books.set(id, {
        ...book,
        group_id: targetGroupId,
        title: restoredTitle,
        updated_at: archivedAt,
      })
      this.notifyInvalidation([
        { kind: "bookshelf" },
        { kind: "archived_items" },
        { kind: "bookshelf_tag_index" },
        { kind: "book_detail", bookId: id },
        { kind: "book_bookmarks", bookId: id },
        { kind: "book_highlights", bookId: id },
      ])
    }
    this.appliedCommandIds.add(cmdId)
  }

  archivedBooksPurge = async (
    ids: readonly string[],
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("archived_books_purge", commandId)
    if (cmdId === null) return
    for (const id of ids) {
      this.requireArchived(id)
    }
    for (const id of ids) {
      this.archive.delete(id)
      this.metadata.delete(id)
      this.bindings.delete(id)
      this.bookmarks.delete(id)
      this.highlights.delete(id)
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "archived_items" }])
  }

  groupCreate = async (
    input: GroupCreateInput,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("group_create", commandId)
    if (cmdId === null) return
    const nameError = validateGroupName(input.name)
    if (nameError === "empty") {
      throw this.dispatchCommandError({
        key: "library.group.missing_name",
      })
    }
    if (nameError === "invalid_format" || nameError === "reserved_prefix") {
      throw this.dispatchCommandError({
        key: "library.group.invalid_name_format",
      })
    }
    if (input.parent_id !== null && !this.groups.has(input.parent_id)) {
      throw this.dispatchCommandError({
        key: "library.group.parent_not_found",
        itemId: input.parent_id,
      })
    }
    this.ensureNoGroupSiblingConflict(input.parent_id, input.name, null)
    const now = new Date().toISOString()
    const created: BookGroup = {
      id: input.id,
      name: input.name,
      parent_id: input.parent_id,
      created_at: now,
      updated_at: now,
    }
    this.groups.set(created.id, created)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupRename = async (
    id: string,
    name: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("group_rename", commandId)
    if (cmdId === null) return
    const current = this.requireActiveGroup(id)
    const nameError = validateGroupName(name)
    if (nameError === "empty") {
      throw this.dispatchCommandError({
        key: "library.group.missing_name",
        itemId: id,
      })
    }
    if (nameError === "invalid_format" || nameError === "reserved_prefix") {
      throw this.dispatchCommandError({
        key: "library.group.invalid_name_format",
        itemId: id,
      })
    }
    if (current.name === name) {
      throw this.dispatchCommandError({
        key: "library.group.name_unchanged",
        itemId: id,
      })
    }
    this.ensureNoGroupSiblingConflict(current.parent_id, name, id)
    this.groups.set(id, {
      ...current,
      name,
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupMove = async (
    id: string,
    parentId: string | null,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("group_move", commandId)
    if (cmdId === null) return
    const current = this.requireActiveGroup(id)
    if (parentId === id) {
      throw this.dispatchCommandError({
        key: "library.group.invalid_move",
        itemId: id,
      })
    }
    if (parentId !== null && !this.groups.has(parentId)) {
      throw this.dispatchCommandError({
        key: "library.group.parent_not_found",
        itemId: parentId,
      })
    }
    if (current.parent_id === parentId) {
      throw this.dispatchCommandError({
        key: "library.group.invalid_move",
        itemId: id,
      })
    }
    let ancestor = parentId
    while (ancestor !== null) {
      if (ancestor === id) {
        throw this.dispatchCommandError({
          key: "library.group.invalid_move",
          itemId: id,
        })
      }
      ancestor = this.groups.get(ancestor)?.parent_id ?? null
    }
    this.ensureNoGroupSiblingConflict(parentId, current.name, id)
    this.groups.set(id, {
      ...current,
      parent_id: parentId,
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupDissolve = async (
    id: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("group_dissolve", commandId)
    if (cmdId === null) return
    const current = this.requireActiveGroup(id)
    const childGroups = [...this.groups.values()].filter(
      (group) => group.parent_id === id
    )
    const directBooks = [...this.books.values()].filter(
      (book) => book.group_id === id
    )
    for (const child of childGroups) {
      this.ensureNoGroupSiblingConflict(current.parent_id, child.name, id)
    }
    const parentBooks = [...this.books.values()].filter(
      (book) => book.group_id === current.parent_id
    )
    const parentTitles = new Set(parentBooks.map((book) => book.title))
    for (const book of directBooks) {
      if (parentTitles.has(book.title)) {
        throw this.dispatchCommandError({
          key: "library.book.title_conflict",
          itemId: book.id,
        })
      }
      parentTitles.add(book.title)
    }
    const now = new Date().toISOString()
    for (const child of childGroups) {
      this.groups.set(child.id, {
        ...child,
        parent_id: current.parent_id,
        updated_at: now,
      })
    }
    for (const book of directBooks) {
      this.books.set(book.id, {
        ...book,
        group_id: current.parent_id,
        updated_at: now,
      })
    }
    let updatedArchived = false
    for (const [bookId, archived] of this.archive.entries()) {
      if (archived.group_id === id) {
        this.archive.set(bookId, { ...archived, group_id: current.parent_id })
        updatedArchived = true
      }
    }
    for (const [groupId, archived] of this.archivedGroups.entries()) {
      if (archived.parent_id === id) {
        this.archivedGroups.set(groupId, {
          ...archived,
          parent_id: current.parent_id,
        })
        updatedArchived = true
      }
    }
    this.groups.delete(id)
    const affected: LibraryRegion[] = [{ kind: "group_tree" }]
    if (directBooks.length > 0) {
      affected.push(
        { kind: "bookshelf" },
        ...directBooks.map((book) => ({
          kind: "book_detail" as const,
          bookId: book.id,
        }))
      )
    }
    if (updatedArchived) {
      affected.push({ kind: "archived_items" })
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(affected)
  }

  groupArchive = async (
    id: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("group_archive", commandId)
    if (cmdId === null) return
    const rootGroup = this.requireActiveGroup(id)
    const subtreeGroupIds = this.collectActiveGroupSubtreeIds(id)
    const subtreeSet = new Set(subtreeGroupIds)
    const childGroups = subtreeGroupIds
      .filter((groupId) => groupId !== id)
      .map((groupId) => this.groups.get(groupId)!)
    const subordinateBooks = [...this.books.values()].filter(
      (book) => book.group_id !== null && subtreeSet.has(book.group_id)
    )
    const archivedAt = new Date().toISOString()

    for (const groupId of subtreeGroupIds) {
      this.groups.delete(groupId)
    }
    const archivedSubordinateBooks: ArchivedBook[] = subordinateBooks.map(
      (book) => {
        this.books.delete(book.id)
        return { ...book, archived_at: archivedAt }
      }
    )
    const previewBookIds = [...archivedSubordinateBooks]
      .sort((a, b) => {
        const aDepth = a.group_id === id ? 0 : 1
        const bDepth = b.group_id === id ? 0 : 1
        if (aDepth !== bDepth) return aDepth - bDepth
        const timeDiff =
          (Date.parse(b.updated_at) || 0) - (Date.parse(a.updated_at) || 0)
        return timeDiff || a.id.localeCompare(b.id)
      })
      .slice(0, 4)
      .map((book) => book.id)

    this.archivedGroups.set(id, {
      kind: "group",
      ...rootGroup,
      archived_at: archivedAt,
      child_group_count: childGroups.length,
      book_count: archivedSubordinateBooks.length,
      preview_book_ids: previewBookIds,
    })
    this.archivedGroupSubtrees.set(id, {
      childGroups,
      books: archivedSubordinateBooks,
    })

    const affected: LibraryRegion[] = [
      { kind: "group_tree" },
      { kind: "archived_items" },
    ]
    if (archivedSubordinateBooks.length > 0) {
      affected.push({ kind: "bookshelf" }, { kind: "bookshelf_tag_index" })
      for (const book of archivedSubordinateBooks) {
        affected.push(
          { kind: "book_detail", bookId: book.id },
          { kind: "book_bookmarks", bookId: book.id },
          { kind: "book_highlights", bookId: book.id }
        )
      }
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(affected)
  }

  archivedGroupsRestore = async (
    ids: readonly string[],
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand(
      "archived_groups_restore",
      commandId
    )
    if (cmdId === null) return
    const operationId = nextId("op")
    for (const id of ids) {
      const archived = this.archivedGroups.get(id)
      if (!archived) {
        const key = this.groups.has(id)
          ? "library.group.not_archived"
          : this.isSubordinateArchivedGroup(id)
            ? "library.group.archived_with_parent"
            : "library.group.not_found"
        this.dispatchCommandError({
          operationId,
          key,
          itemId: id,
        })
        continue
      }

      const targetParentId =
        archived.parent_id !== null && this.groups.has(archived.parent_id)
          ? archived.parent_id
          : null
      const restoredName = this.resolveRestoreGroupName(
        archived.name,
        targetParentId,
        operationId,
        id
      )
      const subtree = this.archivedGroupSubtrees.get(id)
      const now = new Date().toISOString()

      this.archivedGroups.delete(id)
      this.archivedGroupSubtrees.delete(id)
      this.groups.set(id, {
        id: archived.id,
        name: restoredName,
        parent_id: targetParentId,
        created_at: archived.created_at,
        updated_at: now,
      })

      const restoredBooks = subtree?.books ?? []
      for (const child of subtree?.childGroups ?? []) {
        this.groups.set(child.id, { ...child, updated_at: now })
      }
      for (const archivedBook of restoredBooks) {
        this.books.set(archivedBook.id, {
          id: archivedBook.id,
          title: archivedBook.title,
          file_hash: archivedBook.file_hash,
          book_type: archivedBook.book_type,
          file_size: archivedBook.file_size,
          page_count: archivedBook.page_count,
          group_id: archivedBook.group_id,
          created_at: archivedBook.created_at,
          updated_at: now,
        })
      }

      const affected: LibraryRegion[] = [
        { kind: "group_tree" },
        { kind: "archived_items" },
      ]
      if (restoredBooks.length > 0) {
        affected.push({ kind: "bookshelf" }, { kind: "bookshelf_tag_index" })
        for (const book of restoredBooks) {
          affected.push(
            { kind: "book_detail", bookId: book.id },
            { kind: "book_bookmarks", bookId: book.id },
            { kind: "book_highlights", bookId: book.id }
          )
        }
      }
      this.notifyInvalidation(affected)
    }
    this.appliedCommandIds.add(cmdId)
  }

  archivedGroupsPurge = async (
    ids: readonly string[],
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand(
      "archived_groups_purge",
      commandId
    )
    if (cmdId === null) return
    for (const id of ids) {
      if (!this.archivedGroups.has(id)) {
        const key = this.groups.has(id)
          ? "library.group.not_archived"
          : this.isSubordinateArchivedGroup(id)
            ? "library.group.archived_with_parent"
            : "library.group.not_found"
        throw this.dispatchCommandError({
          key,
          itemId: id,
        })
      }
    }

    const deletedGroupIds = new Set<string>(ids)
    for (const id of ids) {
      const subtree = this.archivedGroupSubtrees.get(id)
      for (const child of subtree?.childGroups ?? []) {
        deletedGroupIds.add(child.id)
      }
    }

    for (const [bookId, archived] of this.archive.entries()) {
      if (archived.group_id !== null && deletedGroupIds.has(archived.group_id)) {
        this.archive.set(bookId, { ...archived, group_id: null })
      }
    }
    for (const [groupId, archived] of this.archivedGroups.entries()) {
      if (
        !deletedGroupIds.has(groupId) &&
        archived.parent_id !== null &&
        deletedGroupIds.has(archived.parent_id)
      ) {
        this.archivedGroups.set(groupId, { ...archived, parent_id: null })
      }
    }

    for (const id of ids) {
      const subtree = this.archivedGroupSubtrees.get(id)
      for (const book of subtree?.books ?? []) {
        this.metadata.delete(book.id)
        this.bindings.delete(book.id)
        this.bookmarks.delete(book.id)
        this.highlights.delete(book.id)
      }
      this.archivedGroups.delete(id)
      this.archivedGroupSubtrees.delete(id)
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "archived_items" }])
  }

  booksMoveToGroup = async (
    bookIds: readonly string[],
    groupId: string | null,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("books_move_to_group", commandId)
    if (cmdId === null) return
    if (groupId !== null && !this.groups.has(groupId)) {
      const key =
        this.archivedGroups.has(groupId) ||
        this.isSubordinateArchivedGroup(groupId)
          ? "library.group.already_archived"
          : "library.group.not_found"
      throw this.dispatchCommandError({
        key,
        itemId: groupId,
      })
    }
    const targetBooks = bookIds.map((id) => this.requireBook(id))
    const movingBooks = targetBooks.filter((book) => book.group_id !== groupId)
    if (movingBooks.length === 0) {
      this.appliedCommandIds.add(cmdId)
      return
    }

    const occupiedTitles = new Set(
      [...this.books.values()]
        .filter((book) => book.group_id === groupId)
        .map((book) => book.title)
    )
    for (const book of movingBooks) {
      if (occupiedTitles.has(book.title)) {
        throw this.dispatchCommandError({
          key: "library.book.title_conflict",
          itemId: book.id,
        })
      }
      occupiedTitles.add(book.title)
    }

    const now = new Date().toISOString()
    for (const book of movingBooks) {
      this.books.set(book.id, {
        ...book,
        group_id: groupId,
        updated_at: now,
      })
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf" },
      ...movingBooks.map((book) => ({
        kind: "book_detail" as const,
        bookId: book.id,
      })),
    ])
  }

  tagDefine = async (
    definition: TagDefinitionInput,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("tag_define", commandId)
    if (cmdId === null) return
    if (definition.name.trim().length === 0) {
      throw this.dispatchCommandError({
        key: "library.tag.missing_name",
        itemId: definition.id,
      })
    }
    if (
      definition.name.startsWith(RESERVED_TEMP_NAME_PREFIX) ||
      !isValidTagName(definition.name)
    ) {
      throw this.dispatchCommandError({
        key: "library.tag.invalid_name_format",
        itemId: definition.id,
      })
    }
    if (this.tags.has(definition.id)) {
      throw this.dispatchCommandError({
        key: "library.tag.sibling_name_conflict",
        itemId: definition.id,
        message: "Tag already exists and its TagValueRule is immutable.",
      })
    }
    if (definition.parent_id && !this.tags.has(definition.parent_id)) {
      throw this.dispatchCommandError({
        key: "library.tag.parent_not_found",
        itemId: definition.parent_id,
      })
    }
    this.ensureNoSiblingConflict(definition.parent_id, definition.name, null)
    const valueRule: TagValueRule = definition.value_rule ?? {
      kind: "flag_only",
    }
    const now = new Date().toISOString()
    const created: Tag = {
      id: definition.id,
      name: definition.name,
      parent_id: definition.parent_id,
      color: definition.color,
      value_rule: valueRule,
      created_at: now,
      updated_at: now,
    }
    this.tags.set(created.id, created)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "tag_tree" }])
  }

  tagRename = async (
    id: string,
    name: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("tag_rename", commandId)
    if (cmdId === null) return
    const current = this.requireTag(id)
    if (name.trim().length === 0) {
      throw this.dispatchCommandError({
        key: "library.tag.missing_name",
        itemId: id,
      })
    }
    if (name.startsWith(RESERVED_TEMP_NAME_PREFIX) || !isValidTagName(name)) {
      throw this.dispatchCommandError({
        key: "library.tag.invalid_name_format",
        itemId: id,
      })
    }
    this.ensureNoSiblingConflict(current.parent_id, name, id)
    this.tags.set(id, {
      ...current,
      name,
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagRecolor = async (
    id: string,
    color: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("tag_recolor", commandId)
    if (cmdId === null) return
    const current = this.requireTag(id)
    this.tags.set(id, {
      ...current,
      color,
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagMove = async (
    id: string,
    parentId: string | null,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("tag_move", commandId)
    if (cmdId === null) return
    const current = this.requireTag(id)
    let ancestor = parentId
    while (ancestor) {
      if (ancestor === id) {
        throw this.dispatchCommandError({
          code: 2216,
          key: "library.tag.invalid_move",
          itemId: id,
        })
      }
      ancestor = this.requireTag(ancestor).parent_id
    }
    this.ensureNoSiblingConflict(parentId, current.name, id)
    this.tags.set(id, {
      ...current,
      parent_id: parentId,
      updated_at: new Date().toISOString(),
    })
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagUndefine = async (
    id: string,
    strategy: UndefineTagStrategy,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("tag_undefine", commandId)
    if (cmdId === null) return
    this.removeTag(id, strategy === "CASCADE")
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(
      [{ kind: "tag_tree" }, { kind: "bookshelf_tag_index" }],
      { includeAllActiveBookDetails: true }
    )
  }

  bookTagBind = async (
    bookId: string,
    binding: BookTag,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("book_tag_bind", commandId)
    if (cmdId === null) return
    this.requireBook(bookId)
    const tag = this.requireTag(binding.tag_id)
    const rule: TagValueRule = tag.value_rule ?? { kind: "flag_only" }
    const expectsValue = tagHasValue({ value_rule: rule })
    if (!expectsValue) {
      if (binding.value !== null && binding.value !== "") {
        throw this.dispatchCommandError({
          key: "library.tag.value_not_allowed",
          itemId: tag.id,
        })
      }
    } else if (binding.value === null || binding.value === "") {
      throw this.dispatchCommandError({
        key: "library.tag.value_required",
        itemId: tag.id,
      })
    } else if (!isValueValid(rule, binding.value)) {
      throw this.dispatchCommandError({
        key: "library.tag.value_regex_mismatch",
        itemId: tag.id,
      })
    }
    const map = this.bindings.get(bookId) ?? new Map<string, BookTag>()
    map.set(binding.tag_id, {
      tag_id: binding.tag_id,
      value: expectsValue ? binding.value : null,
    })
    this.bindings.set(bookId, map)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId },
    ])
  }

  bookTagUnbind = async (
    bookId: string,
    tagId: string,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("book_tag_unbind", commandId)
    if (cmdId === null) return
    this.requireBook(bookId)
    this.bindings.get(bookId)?.delete(tagId)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId },
    ])
  }

  mergeBook = async (
    sourceBookId: UUID,
    targetBookId: UUID,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("merge_books", commandId)
    if (cmdId === null) return
    if (sourceBookId === targetBookId) {
      throw this.dispatchCommandError({
        key: "library.book.invalid_id",
        itemId: sourceBookId,
      })
    }
    this.requireBook(sourceBookId)
    this.requireBook(targetBookId)
    const sourceBindings = this.bindings.get(sourceBookId)
    if (sourceBindings) {
      const targetBindings =
        this.bindings.get(targetBookId) ?? new Map<string, BookTag>()
      for (const [tagId, binding] of sourceBindings.entries()) {
        if (!targetBindings.has(tagId)) {
          targetBindings.set(tagId, { ...binding })
        }
      }
      this.bindings.set(targetBookId, targetBindings)
    }
    const sourceBookmarks = this.bookmarks.get(sourceBookId) ?? []
    if (sourceBookmarks.length > 0) {
      const targetBookmarks = this.bookmarks.get(targetBookId) ?? []
      this.bookmarks.set(targetBookId, [
        ...targetBookmarks,
        ...sourceBookmarks.map((item) => ({
          ...structuredClone(item),
          book_id: targetBookId,
        })),
      ])
    }
    const sourceHighlights = this.highlights.get(sourceBookId) ?? []
    if (sourceHighlights.length > 0) {
      const targetHighlights = this.highlights.get(targetBookId) ?? []
      this.highlights.set(targetBookId, [
        ...targetHighlights,
        ...sourceHighlights.map((item) => ({
          ...structuredClone(item),
          book_id: targetBookId,
        })),
      ])
    }
    this.books.delete(sourceBookId)
    this.metadata.delete(sourceBookId)
    this.bindings.delete(sourceBookId)
    this.bookmarks.delete(sourceBookId)
    this.highlights.delete(sourceBookId)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId: sourceBookId },
      { kind: "book_detail", bookId: targetBookId },
      { kind: "book_bookmarks", bookId: sourceBookId },
      { kind: "book_bookmarks", bookId: targetBookId },
      { kind: "book_highlights", bookId: sourceBookId },
      { kind: "book_highlights", bookId: targetBookId },
    ])
  }

  mergeBooks = async (
    input: ManualMergeBooksInput,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    for (const [index, sourceBookId] of input.mergeBookIds.entries()) {
      await this.mergeBook(
        sourceBookId,
        input.keepBookId,
        index === 0 ? commandId : createCommandId()
      )
    }
  }

  mergeGroup = async (
    sourceGroupId: UUID,
    targetGroupId: UUID,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("merge_groups", commandId)
    if (cmdId === null) return
    if (sourceGroupId === targetGroupId) {
      throw this.dispatchCommandError({
        key: "library.group.invalid_move",
        itemId: sourceGroupId,
      })
    }
    this.requireActiveGroup(sourceGroupId)
    this.requireActiveGroup(targetGroupId)
    let ancestor: string | null = targetGroupId
    while (ancestor !== null) {
      if (ancestor === sourceGroupId) {
        throw this.dispatchCommandError({
          key: "library.group.invalid_move",
          itemId: sourceGroupId,
        })
      }
      ancestor = this.groups.get(ancestor)?.parent_id ?? null
    }
    const now = new Date().toISOString()
    const affected: LibraryRegion[] = [{ kind: "group_tree" }]
    for (const child of [...this.groups.values()]) {
      if (child.parent_id !== sourceGroupId) continue
      this.ensureNoGroupSiblingConflict(targetGroupId, child.name, child.id)
      this.groups.set(child.id, {
        ...child,
        parent_id: targetGroupId,
        updated_at: now,
      })
    }
    const movedBooks: Book[] = []
    for (const book of [...this.books.values()]) {
      if (book.group_id !== sourceGroupId) continue
      this.books.set(book.id, {
        ...book,
        group_id: targetGroupId,
        updated_at: now,
      })
      movedBooks.push(book)
    }
    let updatedArchived = false
    for (const [bookId, archived] of this.archive.entries()) {
      if (archived.group_id === sourceGroupId) {
        this.archive.set(bookId, { ...archived, group_id: targetGroupId })
        updatedArchived = true
      }
    }
    for (const [groupId, archived] of this.archivedGroups.entries()) {
      if (archived.parent_id === sourceGroupId) {
        this.archivedGroups.set(groupId, {
          ...archived,
          parent_id: targetGroupId,
        })
        updatedArchived = true
      }
    }
    this.groups.delete(sourceGroupId)
    if (movedBooks.length > 0) {
      affected.push(
        { kind: "bookshelf" },
        ...movedBooks.map((book) => ({
          kind: "book_detail" as const,
          bookId: book.id,
        }))
      )
    }
    if (updatedArchived) {
      affected.push({ kind: "archived_items" })
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(affected)
  }

  mergeGroups = async (
    input: ManualMergeGroupsInput,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    for (const [index, sourceGroupId] of input.mergeGroupIds.entries()) {
      await this.mergeGroup(
        sourceGroupId,
        input.keepGroupId,
        index === 0 ? commandId : createCommandId()
      )
    }
  }

  mergeTag = async (
    sourceTagId: UUID,
    targetTagId: UUID,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand("merge_tags", commandId)
    if (cmdId === null) return
    if (sourceTagId === targetTagId) {
      throw this.dispatchCommandError({
        key: "library.tag.invalid_move",
        itemId: sourceTagId,
      })
    }
    this.requireTag(sourceTagId)
    const targetTag = this.requireTag(targetTagId)
    let ancestor: string | null = targetTagId
    while (ancestor !== null) {
      if (ancestor === sourceTagId) {
        throw this.dispatchCommandError({
          key: "library.tag.invalid_move",
          itemId: sourceTagId,
        })
      }
      ancestor = this.tags.get(ancestor)?.parent_id ?? null
    }
    const targetRule: TagValueRule = targetTag.value_rule ?? {
      kind: "flag_only",
    }
    const targetHasValue = tagHasValue({ value_rule: targetRule })
    for (const map of this.bindings.values()) {
      const sourceBinding = map.get(sourceTagId)
      if (!sourceBinding) continue
      map.delete(sourceTagId)
      if (!map.has(targetTagId)) {
        const adaptedValue = targetHasValue ? sourceBinding.value : null
        if (
          !targetHasValue ||
          (adaptedValue !== null && isValueValid(targetRule, adaptedValue))
        ) {
          map.set(targetTagId, { tag_id: targetTagId, value: adaptedValue })
        }
      }
    }
    const now = new Date().toISOString()
    for (const child of [...this.tags.values()]) {
      if (child.parent_id !== sourceTagId) continue
      this.ensureNoSiblingConflict(targetTagId, child.name, child.id)
      this.tags.set(child.id, {
        ...child,
        parent_id: targetTagId,
        updated_at: now,
      })
    }
    this.tags.delete(sourceTagId)
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation(
      [{ kind: "tag_tree" }, { kind: "bookshelf_tag_index" }],
      { includeAllActiveBookDetails: true }
    )
  }

  mergeTags = async (
    input: ManualMergeTagsInput,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    for (const [index, sourceTagId] of input.mergeTagIds.entries()) {
      await this.mergeTag(
        sourceTagId,
        input.keepTagId,
        index === 0 ? commandId : createCommandId()
      )
    }
  }

  conflictInboxList = async (): Promise<ConflictInboxItem[]> =>
    this.getConflictInbox()

  conflictInboxDismiss = async (
    targetCommandId: UUID,
    commandId: UUID = createCommandId()
  ): Promise<void> => {
    const cmdId = this.beginIdempotentCommand(
      "conflict_inbox_dismiss",
      commandId
    )
    if (cmdId === null) return
    this.conflictInbox = this.conflictInbox.filter(
      (item) => item.commandId !== targetCommandId
    )
    this.appliedCommandIds.add(cmdId)
    this.emitClientNotification({
      event: "conflict_inbox_updated",
      payload: this.getConflictInbox(),
    })
  }

  syncDiscoverServer = async (
    serverUrl: string
  ): Promise<ServerDiscoveryInfo> => {
    const normalized = serverUrl.trim()
    if (!normalized) {
      throw this.dispatchCommandError({ key: "client.config.invalid" })
    }
    const cached = this.serverRegistry.get(normalized)
    if (cached) {
      return structuredClone(cached)
    }
    const created: ServerDiscoveryInfo = {
      serverUrl: normalized,
      systemInfo: {
        server_id: nextId("server"),
        protocol_version: 1,
      },
    }
    this.serverRegistry.set(normalized, created)
    return structuredClone(created)
  }

  syncLogin = async (
    input: FakeSyncLoginInput,
    commandId: UUID = createCommandId()
  ): Promise<BootstrapState> => {
    const cmdId = this.beginIdempotentCommand("sync_login", commandId)
    if (cmdId === null) return this.buildBootstrapState()
    if (!input.serverUrl.trim() || !input.username.trim()) {
      throw this.dispatchCommandError({ key: "client.config.invalid" })
    }
    const discovered = await this.syncDiscoverServer(input.serverUrl)
    this.workspaceBinding = {
      mode: "bound_remote",
      server_id: discovered.systemInfo.server_id,
      user_id: `user-${input.username.trim()}`,
      server_url: discovered.serverUrl,
    }
    this.emitSyncStatus({
      connection: {
        state: "online_full_duplex",
        active_reading: false,
        clock_drift_paused: false,
      },
    })
    this.appliedCommandIds.add(cmdId)
    return this.buildBootstrapState()
  }

  syncLogout = async (
    commandId: UUID = createCommandId()
  ): Promise<BootstrapState> => {
    const cmdId = this.beginIdempotentCommand("sync_logout", commandId)
    if (cmdId === null) return this.buildBootstrapState()
    this.workspaceBinding = { mode: "unbound_local" }
    this.emitSyncStatus({ connection: { state: "offline_local_only" } })
    this.appliedCommandIds.add(cmdId)
    return this.buildBootstrapState()
  }

  syncSwitchWorkspace = async (
    target: WorkspaceSwitchTarget,
    commandId: UUID = createCommandId()
  ): Promise<BootstrapState> => {
    const cmdId = this.beginIdempotentCommand(
      "sync_switch_workspace",
      commandId
    )
    if (cmdId === null) return this.buildBootstrapState()
    if (target.mode === "unbound_local") {
      this.workspaceBinding = { mode: "unbound_local" }
      this.emitSyncStatus({ connection: { state: "offline_local_only" } })
    } else {
      const registered = [...this.serverRegistry.values()].find(
        (entry) => entry.systemInfo.server_id === target.server_id
      )
      const serverUrl =
        "server_url" in target && target.server_url
          ? target.server_url
          : (registered?.serverUrl ?? "https://sync.shiro.local")
      this.workspaceBinding = {
        mode: "bound_remote",
        server_id: target.server_id,
        user_id: target.user_id,
        server_url: serverUrl,
      }
      this.emitSyncStatus({
        connection: {
          state: "online_full_duplex",
          active_reading: false,
          clock_drift_paused: false,
        },
      })
    }
    this.appliedCommandIds.add(cmdId)
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "archived_items" },
      { kind: "group_tree" },
      { kind: "tag_tree" },
      { kind: "bookshelf_tag_index" },
    ])
    return this.buildBootstrapState()
  }

  syncNotifyNetworkOnline = async (): Promise<void> => {
    if (this.workspaceBinding.mode === "bound_remote") {
      this.emitSyncStatus({
        connection: {
          state: "online_full_duplex",
          active_reading: false,
          clock_drift_paused: false,
        },
      })
    } else {
      this.emitSyncStatus({ connection: { state: "offline_local_only" } })
    }
  }

  syncGetStatus = async (): Promise<SyncStatusSnapshot> => this.getSyncStatus()

  listenImportState = async (
    handler: (snapshot: ImportPanelSnapshot) => void
  ): Promise<() => void> => {
    this.importListeners.add(handler)
    return () => {
      this.importListeners.delete(handler)
    }
  }

  importGetState = async (): Promise<ImportPanelSnapshot> => this.importSnapshot

  importPickAndEnqueue = async (): Promise<ImportPanelSnapshot> => {
    if (this.pickHandler) {
      const next = await this.pickHandler()
      this.emitImportSnapshot(next)
      return next
    }
    return this.importSnapshot
  }

  importEnqueuePaths = async (
    paths: string[]
  ): Promise<ImportPanelSnapshot> => {
    if (this.enqueuePathsHandler) {
      const next = await this.enqueuePathsHandler(paths)
      this.emitImportSnapshot(next)
      return next
    }
    return this.importSnapshot
  }

  importRetryTask = async (taskId: number): Promise<ImportPanelSnapshot> => {
    const tasks = this.importSnapshot.tasks.map((task) =>
      task.id === taskId && task.status.state === "failed"
        ? { ...task, status: { state: "queued" as const } }
        : task
    )
    const next = makeImportSnapshot({
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
      tasks,
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importCancelTask = async (taskId: number): Promise<ImportPanelSnapshot> => {
    const target = this.importSnapshot.tasks.find((task) => task.id === taskId)
    if (
      !target ||
      (target.status.state !== "queued" && target.status.state !== "active")
    ) {
      return this.importSnapshot
    }
    const tasks = this.importSnapshot.tasks.filter((task) => task.id !== taskId)
    const next = makeImportSnapshot({
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
      visible: tasks.length > 0,
      tasks,
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importCancelAll = async (): Promise<ImportPanelSnapshot> => {
    const tasks = this.importSnapshot.tasks.filter(
      (task) =>
        task.status.state !== "queued" && task.status.state !== "active"
    )
    const next = makeImportSnapshot({
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
      visible: tasks.length > 0,
      tasks,
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importDismissTask = async (taskId: number): Promise<ImportPanelSnapshot> => {
    const tasks = this.importSnapshot.tasks.filter((task) => task.id !== taskId)
    const next = makeImportSnapshot({
      revision: this.importSnapshot.revision + 1,
      concurrency: this.importSnapshot.concurrency,
      visible: tasks.length > 0,
      tasks,
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importDismissErrors = async (): Promise<ImportPanelSnapshot> => {
    const tasks = this.importSnapshot.tasks.filter(
      (task) => task.status.state !== "failed"
    )
    const next = makeImportSnapshot({
      revision: this.importSnapshot.revision + 1,
      concurrency: this.importSnapshot.concurrency,
      visible: tasks.length > 0,
      tasks,
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importClearCompleted = async (): Promise<ImportPanelSnapshot> => {
    if (
      this.importSnapshot.stats.remaining > 0 ||
      (this.importSnapshot.tasks.length === 0 && !this.importSnapshot.visible)
    ) {
      return this.importSnapshot
    }
    const next = makeImportSnapshot({
      revision: this.importSnapshot.revision + 1,
      concurrency: this.importSnapshot.concurrency,
      visible: false,
      tasks: [],
      completedCounter: this.importSnapshot.completedCounter,
    })
    this.emitImportSnapshot(next)
    return next
  }

  importSetConcurrency = async (
    concurrency: number
  ): Promise<ImportPanelSnapshot> => {
    const clamped = Math.min(16, Math.max(1, Math.floor(concurrency)))
    const next: ImportPanelSnapshot = {
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
      concurrency: clamped,
    }
    this.emitImportSnapshot(next)
    return next
  }

  coverUrl = (id: string): string | undefined =>
    `${this.coverBaseUrl}${encodeURIComponent(id)}`

  createTauriInvokeHandlers(): Record<
    string,
    (args?: Record<string, unknown>) => unknown
  > {
    const wrap =
      <T>(fn: (args?: Record<string, unknown>) => Promise<T> | T) =>
      async (args?: Record<string, unknown>): Promise<T> => {
        try {
          return await fn(args)
        } catch (error) {
          if (error instanceof CommandError) {
            this.emitPairedErrorIfNeeded(error.payload)
          } else if (isCommandErrorPayload(error)) {
            this.emitPairedErrorIfNeeded(error)
          }
          throw error
        }
      }

    const requireWireCommandId = (command: string, raw: unknown): UUID => {
      if (typeof raw !== "string" || raw.trim().length === 0) {
        throw this.dispatchCommandError({
          key: "common.internal_server_error",
          message: `Missing required commandId in IPC payload for ${command}`,
        })
      }
      return raw.trim()
    }

    return {
      library_session_connect: wrap((args) =>
        this.librarySessionConnect(
          args?.channel as ChannelSink<LibraryRegionFrame>
        )
      ),
      library_subscribe: wrap((args) =>
        this.librarySubscribe(args?.region as LibraryRegion)
      ),
      library_unsubscribe: wrap((args) =>
        this.libraryUnsubscribe(args?.region as LibraryRegion)
      ),
      book_rename: wrap((args) =>
        this.bookRename(
          String(args?.id),
          String(args?.title),
          requireWireCommandId("book_rename", args?.commandId)
        )
      ),
      book_metadata_edit: wrap((args) =>
        this.bookMetadataEdit(
          String(args?.id),
          (args?.patch ?? {}) as DirtyBookMetadataPatch,
          requireWireCommandId("book_metadata_edit", args?.commandId)
        )
      ),
      books_archive: wrap((args) =>
        this.booksArchive(
          (args?.ids as string[] | undefined) ?? [],
          requireWireCommandId("books_archive", args?.commandId)
        )
      ),
      books_move_to_group: wrap((args) =>
        this.booksMoveToGroup(
          (args?.bookIds as string[] | undefined) ?? [],
          (args?.groupId as string | null | undefined) ?? null,
          requireWireCommandId("books_move_to_group", args?.commandId)
        )
      ),
      archived_books_restore: wrap((args) =>
        this.archivedBooksRestore(
          (args?.ids as string[] | undefined) ?? [],
          requireWireCommandId("archived_books_restore", args?.commandId)
        )
      ),
      archived_books_purge: wrap((args) =>
        this.archivedBooksPurge(
          (args?.ids as string[] | undefined) ?? [],
          requireWireCommandId("archived_books_purge", args?.commandId)
        )
      ),
      group_create: wrap((args) =>
        this.groupCreate(
          {
            id: String(args?.id ?? ""),
            name: String(args?.name ?? ""),
            parent_id: (args?.parentId as string | null | undefined) ?? null,
          },
          requireWireCommandId("group_create", args?.commandId)
        )
      ),
      group_rename: wrap((args) =>
        this.groupRename(
          String(args?.id),
          String(args?.name ?? ""),
          requireWireCommandId("group_rename", args?.commandId)
        )
      ),
      group_move: wrap((args) =>
        this.groupMove(
          String(args?.id),
          (args?.parentId as string | null | undefined) ?? null,
          requireWireCommandId("group_move", args?.commandId)
        )
      ),
      group_dissolve: wrap((args) =>
        this.groupDissolve(
          String(args?.id),
          requireWireCommandId("group_dissolve", args?.commandId)
        )
      ),
      group_archive: wrap((args) =>
        this.groupArchive(
          String(args?.id),
          requireWireCommandId("group_archive", args?.commandId)
        )
      ),
      archived_groups_restore: wrap((args) =>
        this.archivedGroupsRestore(
          (args?.ids as string[] | undefined) ?? [],
          requireWireCommandId("archived_groups_restore", args?.commandId)
        )
      ),
      archived_groups_purge: wrap((args) =>
        this.archivedGroupsPurge(
          (args?.ids as string[] | undefined) ?? [],
          requireWireCommandId("archived_groups_purge", args?.commandId)
        )
      ),
      tag_define: wrap((args) => {
        const valueRule: TagValueRule = (args?.valueRule as
          | TagValueRule
          | undefined) ?? { kind: "flag_only" }
        return this.tagDefine(
          {
            id: String(args?.id ?? ""),
            name: String(args?.name),
            parent_id: (args?.parentId as string | null | undefined) ?? null,
            color: String(args?.color),
            value_rule: valueRule,
          },
          requireWireCommandId("tag_define", args?.commandId)
        )
      }),
      tag_rename: wrap((args) =>
        this.tagRename(
          String(args?.id),
          String(args?.name),
          requireWireCommandId("tag_rename", args?.commandId)
        )
      ),
      tag_recolor: wrap((args) =>
        this.tagRecolor(
          String(args?.id),
          String(args?.color),
          requireWireCommandId("tag_recolor", args?.commandId)
        )
      ),
      tag_move: wrap((args) =>
        this.tagMove(
          String(args?.id),
          (args?.parentId as string | null | undefined) ?? null,
          requireWireCommandId("tag_move", args?.commandId)
        )
      ),
      tag_undefine: wrap((args) =>
        this.tagUndefine(
          String(args?.id),
          args?.strategy as UndefineTagStrategy,
          requireWireCommandId("tag_undefine", args?.commandId)
        )
      ),
      book_tag_bind: wrap((args) =>
        this.bookTagBind(
          String(args?.bookId),
          {
            tag_id: String(args?.tagId),
            value: (args?.value as string | null | undefined) ?? null,
          },
          requireWireCommandId("book_tag_bind", args?.commandId)
        )
      ),
      book_tag_unbind: wrap((args) =>
        this.bookTagUnbind(
          String(args?.bookId),
          String(args?.tagId),
          requireWireCommandId("book_tag_unbind", args?.commandId)
        )
      ),
      merge_books: wrap((args) => {
        const input = (args?.input ?? {}) as {
          readonly commandId?: unknown
          readonly sourceBookId?: unknown
          readonly targetBookId?: unknown
        }
        return this.mergeBook(
          String(input.sourceBookId ?? ""),
          String(input.targetBookId ?? ""),
          requireWireCommandId("merge_books", input.commandId ?? args?.commandId)
        )
      }),
      merge_groups: wrap((args) => {
        const input = (args?.input ?? {}) as {
          readonly commandId?: unknown
          readonly sourceGroupId?: unknown
          readonly targetGroupId?: unknown
        }
        return this.mergeGroup(
          String(input.sourceGroupId ?? ""),
          String(input.targetGroupId ?? ""),
          requireWireCommandId(
            "merge_groups",
            input.commandId ?? args?.commandId
          )
        )
      }),
      merge_tags: wrap((args) => {
        const input = (args?.input ?? {}) as {
          readonly commandId?: unknown
          readonly sourceTagId?: unknown
          readonly targetTagId?: unknown
        }
        return this.mergeTag(
          String(input.sourceTagId ?? ""),
          String(input.targetTagId ?? ""),
          requireWireCommandId("merge_tags", input.commandId ?? args?.commandId)
        )
      }),
      conflict_inbox_list: wrap(() => this.conflictInboxList()),
      conflict_inbox_dismiss: wrap((args) =>
        this.conflictInboxDismiss(
          String(args?.targetCmdId ?? args?.targetCommandId ?? ""),
          requireWireCommandId("conflict_inbox_dismiss", args?.commandId)
        )
      ),
      sync_discover_server: wrap((args) =>
        this.syncDiscoverServer(String(args?.serverUrl ?? ""))
      ),
      sync_login: wrap((args) => {
        const input = (args?.input ?? {}) as {
          readonly serverUrl?: unknown
          readonly username?: unknown
          readonly password?: unknown
          readonly deviceModel?: unknown
          readonly deviceAlias?: unknown
        }
        return this.syncLogin(
          {
            serverUrl: String(input.serverUrl ?? ""),
            username: String(input.username ?? ""),
            password: String(input.password ?? ""),
            deviceModel:
              typeof input.deviceModel === "string"
                ? input.deviceModel
                : undefined,
            deviceAlias:
              typeof input.deviceAlias === "string" ? input.deviceAlias : null,
          },
          requireWireCommandId("sync_login", args?.commandId)
        )
      }),
      sync_logout: wrap((args) =>
        this.syncLogout(requireWireCommandId("sync_logout", args?.commandId))
      ),
      sync_switch_workspace: wrap((args) =>
        this.syncSwitchWorkspace(
          args?.target as WorkspaceSwitchTarget,
          requireWireCommandId("sync_switch_workspace", args?.commandId)
        )
      ),
      sync_notify_network_online: wrap(() => this.syncNotifyNetworkOnline()),
      sync_get_status: wrap(() => this.syncGetStatus()),
      import_get_state: wrap(() => this.importGetState()),
      import_pick_and_enqueue: wrap(() => this.importPickAndEnqueue()),
      import_enqueue_paths: wrap((args) =>
        this.importEnqueuePaths((args?.paths as string[] | undefined) ?? [])
      ),
      import_retry_task: wrap((args) =>
        this.importRetryTask(Number(args?.taskId))
      ),
      import_cancel_task: wrap((args) =>
        this.importCancelTask(Number(args?.taskId))
      ),
      import_cancel_all: wrap(() => this.importCancelAll()),
      import_dismiss_task: wrap((args) =>
        this.importDismissTask(Number(args?.taskId))
      ),
      import_dismiss_errors: wrap(() => this.importDismissErrors()),
      import_clear_completed: wrap(() => this.importClearCompleted()),
      import_set_concurrency: wrap((args) =>
        this.importSetConcurrency(Number(args?.concurrency))
      ),
    }
  }

  private beginIdempotentCommand(command: string, commandId: UUID): UUID | null {
    const normalizedId = commandId.trim()
    if (!normalizedId) {
      throw this.dispatchCommandError({
        key: "common.internal_server_error",
        message: `Missing required commandId for ${command}`,
      })
    }
    this.recordedCommands.push({ command, commandId: normalizedId })
    return this.appliedCommandIds.has(normalizedId) ? null : normalizedId
  }

  private notifyInvalidation(
    regions: readonly LibraryRegion[],
    options?: RegionInvalidationOptions
  ) {
    this.regionHost?.invalidateRegions(regions, options)
  }

  private ensureMetadataForBook(book: Book): BookMetadata {
    const existing = this.metadata.get(book.id)
    if (existing) {
      return { ...existing, authors: [...existing.authors] }
    }
    const bookType = normalizeBookFormat(book.book_type)
    const fallback: BookMetadata = {
      book_id: book.id,
      subtitle: null,
      authors: [],
      publisher: null,
      published_date: null,
      language: null,
      description: null,
      identifier: null,
      book_type: bookType,
      file_size: book.file_size,
      created_at: book.created_at,
      updated_at: book.updated_at,
    }
    this.metadata.set(book.id, fallback)
    return { ...fallback, authors: [] }
  }

  private emitPairedErrorIfNeeded(
    payload: CommandErrorPayload,
    messageOverride?: string
  ) {
    if (this.emittedErrorIds.has(payload.errorId)) return
    this.emittedErrorIds.add(payload.errorId)
    const event = makeRustErrorEvent({
      operationId: payload.operationId,
      errorId: payload.errorId,
      code: payload.code,
      key: payload.key,
      locale: this.locale,
      itemId: payload.itemId,
      ...(messageOverride !== undefined ? { message: messageOverride } : {}),
    })
    for (const listener of [...this.errorListeners]) {
      listener(event)
    }
  }

  private resolveRestoreTitle(
    originalTitle: string,
    groupId: string | null,
    operationId: string,
    itemId: string
  ): string {
    const occupied = new Set(
      [...this.books.values()]
        .filter((book) => book.group_id === groupId)
        .map((book) => book.title)
    )
    if (!occupied.has(originalTitle)) {
      return originalTitle
    }
    for (let suffix = 1; suffix <= 1024; suffix += 1) {
      const candidate = `${originalTitle} (${suffix})`
      if (!occupied.has(candidate)) {
        return candidate
      }
    }
    throw this.dispatchCommandError({
      operationId,
      key: "library.book.title_conflict",
      itemId,
    })
  }

  private resolveRestoreGroupName(
    originalName: string,
    parentId: string | null,
    operationId: string,
    itemId: string
  ): string {
    const occupied = new Set(
      [...this.groups.values()]
        .filter((group) => group.parent_id === parentId)
        .map((group) => group.name)
    )
    if (!occupied.has(originalName)) {
      return originalName
    }
    for (let suffix = 1; suffix <= 1024; suffix += 1) {
      const candidate = `${originalName} (${suffix})`
      if (!occupied.has(candidate)) {
        return candidate
      }
    }
    throw this.dispatchCommandError({
      operationId,
      key: "library.group.sibling_name_conflict",
      itemId,
    })
  }

  private ensureNoGroupSiblingConflict(
    parentId: string | null,
    name: string,
    excludeId: string | null
  ) {
    for (const group of this.groups.values()) {
      if (group.id === excludeId) continue
      if (group.parent_id === parentId && group.name === name) {
        throw this.dispatchCommandError({
          key: "library.group.sibling_name_conflict",
          itemId: excludeId,
        })
      }
    }
  }

  private collectActiveGroupSubtreeIds(rootId: string): string[] {
    const ids = [rootId]
    for (const group of this.groups.values()) {
      if (group.parent_id === rootId) {
        ids.push(...this.collectActiveGroupSubtreeIds(group.id))
      }
    }
    return ids
  }

  private isSubordinateArchivedGroup(id: string): boolean {
    for (const subtree of this.archivedGroupSubtrees.values()) {
      if (subtree.childGroups.some((child) => child.id === id)) {
        return true
      }
    }
    return false
  }

  private requireActiveGroup(id: string): BookGroup {
    const group = this.groups.get(id)
    if (group) return group
    const key =
      this.archivedGroups.has(id) || this.isSubordinateArchivedGroup(id)
        ? "library.group.already_archived"
        : "library.group.not_found"
    throw this.dispatchCommandError({
      key,
      itemId: id,
    })
  }

  private ensureNoSiblingConflict(
    parentId: string | null,
    name: string,
    excludeId: string | null
  ) {
    for (const tag of this.tags.values()) {
      if (tag.id === excludeId) continue
      if (tag.parent_id === parentId && tag.name === name) {
        throw this.dispatchCommandError({
          key: "library.tag.sibling_name_conflict",
          itemId: excludeId,
        })
      }
    }
  }

  private buildGroupTree(parentId: string | null): GroupTreeNode[] {
    return [...this.groups.values()]
      .filter((group) => group.parent_id === parentId)
      .sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id))
      .map((group) => ({
        ...group,
        children: this.buildGroupTree(group.id),
      }))
  }

  private buildTagTree(parentId: string | null): TagTreeNode[] {
    return [...this.tags.values()]
      .filter((tag) => tag.parent_id === parentId)
      .map((tag) => ({
        ...tag,
        children: this.buildTagTree(tag.id),
      }))
  }

  private removeTag(id: string, cascade: boolean) {
    const current = this.requireTag(id)
    for (const child of [...this.tags.values()]) {
      if (child.parent_id !== id) continue
      if (cascade) {
        this.removeTag(child.id, true)
      } else {
        this.ensureNoSiblingConflict(current.parent_id, child.name, child.id)
      }
    }
    for (const child of [...this.tags.values()]) {
      if (child.parent_id !== id) continue
      if (!cascade) {
        this.tags.set(child.id, { ...child, parent_id: current.parent_id })
      }
    }
    this.tags.delete(id)
    for (const items of this.bindings.values()) {
      items.delete(id)
    }
  }

  private requireBook(id: string): Book {
    const book = this.books.get(id)
    if (!book) {
      throw this.dispatchCommandError({
        key: "library.book.not_found",
        itemId: id,
      })
    }
    return book
  }

  private requireArchived(id: string): ArchivedBook {
    const item = this.archive.get(id)
    if (!item) {
      throw this.dispatchCommandError({
        key: "library.book.not_found",
        itemId: id,
      })
    }
    return item
  }

  private requireTag(id: string): Tag {
    const tag = this.tags.get(id)
    if (!tag) {
      throw this.dispatchCommandError({
        key: "library.tag.not_found",
        itemId: id,
      })
    }
    return tag
  }
}
