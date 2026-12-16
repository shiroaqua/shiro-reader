import {
  commands,
  type DirtyBookMetadataPatchDto_Deserialize,
} from "@shiro/ui-shared/api/bindings"
import { reportUnknownIpcError } from "@shiro/ui-shared/api/ipc-error"
import { createCommandId } from "@shiro/ui-shared/lib/command-id"
import type {
  BookTag,
  ConflictInboxItem,
  DirtyBookMetadataPatch,
  TagDefinitionInput,
  UndefineTagStrategy,
  UUID,
} from "@shiro/ui-shared/lib/types"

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

function normalizeOptionalMetadataField(
  value: string | null | undefined
): string | null | undefined {
  if (value === undefined) return undefined
  if (value === null) return null
  return value.trim().length === 0 ? null : value
}

function normalizeBookMetadataPatch(
  metadata: DirtyBookMetadataPatch
): DirtyBookMetadataPatchDto_Deserialize {
  const patch: DirtyBookMetadataPatchDto_Deserialize = {}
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

async function runLibraryCommand<T>(action: () => Promise<T>): Promise<T> {
  try {
    return await action()
  } catch (error) {
    reportUnknownIpcError(error)
    throw error
  }
}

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
      rename: async (
        id: UUID,
        title: string,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() => commands.bookRename(commandId, id, title))
      },
      editMetadata: async (
        id: UUID,
        patch: DirtyBookMetadataPatch,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.bookMetadataEdit(
            commandId,
            id,
            normalizeBookMetadataPatch(patch)
          )
        )
      },
      archive: async (id: UUID, commandId: UUID = createCommandId()) => {
        await runLibraryCommand(() => commands.booksArchive(commandId, [id]))
      },
      archiveBatch: async (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.booksArchive(commandId, [...ids])
        )
      },
      moveToGroup: async (
        id: UUID,
        groupId: UUID | null,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.booksMoveToGroup(commandId, [id], groupId)
        )
      },
      moveBatchToGroup: async (
        ids: readonly UUID[],
        groupId: UUID | null,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.booksMoveToGroup(commandId, [...ids], groupId)
        )
      },
      bindTag: async (
        bookId: UUID,
        binding: BookTag,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.bookTagBind(commandId, bookId, binding.tag_id, binding.value)
        )
      },
      unbindTag: async (
        id: UUID,
        tagId: UUID,
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.bookTagUnbind(commandId, id, tagId)
        )
      },
      merge: async (
        input: ManualMergeBooksInput,
        commandId: UUID = createCommandId()
      ) => {
        for (const [index, sourceBookId] of input.mergeBookIds.entries()) {
          const itemCommandId = index === 0 ? commandId : createCommandId()
          await runLibraryCommand(() =>
            commands.mergeBooks({
              commandId: itemCommandId,
              sourceBookId,
              targetBookId: input.keepBookId,
            })
          )
        }
      },
    },
    archive: {
      restoreBatch: async (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.archivedBooksRestore(commandId, [...ids])
        )
      },
      purgeBatch: async (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.archivedBooksPurge(commandId, [...ids])
        )
      },
      restoreGroupsBatch: async (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.archivedGroupsRestore(commandId, [...ids])
        )
      },
      purgeGroupsBatch: async (
        ids: readonly UUID[],
        commandId: UUID = createCommandId()
      ) => {
        await runLibraryCommand(() =>
          commands.archivedGroupsPurge(commandId, [...ids])
        )
      },
    },
  },
  group: {
    create: async (
      input: GroupCreateInput,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() =>
        commands.groupCreate(commandId, input.id, input.name, input.parent_id)
      )
    },
    rename: async (
      id: UUID,
      name: string,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() => commands.groupRename(commandId, id, name))
    },
    move: async (
      id: UUID,
      parentId: UUID | null,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() =>
        commands.groupMove(commandId, id, parentId)
      )
    },
    dissolve: async (id: UUID, commandId: UUID = createCommandId()) => {
      await runLibraryCommand(() => commands.groupDissolve(commandId, id))
    },
    archive: async (id: UUID, commandId: UUID = createCommandId()) => {
      await runLibraryCommand(() => commands.groupArchive(commandId, id))
    },
    merge: async (
      input: ManualMergeGroupsInput,
      commandId: UUID = createCommandId()
    ) => {
      for (const [index, sourceGroupId] of input.mergeGroupIds.entries()) {
        const itemCommandId = index === 0 ? commandId : createCommandId()
        await runLibraryCommand(() =>
          commands.mergeGroups({
            commandId: itemCommandId,
            sourceGroupId,
            targetGroupId: input.keepGroupId,
          })
        )
      }
    },
  },
  tag: {
    define: async (
      definition: TagDefinitionInput,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() =>
        commands.tagDefine(
          commandId,
          definition.id,
          definition.name,
          definition.parent_id,
          definition.color,
          definition.value_rule
        )
      )
    },
    rename: async (
      id: UUID,
      name: string,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() => commands.tagRename(commandId, id, name))
    },
    recolor: async (
      id: UUID,
      color: string,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() => commands.tagRecolor(commandId, id, color))
    },
    move: async (
      id: UUID,
      parentId: UUID | null,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() => commands.tagMove(commandId, id, parentId))
    },
    undefine: async (
      id: UUID,
      strategy: UndefineTagStrategy,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() =>
        commands.tagUndefine(commandId, id, strategy)
      )
    },
    merge: async (
      input: ManualMergeTagsInput,
      commandId: UUID = createCommandId()
    ) => {
      for (const [index, sourceTagId] of input.mergeTagIds.entries()) {
        const itemCommandId = index === 0 ? commandId : createCommandId()
        await runLibraryCommand(() =>
          commands.mergeTags({
            commandId: itemCommandId,
            sourceTagId,
            targetTagId: input.keepTagId,
          })
        )
      }
    },
  },
  conflictInbox: {
    list: () => runLibraryCommand(() => commands.conflictInboxList()),
    dismiss: async (
      targetCommandId: UUID,
      commandId: UUID = createCommandId()
    ) => {
      await runLibraryCommand(() =>
        commands.conflictInboxDismiss(commandId, targetCommandId)
      )
    },
  },
}
