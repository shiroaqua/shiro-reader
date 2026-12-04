export type UUID = string;

export type BookSyncState = "local_only" | "cloud_synced";
export type BookFormatType = "EPUB" | "PDF";

export interface Book {
  id: UUID;
  title: string;
  file_hash: string;
  book_type: BookFormatType;
  file_size: number;
  sync_state: BookSyncState;
  has_local_file: boolean;
  group_id: UUID | null;
  created_at: string;
  updated_at: string;
}

export interface BookMetadata {
  book_id: UUID;
  subtitle: string | null;
  authors: string[];
  publisher: string | null;
  published_date: string | null;
  language: string | null;
  description: string | null;
  identifier: string | null;
  book_type: string;
  file_size: number;
  page_count: number | null;
  created_at: string;
  updated_at: string;
}

export interface EditableBookMetadata {
  subtitle: string;
  authors: string[];
  publisher: string;
  published_date: string;
  language: string;
  description: string;
  identifier: string;
}

export interface BookGroup {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  created_at: string;
  updated_at: string;
}

export interface GroupTreeNode extends BookGroup {
  children: GroupTreeNode[];
}

export interface ArchivedBook extends Book {
  archived_at: string;
}

export interface ArchivedBookItem extends ArchivedBook {
  kind: "book";
}

export interface ArchivedGroupPreviewBook {
  id: UUID;
  has_local_file: boolean;
}

export interface ArchivedGroup {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  created_at: string;
  updated_at: string;
  archived_at: string;
  child_group_count: number;
  book_count: number;
  preview_books: ArchivedGroupPreviewBook[];
}

export interface ArchivedGroupItem extends ArchivedGroup {
  kind: "group";
}

export type ArchivedItem = ArchivedBookItem | ArchivedGroupItem;

export type TagValueType =
  | "none"
  | "number"
  | "text"
  | "date"
  | "language"
  | "issn_isbn"
  | "clc"
  | "ddc"
  | "lcc";

export interface Tag {
  id: UUID;
  name: string;
  parent_id: UUID | null;
  color: string;
  value_type: TagValueType;
  value_regex: string | null;
  created_at: string;
  updated_at: string;
}

export type TagDefinitionInput = Omit<
  Tag,
  "id" | "value_regex" | "created_at" | "updated_at"
> & {
  id?: UUID | undefined;
};

export interface TagTreeNode extends Tag {
  children: TagTreeNode[];
}

export interface BookTag {
  tag_id: UUID;
  value: string | null;
}

export interface BookTagIndexEntry {
  book_id: UUID;
  tags: BookTag[];
}

export interface BookDetail {
  title: string;
  file_hash: string;
  group_id: UUID | null;
  metadata: BookMetadata;
  tags: BookTag[];
  sync_state: BookSyncState;
  has_local_file: boolean;
}

export type UndefineTagStrategy = "CASCADE" | "PROMOTE";
