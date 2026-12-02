import {
  CommandError,
  isCommandErrorPayload,
  type CommandErrorPayload,
  type ImportPanelSnapshot,
  type RestoreBooksResult,
} from "@shiro/ui-shared/api/tauri-bridge"
import type { RustErrorEvent } from "@shiro/ui-shared/lib/error-notifications"
import type { Locale } from "@shiro/ui-shared/lib/i18n"
import { isValueValid } from "@shiro/ui-shared/lib/tag-value-patterns"
import type {
  ArchivedBook,
  Book,
  BookMetadata,
  EditableBookMetadata,
  BookTag,
  Tag,
  TagDefinitionInput,
  TagTreeNode,
  TagValueType,
  UndefineTagStrategy,
} from "@shiro/ui-shared/lib/types"
import {
  makeCommandErrorPayload,
  makeImportSnapshot,
  makeRustErrorEvent,
  nextId,
  presetTagValueRegex,
} from "./builders"

type ImportListener = (snapshot: ImportPanelSnapshot) => void
type ImportOpenUiListener = () => void
type RustErrorListener = (event: RustErrorEvent) => void

export type BookFormat = "EPUB" | "PDF"

function normalizeBookFormat(bookType: string): BookFormat {
  return bookType.toUpperCase() === "PDF" ? "PDF" : "EPUB"
}

export class FakeLibrary {
  private books = new Map<string, Book>()
  private metadata = new Map<string, BookMetadata>()
  private archive = new Map<string, ArchivedBook>()
  private tags = new Map<string, Tag>()
  private bindings = new Map<string, Map<string, BookTag>>()
  private importListeners = new Set<ImportListener>()
  private importOpenUiListeners = new Set<ImportOpenUiListener>()
  private errorListeners = new Set<RustErrorListener>()
  private emittedErrorIds = new Set<string>()
  private locale: Locale = "en"
  private pendingOpenUi = false
  mobileUiOpenHistory: boolean[] = []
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

  setLocale(locale: Locale): this {
    this.locale = locale
    return this
  }

  seedBooks(items: readonly Book[]): this {
    for (const book of items) {
      const bookType = normalizeBookFormat(book.book_type)
      this.books.set(book.id, { ...book, book_type: bookType })
      if (!this.metadata.has(book.id)) {
        this.metadata.set(book.id, {
          book_id: book.id,
          subtitle: null,
          authors: [],
          publisher: null,
          published_date: null,
          language: null,
          description: null,
          identifier: null,
          book_type: bookType,
          file_size: 1_048_576,
          page_count: bookType === "PDF" ? 10 : null,
          created_at: book.created_at,
          updated_at: book.updated_at,
        })
      }
    }
    return this
  }

  seedMetadata(items: readonly BookMetadata[]): this {
    for (const item of items) {
      this.metadata.set(item.book_id, {
        ...item,
        book_type: normalizeBookFormat(item.book_type),
        authors: [...item.authors],
      })
    }
    return this
  }

  seedArchive(items: readonly ArchivedBook[]): this {
    for (const item of items) {
      this.archive.set(item.id, {
        ...item,
        book_type: normalizeBookFormat(item.book_type),
      })
    }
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
    return this
  }

