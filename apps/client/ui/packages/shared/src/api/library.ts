import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import type {
  BookTag,
  ConflictInboxItem,
  DirtyBookMetadataPatch,
  TagDefinitionInput,
  UndefineTagStrategy,
  UUID,
} from "@shiro/ui-shared/lib/types"
import {
  type GroupCreateInput,
  type ManualMergeBooksInput,
  type ManualMergeGroupsInput,
  type ManualMergeTagsInput,
  tauriBridge,
} from "./tauri-bridge"

export interface LibraryApi {
  readonly bookshelf: {
    readonly book: {
      readonly rename: (
        id: UUID,
        title: string,
        commandId?: UUID
      ) => Promise<void>
      readonly editMetadata: (
        id: UUID,
        patch: DirtyBookMetadataPatch,
        commandId?: UUID | undefined
      ) => Promise<void>
      readonly archive: (id: UUID, commandId?: UUID) => Promise<void>
      readonly archiveBatch: (
        ids: readonly UUID[],
        commandId?: UUID
      ) => Promise<void>
      readonly moveToGroup: (
        id: UUID,
        groupId: UUID | null,
        commandId?: UUID
      ) => Promise<void>
      readonly moveBatchToGroup: (
        ids: readonly UUID[],
        groupId: UUID | null,
        commandId?: UUID
      ) => Promise<void>
      readonly bindTag: (
        bookId: UUID,
        binding: BookTag,
        commandId?: UUID
      ) => Promise<void>
      readonly unbindTag: (
        id: UUID,
        tagId: UUID,
        commandId?: UUID
      ) => Promise<void>
      readonly merge: (
        input: ManualMergeBooksInput,
        commandId?: UUID
      ) => Promise<void>
    }
    readonly archive: {
      readonly restoreBatch: (
        ids: readonly UUID[],
        commandId?: UUID
      ) => Promise<void>
      readonly purgeBatch: (
        ids: readonly UUID[],
        commandId?: UUID
      ) => Promise<void>
      readonly restoreGroupsBatch: (
        ids: readonly UUID[],
        commandId?: UUID
      ) => Promise<void>
      readonly purgeGroupsBatch: (
        ids: readonly UUID[],
        commandId?: UUID
      ) => Promise<void>
    }
  }
  readonly group: {
    readonly create: (
      input: GroupCreateInput,
      commandId?: UUID
    ) => Promise<void>
    readonly rename: (
      id: UUID,
      name: string,
      commandId?: UUID
    ) => Promise<void>
    readonly move: (
      id: UUID,
      parentId: UUID | null,
      commandId?: UUID
    ) => Promise<void>
    readonly dissolve: (id: UUID, commandId?: UUID) => Promise<void>
    readonly archive: (id: UUID, commandId?: UUID) => Promise<void>
    readonly merge: (
      input: ManualMergeGroupsInput,
      commandId?: UUID
    ) => Promise<void>
  }
  readonly tag: {
    readonly define: (
      definition: TagDefinitionInput,
      commandId?: UUID
    ) => Promise<void>
    readonly rename: (
      id: UUID,
      name: string,
      commandId?: UUID
    ) => Promise<void>
    readonly recolor: (
      id: UUID,
      color: string,
      commandId?: UUID
    ) => Promise<void>
    readonly move: (
      id: UUID,
      parentId: UUID | null,
      commandId?: UUID
    ) => Promise<void>
    readonly undefine: (
      id: UUID,
      strategy: UndefineTagStrategy,
      commandId?: UUID
    ) => Promise<void>
    readonly merge: (
      input: ManualMergeTagsInput,
      commandId?: UUID
    ) => Promise<void>
  }
  readonly conflictInbox: {
    readonly list: () => Promise<ConflictInboxItem[]>
    readonly dismiss: (
      targetCommandId: UUID,
      commandId?: UUID
    ) => Promise<void>
  }
}

