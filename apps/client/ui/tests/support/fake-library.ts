import {
  CommandError,
  isCommandErrorPayload,
  type CommandErrorPayload,
  type GroupCreateInput,
  type ImportPanelSnapshot,
} from "@shiro/ui-shared/api/tauri-bridge"
import { validateGroupName } from "@shiro/ui-shared/lib/group-tree"
import type {
  BookmarkItem,
  HighlightItem,
} from "@shiro/ui-shared/features/reader/contracts/annotations"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import { isValueValid } from "@shiro/ui-shared/lib/tag-value-patterns"
import type {
  ArchivedBook,
  ArchivedGroupItem,
  ArchivedItem,
  Book,
  BookDetail,
  BookGroup,
  BookMetadata,
  BookSyncState,
  BookTag,
  BookTagIndexEntry,
  EditableBookMetadata,
  GroupTreeNode,
  Tag,
  TagDefinitionInput,
  TagTreeNode,
  TagValueType,
  UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"
import type {
  LibraryRegion,
  LibraryRegionFrame,
} from "@shiro/ui-shared/region/types"
import {
  makeBook,
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeRustErrorEvent,
  nextId,
  presetTagValueRegex,
} from "./builders"
import type {
  ChannelSink,
  LibraryRegionProvider,
  RegionHostController,
  RegionInvalidationOptions,
} from "./mock-tauri"

type ImportListener = (snapshot: ImportPanelSnapshot) => void
type RustErrorListener = (event: RustErrorEvent) => void

export type BookFormat = "EPUB" | "PDF"

function normalizeBookFormat(bookType: string): BookFormat {
  return bookType.toUpperCase() === "PDF" ? "PDF" : "EPUB"
}

export interface RegisterCloudBookInput {
  readonly id?: string | undefined
  readonly title?: string | undefined
  readonly file_hash?: string | undefined
  readonly book_type?: BookFormat | undefined
  readonly file_size?: number | undefined
  readonly page_count?: number | null | undefined
  readonly group_id?: string | null | undefined
  readonly created_at?: string | undefined
  readonly updated_at?: string | undefined
  readonly metadata?: Partial<BookMetadata> | undefined
  readonly tags?: readonly BookTag[] | undefined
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
  private localFileHashes = new Set<string>()
  private regionHost: RegionHostController | null = null
  private importListeners = new Set<ImportListener>()
  private errorListeners = new Set<RustErrorListener>()
  private emittedErrorIds = new Set<string>()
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
      const hasLocalFile = book.has_local_file ?? true
      const normalized: Book = {
        ...book,
        book_type: bookType,
        file_size: book.file_size ?? 1_048_576,
        sync_state: book.sync_state ?? "local_only",
        has_local_file: hasLocalFile,
        group_id: book.group_id ?? null,
      }
      if (hasLocalFile) {
        this.localFileHashes.add(normalized.file_hash)
      } else {
        this.localFileHashes.delete(normalized.file_hash)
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
          page_count: bookType === "PDF" ? 10 : null,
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
      const hasLocalFile = item.has_local_file ?? true
      const normalized: ArchivedBook = {
        ...item,
        book_type: normalizeBookFormat(item.book_type),
        file_size: item.file_size ?? 1_048_576,
        sync_state: item.sync_state ?? "local_only",
        has_local_file: hasLocalFile,
        group_id: item.group_id ?? null,
      }
      if (hasLocalFile) {
        this.localFileHashes.add(normalized.file_hash)
      } else {
        this.localFileHashes.delete(normalized.file_hash)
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
        this.tags.set(tag.id, { ...tag, parent_id: parentId })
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
      sync_state: "local_only",
      has_local_file: true,
      ...bookOverrides,
    })
    this.localFileHashes.add(imported.file_hash)
    const normalized: Book = {
      ...imported,
      book_type: normalizeBookFormat(imported.book_type),
      has_local_file: true,
      sync_state: "local_only",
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
      page_count: normalized.book_type === "PDF" ? 10 : null,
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

  registerCloudBook(input: RegisterCloudBookInput = {}): Book {
    const id = input.id ?? nextId("cloud-book")
    const timestamp = input.updated_at ?? "2026-01-15T10:00:00.000Z"
    const fileHash = input.file_hash ?? `cloud-hash-${id}`
    const bookType = input.book_type ?? "EPUB"
    const fileSize = input.file_size ?? 1_048_576
    const hasLocalFile = this.localFileHashes.has(fileHash)
    const created: Book = {
      id,
      title: input.title ?? `Cloud Book ${id}`,
      file_hash: fileHash,
      book_type: bookType,
      file_size: fileSize,
      sync_state: "cloud_synced",
      has_local_file: hasLocalFile,
      group_id: input.group_id ?? null,
      created_at: input.created_at ?? timestamp,
      updated_at: timestamp,
    }
    this.books.set(id, created)
    this.metadata.set(id, {
      book_id: id,
      subtitle: null,
      authors: [],
      publisher: null,
      published_date: null,
      language: null,
      description: null,
      identifier: null,
      book_type: bookType,
      file_size: fileSize,
      page_count:
        input.page_count !== undefined
          ? input.page_count
          : bookType === "PDF"
            ? 10
            : null,
      created_at: created.created_at,
      updated_at: created.updated_at,
      ...input.metadata,
    })

    const regions: LibraryRegion[] = [
      { kind: "bookshelf" },
      { kind: "book_detail", bookId: id },
    ]
    if (input.tags && input.tags.length > 0) {
      const map = new Map<string, BookTag>()
      for (const tag of input.tags) {
        map.set(tag.tag_id, { ...tag })
      }
      this.bindings.set(id, map)
      regions.push({ kind: "bookshelf_tag_index" })
    }
    this.notifyInvalidation(regions)
    return { ...created }
  }

  uploadBookFile(fileHash: string): this {
    this.localFileHashes.add(fileHash)
    for (const [id, book] of this.books.entries()) {
      if (book.file_hash === fileHash && !book.has_local_file) {
        this.books.set(id, { ...book, has_local_file: true })
      }
    }
    for (const [id, archived] of this.archive.entries()) {
      if (archived.file_hash === fileHash && !archived.has_local_file) {
        this.archive.set(id, { ...archived, has_local_file: true })
      }
    }
    this.notifyInvalidation(
      [{ kind: "bookshelf" }, { kind: "archived_items" }],
      { includeAllActiveBookDetails: true }
    )
    return this
  }

  removeLocalBookFile(fileHash: string): this {
    this.localFileHashes.delete(fileHash)
    for (const [id, book] of this.books.entries()) {
      if (book.file_hash === fileHash && book.has_local_file) {
        this.books.set(id, { ...book, has_local_file: false })
      }
    }
    for (const [id, archived] of this.archive.entries()) {
      if (archived.file_hash === fileHash && archived.has_local_file) {
        this.archive.set(id, { ...archived, has_local_file: false })
      }
    }
    this.notifyInvalidation(
      [{ kind: "bookshelf" }, { kind: "archived_items" }],
      { includeAllActiveBookDetails: true }
    )
    return this
  }

  markBookCloudSynced(id: string): void {
    if (this.archive.has(id)) {
      throw this.dispatchCommandError({
        key: "library.book.already_archived",
        itemId: id,
      })
    }
    const current = this.requireBook(id)
    if (current.sync_state === "cloud_synced") {
      return
    }
    const updatedAt = new Date().toISOString()
    this.books.set(id, {
      ...current,
      sync_state: "cloud_synced",
      updated_at: updatedAt,
    })
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "archived_items" },
      { kind: "book_detail", bookId: id },
    ])
  }

  markBookLocalOnly(id: string): void {
    const active = this.books.get(id)
    if (active) {
      if (active.sync_state === "local_only") {
        return
      }
      const updatedAt = new Date().toISOString()
      this.books.set(id, {
        ...active,
        sync_state: "local_only",
        updated_at: updatedAt,
      })
      this.notifyInvalidation([
        { kind: "bookshelf" },
        { kind: "archived_items" },
        { kind: "book_detail", bookId: id },
      ])
      return
    }

    const archived = this.archive.get(id)
    if (archived) {
      if (archived.sync_state === "local_only") {
        return
      }
      const updatedAt = new Date().toISOString()
      this.archive.set(id, {
        ...archived,
        sync_state: "local_only",
        updated_at: updatedAt,
      })
      this.notifyInvalidation([
        { kind: "bookshelf" },
        { kind: "archived_items" },
        { kind: "book_detail", bookId: id },
      ])
      return
    }

    throw this.dispatchCommandError({
      key: "library.book.not_found",
      itemId: id,
    })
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
  }): () => void {
    this.importListeners.add(handlers.onImportState)
    this.errorListeners.add(handlers.onRustError)
    return () => {
      this.importListeners.delete(handlers.onImportState)
      this.errorListeners.delete(handlers.onRustError)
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
      sync_state: book.sync_state,
      has_local_file: book.has_local_file,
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

  getBookFileState(bookId: string): {
    readonly syncState: BookSyncState
    readonly hasLocalFile: boolean
  } | null {
    const active = this.books.get(bookId)
    if (active) {
      return {
        syncState: active.sync_state,
        hasLocalFile: active.has_local_file,
      }
    }
    const archived = this.archive.get(bookId)
    if (archived) {
      return {
        syncState: archived.sync_state,
        hasLocalFile: archived.has_local_file,
      }
    }
    return null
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

  bookRename = async (id: string, title: string): Promise<void> => {
    const current = this.requireBook(id)
    const trimmed = title.trim()
    if (!trimmed) {
      throw this.dispatchCommandError({
        key: "library.book.missing_title",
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
    this.notifyInvalidation([
      { kind: "bookshelf" },
      { kind: "archived_items" },
      { kind: "book_detail", bookId: id },
    ])
  }

  bookMetadataEdit = async (
    id: string,
    metadata: EditableBookMetadata
  ): Promise<void> => {
    const book = this.requireBook(id)
    const current = this.ensureMetadataForBook(book)
    this.metadata.set(id, {
      ...current,
      subtitle: metadata.subtitle || null,
      authors: [...metadata.authors],
      publisher: metadata.publisher || null,
      published_date: metadata.published_date || null,
      language: metadata.language || null,
      description: metadata.description || null,
      identifier: metadata.identifier || null,
      updated_at: new Date().toISOString(),
    })
    this.notifyInvalidation([{ kind: "book_detail", bookId: id }])
  }

  booksArchive = async (ids: string[]): Promise<void> => {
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
    this.notifyInvalidation(affectedRegions)
  }

  archivedBooksRestore = async (ids: string[]): Promise<void> => {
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
  }

  archivedBooksPurge = async (ids: string[]): Promise<void> => {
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
    this.notifyInvalidation([{ kind: "archived_items" }])
  }

  groupCreate = async (input: GroupCreateInput): Promise<void> => {
    const nameError = validateGroupName(input.name)
    if (nameError === "empty") {
      throw this.dispatchCommandError({
        key: "library.group.missing_name",
      })
    }
    if (nameError === "invalid_format") {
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
      id: input.id ?? nextId("group"),
      name: input.name,
      parent_id: input.parent_id,
      created_at: now,
      updated_at: now,
    }
    this.groups.set(created.id, created)
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupRename = async (id: string, name: string): Promise<void> => {
    const current = this.requireActiveGroup(id)
    const nameError = validateGroupName(name)
    if (nameError === "empty") {
      throw this.dispatchCommandError({
        key: "library.group.missing_name",
        itemId: id,
      })
    }
    if (nameError === "invalid_format") {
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
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupMove = async (id: string, parentId: string | null): Promise<void> => {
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
    this.notifyInvalidation([{ kind: "group_tree" }])
  }

  groupDissolve = async (id: string): Promise<void> => {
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
    this.notifyInvalidation(affected)
  }

  groupArchive = async (id: string): Promise<void> => {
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
    const previewBooks = [...archivedSubordinateBooks]
      .sort((a, b) => {
        const aDepth = a.group_id === id ? 0 : 1
        const bDepth = b.group_id === id ? 0 : 1
        if (aDepth !== bDepth) return aDepth - bDepth
        const timeDiff =
          (Date.parse(b.updated_at) || 0) - (Date.parse(a.updated_at) || 0)
        return timeDiff || a.id.localeCompare(b.id)
      })
      .slice(0, 4)
      .map((book) => ({
        id: book.id,
        has_local_file: book.has_local_file,
      }))

    this.archivedGroups.set(id, {
      kind: "group",
      ...rootGroup,
      archived_at: archivedAt,
      child_group_count: childGroups.length,
      book_count: archivedSubordinateBooks.length,
      preview_books: previewBooks,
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
    this.notifyInvalidation(affected)
  }

  archivedGroupsRestore = async (ids: string[]): Promise<void> => {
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
          sync_state: archivedBook.sync_state,
          has_local_file: archivedBook.has_local_file,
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
  }

  archivedGroupsPurge = async (ids: string[]): Promise<void> => {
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
    this.notifyInvalidation([{ kind: "archived_items" }])
  }

  booksMoveToGroup = async (
    bookIds: string[],
    groupId: string | null
  ): Promise<void> => {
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
    if (movingBooks.length === 0) return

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
    this.notifyInvalidation([
      { kind: "bookshelf" },
      ...movingBooks.map((book) => ({
        kind: "book_detail" as const,
        bookId: book.id,
      })),
    ])
  }

  tagDefine = async (definition: TagDefinitionInput): Promise<void> => {
    if (definition.parent_id && !this.tags.has(definition.parent_id)) {
      throw this.dispatchCommandError({
        key: "library.tag.parent_not_found",
        itemId: definition.parent_id,
      })
    }
    this.ensureNoSiblingConflict(definition.parent_id, definition.name, null)
    const now = new Date().toISOString()
    const created: Tag = {
      id: definition.id ?? nextId("tag"),
      name: definition.name,
      parent_id: definition.parent_id,
      color: definition.color,
      value_type: definition.value_type,
      value_regex: presetTagValueRegex(definition.value_type),
      created_at: now,
      updated_at: now,
    }
    this.tags.set(created.id, created)
    this.notifyInvalidation([{ kind: "tag_tree" }])
  }

  tagRename = async (id: string, name: string): Promise<void> => {
    const current = this.requireTag(id)
    this.ensureNoSiblingConflict(current.parent_id, name, id)
    this.tags.set(id, {
      ...current,
      name,
      updated_at: new Date().toISOString(),
    })
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagRecolor = async (id: string, color: string): Promise<void> => {
    const current = this.requireTag(id)
    this.tags.set(id, {
      ...current,
      color,
      updated_at: new Date().toISOString(),
    })
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagMove = async (id: string, parentId: string | null): Promise<void> => {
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
    this.notifyInvalidation([{ kind: "tag_tree" }], {
      includeAllActiveBookDetails: true,
    })
  }

  tagUndefine = async (
    id: string,
    strategy: UndefineTagStrategy
  ): Promise<void> => {
    this.removeTag(id, strategy === "CASCADE")
    this.notifyInvalidation(
      [{ kind: "tag_tree" }, { kind: "bookshelf_tag_index" }],
      { includeAllActiveBookDetails: true }
    )
  }

  bookTagBind = async (bookId: string, binding: BookTag): Promise<void> => {
    this.requireBook(bookId)
    const tag = this.requireTag(binding.tag_id)
    if (tag.value_type === "none") {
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
    } else if (!isValueValid(tag, binding.value)) {
      throw this.dispatchCommandError({
        key: "library.tag.value_regex_mismatch",
        itemId: tag.id,
      })
    }
    const map = this.bindings.get(bookId) ?? new Map<string, BookTag>()
    map.set(binding.tag_id, {
      tag_id: binding.tag_id,
      value: tag.value_type === "none" ? null : binding.value,
    })
    this.bindings.set(bookId, map)
    this.notifyInvalidation([
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId },
    ])
  }

  bookTagUnbind = async (bookId: string, tagId: string): Promise<void> => {
    this.requireBook(bookId)
    this.bindings.get(bookId)?.delete(tagId)
    this.notifyInvalidation([
      { kind: "bookshelf_tag_index" },
      { kind: "book_detail", bookId },
    ])
  }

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
        this.bookRename(String(args?.id), String(args?.title))
      ),
      book_metadata_edit: wrap((args) =>
        this.bookMetadataEdit(
          String(args?.id),
          args?.metadata as EditableBookMetadata
        )
      ),
      books_archive: wrap((args) =>
        this.booksArchive((args?.ids as string[] | undefined) ?? [])
      ),
      books_move_to_group: wrap((args) =>
        this.booksMoveToGroup(
          (args?.bookIds as string[] | undefined) ?? [],
          (args?.groupId as string | null | undefined) ?? null
        )
      ),
      archived_books_restore: wrap((args) =>
        this.archivedBooksRestore((args?.ids as string[] | undefined) ?? [])
      ),
      archived_books_purge: wrap((args) =>
        this.archivedBooksPurge((args?.ids as string[] | undefined) ?? [])
      ),
      group_create: wrap((args) =>
        this.groupCreate({
          id: typeof args?.id === "string" ? args.id : undefined,
          name: String(args?.name ?? ""),
          parent_id: (args?.parentId as string | null | undefined) ?? null,
        })
      ),
      group_rename: wrap((args) =>
        this.groupRename(String(args?.id), String(args?.name ?? ""))
      ),
      group_move: wrap((args) =>
        this.groupMove(
          String(args?.id),
          (args?.parentId as string | null | undefined) ?? null
        )
      ),
      group_dissolve: wrap((args) => this.groupDissolve(String(args?.id))),
      group_archive: wrap((args) => this.groupArchive(String(args?.id))),
      archived_groups_restore: wrap((args) =>
        this.archivedGroupsRestore((args?.ids as string[] | undefined) ?? [])
      ),
      archived_groups_purge: wrap((args) =>
        this.archivedGroupsPurge((args?.ids as string[] | undefined) ?? [])
      ),
      tag_define: wrap((args) =>
        this.tagDefine({
          id: typeof args?.id === "string" ? args.id : undefined,
          name: String(args?.name),
          parent_id: (args?.parentId as string | null | undefined) ?? null,
          color: String(args?.color),
          value_type: (args?.valueType as TagValueType | undefined) ?? "none",
        })
      ),
      tag_rename: wrap((args) =>
        this.tagRename(String(args?.id), String(args?.name))
      ),
      tag_recolor: wrap((args) =>
        this.tagRecolor(String(args?.id), String(args?.color))
      ),
      tag_move: wrap((args) =>
        this.tagMove(
          String(args?.id),
          (args?.parentId as string | null | undefined) ?? null
        )
      ),
      tag_undefine: wrap((args) =>
        this.tagUndefine(
          String(args?.id),
          args?.strategy as UndefineTagStrategy
        )
      ),
      book_tag_bind: wrap((args) =>
        this.bookTagBind(String(args?.bookId), {
          tag_id: String(args?.tagId),
          value: (args?.value as string | null | undefined) ?? null,
        })
      ),
      book_tag_unbind: wrap((args) =>
        this.bookTagUnbind(String(args?.bookId), String(args?.tagId))
      ),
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
      page_count: bookType === "PDF" ? 10 : null,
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