  seedBindings(bookId: string, items: readonly BookTag[]): this {
    const map = new Map<string, BookTag>()
    for (const binding of items) {
      map.set(binding.tag_id, { ...binding })
    }
    this.bindings.set(bookId, map)
    return this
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

  setPendingOpenUi(pending: boolean): this {
    this.pendingOpenUi = pending
    return this
  }

  emitImportOpenUi(): this {
    for (const listener of [...this.importOpenUiListeners]) {
      listener()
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
    overrides: Partial<CommandErrorPayload> & { message?: string } = {}
  ): CommandError {
    const { message, ...payloadOverrides } = overrides
    const payload = makeCommandErrorPayload(payloadOverrides)
    this.emitPairedErrorIfNeeded(payload, message)
    return new CommandError(payload)
  }

  subscribeHostEvents(handlers: {
    onImportState: ImportListener
    onImportOpenUi: ImportOpenUiListener
    onRustError: RustErrorListener
  }): () => void {
    this.importListeners.add(handlers.onImportState)
    this.importOpenUiListeners.add(handlers.onImportOpenUi)
    this.errorListeners.add(handlers.onRustError)
    return () => {
      this.importListeners.delete(handlers.onImportState)
      this.importOpenUiListeners.delete(handlers.onImportOpenUi)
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

  getTags(): Tag[] {
    return [...this.tags.values()].map((tag) => ({ ...tag }))
  }

  getBookTags(bookId: string): BookTag[] {
    return [...(this.bindings.get(bookId)?.values() ?? [])].map((item) => ({
      ...item,
    }))
  }

  booksList = async (): Promise<Book[]> => this.getBooks()

  bookRename = async (id: string, title: string): Promise<void> => {
    const current = this.requireBook(id)
    const trimmed = title.trim()
    if (!trimmed) {
      throw this.dispatchCommandError({
        key: "library.book.missing_title",
        itemId: id,
      })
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
  }

  bookMetadataGet = async (id: string): Promise<BookMetadata> => {
    const book = this.requireBook(id)
    const existing = this.metadata.get(id)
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
      file_size: 1_048_576,
      page_count: bookType === "PDF" ? 10 : null,
      created_at: book.created_at,
      updated_at: book.updated_at,
    }
    this.metadata.set(id, fallback)
    return { ...fallback, authors: [] }
  }

  bookMetadataEdit = async (
    id: string,
    metadata: EditableBookMetadata
  ): Promise<void> => {
    const current = await this.bookMetadataGet(id)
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
  }

  booksArchive = async (ids: string[]): Promise<void> => {
    const selected = ids.map((id) => this.requireBook(id))
    const archivedAt = new Date().toISOString()
    for (const book of selected) {
      this.books.delete(book.id)
      this.archive.set(book.id, { ...book, archived_at: archivedAt })
    }
  }

  archivedBooksList = async (): Promise<ArchivedBook[]> => this.getArchive()

  archivedBooksRestore = async (ids: string[]): Promise<RestoreBooksResult> => {
    const operationId = nextId("op")
    const restoredIds: string[] = []
    const failed: RestoreBooksResult["failed"] = []
    for (const id of ids) {
      const archived = this.archive.get(id)
      if (!archived) {
        const key = this.books.has(id)
          ? "library.book.not_archived"
          : "library.book.not_found"
        const commandError = this.dispatchCommandError({
          operationId,
          key,
          itemId: id,
        })
        failed.push({
          bookId: id,
          restored: false,
          error: commandError.payload,
        })
        continue
      }
      let restoredTitle: string
      try {
        restoredTitle = this.resolveRestoreTitle(archived.title, operationId, id)
      } catch (error) {
        if (error instanceof CommandError) {
          failed.push({
            bookId: id,
            restored: false,
            error: error.payload,
          })
          continue
        }
        throw error
      }
      const { archived_at: archivedAt, ...book } = archived
      this.archive.delete(id)
      this.books.set(id, {
        ...book,
        title: restoredTitle,
        updated_at: archivedAt,
      })
      restoredIds.push(id)
    }
    return { operationId, restoredIds, failed }
  }

  archivedBooksPurge = async (ids: string[]): Promise<void> => {
    for (const id of ids) {
      this.requireArchived(id)
    }
    for (const id of ids) {
      this.archive.delete(id)
      this.metadata.delete(id)
      this.bindings.delete(id)
    }
  }

  tagsList = async (): Promise<TagTreeNode[]> => this.buildTagTree(null)

  tagDefine = async (definition: TagDefinitionInput): Promise<Tag> => {
    if (definition.parent_id && !this.tags.has(definition.parent_id)) {
      throw this.dispatchCommandError({
        key: "library.tag.parent_not_found",
        itemId: definition.parent_id,
      })
    }
    this.ensureNoSiblingConflict(definition.parent_id, definition.name, null)
    const now = new Date().toISOString()
    const created: Tag = {
      ...definition,
      value_regex: presetTagValueRegex(definition.value_type),
      id: nextId("tag"),
      created_at: now,
      updated_at: now,
    }
    this.tags.set(created.id, created)
    return { ...created }
  }

  tagRename = async (id: string, name: string): Promise<void> => {
    const current = this.requireTag(id)
    this.ensureNoSiblingConflict(current.parent_id, name, id)
    this.tags.set(id, {
      ...current,
      name,
      updated_at: new Date().toISOString(),
    })
  }

  tagRecolor = async (id: string, color: string): Promise<void> => {
    const current = this.requireTag(id)
    this.tags.set(id, {
      ...current,
      color,
      updated_at: new Date().toISOString(),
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
  }

  tagUndefine = async (
    id: string,
    strategy: UndefineTagStrategy
  ): Promise<void> => {
    this.removeTag(id, strategy === "CASCADE")
  }

  bookTagsList = async (bookId: string): Promise<BookTag[]> => {
    this.requireBook(bookId)
    return this.getBookTags(bookId)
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
  }

  bookTagUnbind = async (bookId: string, tagId: string): Promise<void> => {
    this.requireBook(bookId)
    this.bindings.get(bookId)?.delete(tagId)
  }

  listenImportState = async (
    handler: (snapshot: ImportPanelSnapshot) => void
  ): Promise<() => void> => {
    this.importListeners.add(handler)
    return () => {
      this.importListeners.delete(handler)
    }
  }

  listenImportOpenUi = async (handler: () => void): Promise<() => void> => {
    this.importOpenUiListeners.add(handler)
    return () => {
      this.importOpenUiListeners.delete(handler)
    }
  }

  importConsumePendingOpenUi = async (): Promise<boolean> => {
    const pending = this.pendingOpenUi
    this.pendingOpenUi = false
    return pending
  }

  importSetMobileUiOpen = async (open: boolean): Promise<void> => {
    this.mobileUiOpenHistory.push(open)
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
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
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
      ...this.importSnapshot,
      revision: this.importSnapshot.revision + 1,
      visible: tasks.length > 0,
      tasks,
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
      books_list: wrap(() => this.booksList()),
      book_rename: wrap((args) =>
        this.bookRename(String(args?.id), String(args?.title))
      ),
      book_metadata_get: wrap((args) => this.bookMetadataGet(String(args?.id))),
      book_metadata_edit: wrap((args) =>
        this.bookMetadataEdit(
          String(args?.id),
          args?.metadata as EditableBookMetadata
        )
      ),
      books_archive: wrap((args) =>
        this.booksArchive((args?.ids as string[] | undefined) ?? [])
      ),
      archived_books_list: wrap(() => this.archivedBooksList()),
      archived_books_restore: wrap((args) =>
        this.archivedBooksRestore((args?.ids as string[] | undefined) ?? [])
      ),
      archived_books_purge: wrap((args) =>
        this.archivedBooksPurge((args?.ids as string[] | undefined) ?? [])
      ),
      tags_list: wrap(() => this.tagsList()),
      tag_define: wrap((args) =>
        this.tagDefine({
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
      book_tags_list: wrap((args) =>
        this.bookTagsList(String(args?.bookId))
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
      import_set_concurrency: wrap((args) =>
        this.importSetConcurrency(Number(args?.concurrency))
      ),
      import_consume_pending_open_ui: wrap(() =>
        this.importConsumePendingOpenUi()
      ),
      import_set_mobile_ui_open: wrap((args) =>
        this.importSetMobileUiOpen(Boolean(args?.open))
      ),
    }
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
    operationId: string,
    itemId: string
  ): string {
    const occupied = new Set(
      [...this.books.values()].map((book) => book.title)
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
