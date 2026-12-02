import { tauriBridge } from "./tauri-bridge"
import type { EditableBookMetadata } from "@shiro/ui-shared/lib/types"

export const library = {
  bookshelf: {
    book: {
      list: () => tauriBridge.booksList(),
      rename: (id: string, title: string) => tauriBridge.bookRename(id, title),
      getMetadata: (id: string) => tauriBridge.bookMetadataGet(id),
      editMetadata: (id: string, metadata: EditableBookMetadata) =>
        tauriBridge.bookMetadataEdit(id, metadata),
      delete: (id: string) => tauriBridge.booksDelete([id]),
      deleteBatch: (ids: string[]) => tauriBridge.booksDelete(ids),
      getTags: (id: string) => tauriBridge.bookTagsList(id),
      bindTag: (...args: Parameters<(typeof tauriBridge)["bookTagBind"]>) =>
        tauriBridge.bookTagBind(...args),
      unbindTag: (id: string, tagId: string) =>
        tauriBridge.bookTagUnbind(id, tagId),
    },
    trash: {
      list: () => tauriBridge.trashList(),
      restoreBatch: (ids: string[]) => tauriBridge.trashRestore(ids),
      permanentlyDeleteBatch: (ids: string[]) =>
        tauriBridge.trashPermanentlyDelete(ids),
    },
  },
  tag: {
    list: () => tauriBridge.tagsList(),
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
