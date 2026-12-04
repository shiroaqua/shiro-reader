import { tauriBridge } from "./tauri-bridge"
import type { EditableBookMetadata } from "@shiro/ui-shared/lib/types"

export const library = {
  bookshelf: {
    book: {
      rename: (id: string, title: string) => tauriBridge.bookRename(id, title),
      editMetadata: (id: string, metadata: EditableBookMetadata) =>
        tauriBridge.bookMetadataEdit(id, metadata),
      archive: (id: string) => tauriBridge.booksArchive([id]),
      archiveBatch: (ids: string[]) => tauriBridge.booksArchive(ids),
      moveToGroup: (id: string, groupId: string | null) =>
        tauriBridge.booksMoveToGroup([id], groupId),
      moveBatchToGroup: (ids: string[], groupId: string | null) =>
        tauriBridge.booksMoveToGroup(ids, groupId),
      bindTag: (...args: Parameters<(typeof tauriBridge)["bookTagBind"]>) =>
        tauriBridge.bookTagBind(...args),
      unbindTag: (id: string, tagId: string) =>
        tauriBridge.bookTagUnbind(id, tagId),
    },
    archive: {
      restoreBatch: (ids: string[]) => tauriBridge.archivedBooksRestore(ids),
      purgeBatch: (ids: string[]) => tauriBridge.archivedBooksPurge(ids),
      restoreGroupsBatch: (ids: string[]) =>
        tauriBridge.archivedGroupsRestore(ids),
      purgeGroupsBatch: (ids: string[]) =>
        tauriBridge.archivedGroupsPurge(ids),
    },
  },
  group: {
    create: (...args: Parameters<(typeof tauriBridge)["groupCreate"]>) =>
      tauriBridge.groupCreate(...args),
    rename: (id: string, name: string) => tauriBridge.groupRename(id, name),
    move: (id: string, parentId: string | null) =>
      tauriBridge.groupMove(id, parentId),
    dissolve: (id: string) => tauriBridge.groupDissolve(id),
    archive: (id: string) => tauriBridge.groupArchive(id),
  },
  tag: {
    define: (...args: Parameters<(typeof tauriBridge)["tagDefine"]>) =>
      tauriBridge.tagDefine(...args),
    rename: (id: string, name: string) => tauriBridge.tagRename(id, name),
    recolor: (id: string, color: string) => tauriBridge.tagRecolor(id, color),
    move: (id: string, parentId: string | null) =>
      tauriBridge.tagMove(id, parentId),
    undefine: (...args: Parameters<(typeof tauriBridge)["tagUndefine"]>) =>
      tauriBridge.tagUndefine(...args),
  },
}