export const library: LibraryApi = {
  bookshelf: {
    book: {
      rename: (id: UUID, title: string, commandId: UUID = createCommandId()) =>
        tauriBridge.bookRename(id, title, commandId),
      editMetadata: (
        id: UUID,
        patch: DirtyBookMetadataPatch,
        commandId: UUID = createCommandId()
      ) => tauriBridge.bookMetadataEdit(id, patch, commandId),
      archive: (id: UUID, commandId: UUID = createCommandId()) =>
        tauriBridge.booksArchive([id], commandId),
      archiveBatch: (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => tauriBridge.booksArchive(ids, commandId),
      moveToGroup: (
        id: UUID,
        groupId: UUID | null,
        commandId: UUID = createCommandId()
      ) => tauriBridge.booksMoveToGroup([id], groupId, commandId),
      moveBatchToGroup: (
        ids: readonly UUID[],
        groupId: UUID | null,
        commandId: UUID = createCommandId()
      ) => tauriBridge.booksMoveToGroup(ids, groupId, commandId),
      bindTag: (
        bookId: UUID,
        binding: BookTag,
        commandId: UUID = createCommandId()
      ) => tauriBridge.bookTagBind(bookId, binding, commandId),
      unbindTag: (
        id: UUID,
        tagId: UUID,
        commandId: UUID = createCommandId()
      ) => tauriBridge.bookTagUnbind(id, tagId, commandId),
      merge: (
        input: ManualMergeBooksInput,
        commandId: UUID = createCommandId()
      ) => tauriBridge.mergeBooks(input, commandId),
    },
    archive: {
      restoreBatch: (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => tauriBridge.archivedBooksRestore(ids, commandId),
      purgeBatch: (ids: readonly UUID[], commandId: UUID = createCommandId()) =>
        tauriBridge.archivedBooksPurge(ids, commandId),
      restoreGroupsBatch: (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => tauriBridge.archivedGroupsRestore(ids, commandId),
      purgeGroupsBatch: (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => tauriBridge.archivedGroupsPurge(ids, commandId),
    },
  },
  group: {
    create: (input: GroupCreateInput, commandId: UUID = createCommandId()) =>
      tauriBridge.groupCreate(input, commandId),
    rename: (id: UUID, name: string, commandId: UUID = createCommandId()) =>
      tauriBridge.groupRename(id, name, commandId),
    move: (
      id: UUID,
      parentId: UUID | null,
      commandId: UUID = createCommandId()
    ) => tauriBridge.groupMove(id, parentId, commandId),
    dissolve: (id: UUID, commandId: UUID = createCommandId()) =>
      tauriBridge.groupDissolve(id, commandId),
    archive: (id: UUID, commandId: UUID = createCommandId()) =>
      tauriBridge.groupArchive(id, commandId),
    merge: (
      input: ManualMergeGroupsInput,
      commandId: UUID = createCommandId()
    ) => tauriBridge.mergeGroups(input, commandId),
  },
  tag: {
    define: (
      definition: TagDefinitionInput,
      commandId: UUID = createCommandId()
    ) => tauriBridge.tagDefine(definition, commandId),
    rename: (id: UUID, name: string, commandId: UUID = createCommandId()) =>
      tauriBridge.tagRename(id, name, commandId),
    recolor: (id: UUID, color: string, commandId: UUID = createCommandId()) =>
      tauriBridge.tagRecolor(id, color, commandId),
    move: (
      id: UUID,
      parentId: UUID | null,
      commandId: UUID = createCommandId()
    ) => tauriBridge.tagMove(id, parentId, commandId),
    undefine: (
      id: UUID,
      strategy: UndefineTagStrategy,
      commandId: UUID = createCommandId()
    ) => tauriBridge.tagUndefine(id, strategy, commandId),
    merge: (
      input: ManualMergeTagsInput,
      commandId: UUID = createCommandId()
    ) => tauriBridge.mergeTags(input, commandId),
  },
  conflictInbox: {
    list: () => tauriBridge.conflictInboxList(),
    dismiss: (targetCommandId: UUID, commandId: UUID = createCommandId()) =>
      tauriBridge.conflictInboxDismiss(targetCommandId, commandId),
  },
}
