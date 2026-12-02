use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use futures_util::TryStreamExt;
use shiro_core::{
    application::library::{
        book::{
            commands::{
                AddBookCommand, AddBookmarkCommand, AddHighlightCommand, ArchiveBookCommand,
                ChangeBookmarkLabelCommand, ClearBookmarkLabelCommand, EditBookMetadataCommand,
                PurgeArchivedBooksCommand, RemoveBookmarkCommand, RemoveHighlightCommand,
                RestoreBookCommand,
            },
            dto::{
                BookmarkLocatorDto, EpubPointTargetDto, EpubRangeTargetDto, HighlightAppearanceDto,
                HighlightLocatorDto, HighlightStyleDto, NormalizedRectDto, PdfDestDto, PdfPageRectsDto,
                PdfSelectionTargetDto,
            },
            errors::{BookApplicationError, BookmarkApplicationError, HighlightApplicationError},
            file::errors::BookFileApplicationError,
            queries::{
                GetBookCoverQuery, GetBookMetadataQuery, GetBookmarkQuery, GetBooksQuery,
                GetHighlightQuery, ListBookmarksQuery, ListHighlightsQuery,
            },
        },
        errors::LibraryApplicationError,
        ports::BookFileMetadata,
        tag::{
            commands::{BindBookTagCommand, DefineTagCommand, UndefineTagCommand},
            queries::GetBookTagsQuery,
        },
    },
    domain::library::{
        book::value_objects::BookType,
        tag::value_objects::TagUndefineStrategy,
    },
    infrastructure::library_runtime::LocalLibrary,
};
use tokio::io::AsyncReadExt;

fn empty_book_metadata_edit(id: impl Into<String>) -> EditBookMetadataCommand {
    EditBookMetadataCommand {
        id: id.into(),
        subtitle: String::new(),
        authors: Vec::new(),
        publisher: String::new(),
        published_date: String::new(),
        language: String::new(),
        description: String::new(),
        identifier: String::new(),
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

async fn upload_bytes(library: &LocalLibrary, bytes: &[u8]) -> String {
    let hash = blake3::hash(bytes).to_hex().to_string();
    library
        .book_file_service()
        .upload_book_file(hash.clone(), bytes.len() as u64, Cursor::new(bytes.to_vec()))
        .await
        .expect("upload valid book file");
    hash
}

async fn read_cover_bytes(library: &LocalLibrary, book_id: &str) -> (Vec<u8>, String) {
    let (mut stream, mime) = library
        .book_query_service()
        .get_cover(GetBookCoverQuery {
            id: book_id.to_owned(),
        })
        .await
        .expect("read cover");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.try_next().await.expect("cover stream chunk") {
        bytes.extend_from_slice(&chunk);
    }
    (bytes, mime)
}

#[tokio::test]
async fn local_library_operates_without_identity_or_axum_and_persists_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let pdf_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_pattern.pdf"))
        .expect("smoke_pattern.pdf fixture");
    let epub_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_cover.epub"))
        .expect("smoke_cover.epub fixture");

    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    // Local mode must NOT create any identity database or per-user directory structure.
    assert!(dir.path().join("library.db").is_file());
    assert!(!dir.path().join("user.db").exists());
    assert!(!dir.path().join("users").exists());

    // New local libraries start with an empty tag tree.
    let initial_tags = library
        .tag_query_service()
        .get_tree()
        .await
        .expect("get tree");
    assert!(initial_tags.is_empty());

    // Upload PDF and EPUB directly via LocalLibrary context.
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;
    let epub_hash = upload_bytes(&library, &epub_bytes).await;

    let pdf_book = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "Smoke Pattern PDF".into(),
            pdf_hash.clone(),
        ))
        .await
        .expect("create pdf book");
    assert_eq!(pdf_book.book_type, "PDF");

    let epub_book = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "Smoke Cover EPUB".into(),
            epub_hash.clone(),
        ))
        .await
        .expect("create epub book");
    assert_eq!(epub_book.book_type, "EPUB");

    // Verify EPUB cover is the real embedded 128x192 PNG cover.
    let (epub_cover, epub_mime) = read_cover_bytes(&library, &epub_book.id).await;
    assert_eq!(epub_mime, "image/png");
    let epub_img = image::load_from_memory(&epub_cover)
        .expect("decode epub cover")
        .to_rgba8();
    assert_eq!(epub_img.dimensions(), (128, 192));

    // Without PDFium configured, PDF cover deterministically falls back to a 1000x1600 blank PNG.
    let (pdf_cover, pdf_mime) = read_cover_bytes(&library, &pdf_book.id).await;
    assert_eq!(pdf_mime, "image/png");
    let pdf_img = image::load_from_memory(&pdf_cover)
        .expect("decode pdf cover")
        .to_rgba8();
    assert_eq!(pdf_img.dimensions(), (1000, 1600));
    assert!(pdf_img.pixels().all(|px| px.0 == [255, 255, 255, 255]));

    // Create custom tag and bind it to the PDF book.
    let custom_tag = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Science".into(),
            None,
            "#336699".into(),
            true,
            Some(r"[A-Za-z]+".into()),
        ))
        .await
        .expect("define tag");
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: pdf_book.id.clone(),
            tag_id: custom_tag.id.clone(),
            value: Some("Physics".into()),
        })
        .await
        .expect("bind tag");

    // Restart library at the same root directory.
    drop(library);
    let reopened = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library");

    // Verify books, raw bytes, tags, and bindings all survived restart cleanly.
    let books = reopened
        .book_query_service()
        .list_books(GetBooksQuery { ids: vec![] })
        .await
        .expect("list books after restart");
    assert_eq!(books.len(), 2);

    let parsed_pdf_hash = blake3::Hash::from_hex(&pdf_hash).expect("valid pdf hash hex");
    let mut opened = reopened
        .book_file_service()
        .open_book_file_range(&parsed_pdf_hash, 0, None)
        .await
        .expect("open raw pdf range after restart");
    assert_eq!(opened.total_size, pdf_bytes.len() as u64);
    assert_eq!(opened.offset, 0);
    assert_eq!(opened.length, pdf_bytes.len() as u64);
    let mut restored_pdf = Vec::new();
    opened
        .reader
        .read_to_end(&mut restored_pdf)
        .await
        .expect("read restored pdf");
    assert_eq!(restored_pdf, pdf_bytes);

    let tags_after = reopened
        .tag_query_service()
        .get_tree()
        .await
        .expect("tag tree after restart");
    assert_eq!(tags_after.len(), 1);
    assert_eq!(tags_after[0].tag.name, "Science");

    let bindings = reopened
        .tag_query_service()
        .get_book_tags(GetBookTagsQuery {
            book_id: pdf_book.id.clone(),
        })
        .await
        .expect("book tags after restart");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].tag_id, custom_tag.id);
    assert_eq!(bindings[0].value.as_deref(), Some("Physics"));
}

#[tokio::test]
async fn local_library_rejects_corrupted_file_and_non_directory_root_without_overwriting() {
    let dir = tempfile::tempdir().unwrap();

    // Case 1: root path points to a regular file -> must fail explicitly.
    let file_as_root = dir.path().join("not-a-dir");
    fs::write(&file_as_root, b"hello").unwrap();
    let err = LocalLibrary::open(&file_as_root, None)
        .await
        .err()
        .expect("regular file root must fail");
    assert!(err.to_string().contains("not a directory"), "{err}");

    // Case 2: corrupted library.db -> must fail explicitly and preserve original bytes.
    let corrupt_root = dir.path().join("corrupt-lib");
    fs::create_dir_all(&corrupt_root).unwrap();
    let corrupt_db = corrupt_root.join("library.db");
    let sentinel = b"NOT A REAL SQLITE DATABASE FILE!!";
    fs::write(&corrupt_db, sentinel).unwrap();
    let err = LocalLibrary::open(&corrupt_root, None)
        .await
        .err()
        .expect("corrupted sqlite file must fail");
    assert!(err.to_string().contains("corrupted"), "{err}");
    assert_eq!(
        fs::read(&corrupt_db).unwrap(),
        sentinel,
        "corrupted file must not be overwritten"
    );
}

#[tokio::test]
async fn local_library_wal_checkpoint_keeps_database_self_contained_for_offline_copy() {
    let source = tempfile::tempdir().unwrap();
    let epub_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_cover.epub"))
        .expect("smoke_cover.epub fixture");

    let library = LocalLibrary::open(source.path(), None)
        .await
        .expect("open local library with WAL enabled");
    let hash = upload_bytes(&library, &epub_bytes).await;
    let book = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "WAL Checkpoint Book".into(),
            hash,
        ))
        .await
        .expect("create book");

    let db_path = library.db_path().to_path_buf();
    drop(library);
    shiro_core::infrastructure::db::pool::checkpoint_library_wal(&db_path)
        .await
        .expect("checkpoint WAL after close");

    // Copy only library.db and books/ (excluding any -wal/-shm sidecars) to verify self-consistency.
    let copy_dir = tempfile::tempdir().unwrap();
    fs::copy(
        source.path().join("library.db"),
        copy_dir.path().join("library.db"),
    )
    .expect("copy library.db");
    copy_dir_recursive(&source.path().join("books"), &copy_dir.path().join("books"));

    let reopened = LocalLibrary::open(copy_dir.path(), None)
        .await
        .expect("reopen copied library");
    let books = reopened
        .book_query_service()
        .list_books(GetBooksQuery { ids: vec![] })
        .await
        .expect("list books in copied library");
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].id, book.id);
    assert_eq!(books[0].title, "WAL Checkpoint Book");
}

#[tokio::test]
async fn undefine_tag_promote_allows_child_with_same_name_as_deleted_parent() {
    let dir = tempfile::tempdir().unwrap();
    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    // Case 1: Root tag "Same" -> child tag "Same" promoted to root.
    let root = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Same".into(),
            None,
            "#112233".into(),
            false,
            None,
        ))
        .await
        .expect("define root Same");
    let child = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Same".into(),
            Some(root.id.clone()),
            "#445566".into(),
            false,
            None,
        ))
        .await
        .expect("define child Same");

    library
        .tag_command_service()
        .undefine_tag(UndefineTagCommand {
            id: root.id.clone(),
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .expect("promoting same-named child to root must succeed");

    let tree = library
        .tag_query_service()
        .get_tree()
        .await
        .expect("list tag tree");
    assert!(tree.iter().all(|node| node.tag.id != root.id));
    let promoted_root = tree
        .iter()
        .find(|node| node.tag.id == child.id)
        .expect("promoted child should be a root tag");
    assert_eq!(promoted_root.tag.name, "Same");
    assert_eq!(promoted_root.tag.parent_id, None);
    assert_eq!(promoted_root.tag.color, "#445566");

    // Case 2: Nested Grandparent -> Parent("Nested") -> Child("Nested") promoted under Grandparent.
    let parent = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Nested".into(),
            Some(child.id.clone()),
            "#223344".into(),
            false,
            None,
        ))
        .await
        .expect("define parent Nested");
    let grandchild = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Nested".into(),
            Some(parent.id.clone()),
            "#778899".into(),
            false,
            None,
        ))
        .await
        .expect("define grandchild Nested");

    library
        .tag_command_service()
        .undefine_tag(UndefineTagCommand {
            id: parent.id.clone(),
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .expect("promoting same-named grandchild under grandparent must succeed");

    let tree = library
        .tag_query_service()
        .get_tree()
        .await
        .expect("list tag tree after nested promote");
    let grandparent = tree
        .iter()
        .find(|node| node.tag.id == child.id)
        .expect("grandparent tag should still exist");
    assert_eq!(grandparent.children.len(), 1);
    assert_eq!(grandparent.children[0].tag.id, grandchild.id);
    assert_eq!(grandparent.children[0].tag.name, "Nested");
    assert_eq!(
        grandparent.children[0].tag.parent_id.as_deref(),
        Some(child.id.as_str())
    );
    assert_eq!(grandparent.children[0].tag.color, "#778899");
}

#[tokio::test]
async fn local_book_file_storage_supports_info_open_range_and_positional_read_within_container_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_cover.epub"))
        .expect("smoke_cover.epub fixture");
    let pdf_bytes = fs::read(workspace_root().join("scripts/packaging/fixtures/smoke_pattern.pdf"))
        .expect("smoke_pattern.pdf fixture");

    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    let epub_hash_hex = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash_hex = upload_bytes(&library, &pdf_bytes).await;
    let epub_hash = blake3::Hash::from_hex(&epub_hash_hex).expect("epub hash");
    let pdf_hash = blake3::Hash::from_hex(&pdf_hash_hex).expect("pdf hash");

    let epub_size = epub_bytes.len() as u64;
    let pdf_size = pdf_bytes.len() as u64;

    let epub_meta = library
        .book_file_service()
        .get_book_file_metadata(&epub_hash)
        .expect("epub file metadata");
    assert_eq!(epub_meta.book_type(), BookType::EPUB);
    assert_eq!(epub_meta.file_size(), epub_size);

    let pdf_meta = library
        .book_file_service()
        .get_book_file_metadata(&pdf_hash)
        .expect("pdf file metadata");
    assert_eq!(pdf_meta.book_type(), BookType::PDF);
    assert_eq!(pdf_meta.file_size(), pdf_size);

    // open_range across head, middle, clamped tail, and zero-length at EOF.
    for (offset, req_len, expected_slice) in [
        (0u64, Some(32u64), &epub_bytes[..32]),
        (128u64, Some(256u64), &epub_bytes[128..384]),
        (epub_size - 64, Some(9999u64), &epub_bytes[epub_bytes.len() - 64..]),
        (epub_size, Some(0u64), &[][..]),
    ] {
        let mut opened = library
            .book_file_service()
            .open_book_file_range(&epub_hash, offset, req_len)
            .await
            .expect("open_range in bounds");
        assert_eq!(opened.total_size, epub_size);
        assert_eq!(opened.offset, offset);
        assert_eq!(opened.length, expected_slice.len() as u64);
        let mut actual = Vec::new();
        opened.reader.read_to_end(&mut actual).await.unwrap();
        assert_eq!(actual.as_slice(), expected_slice);
    }

    // open_range rejects offset == size for non-zero reads, offset > size, and u64::MAX.
    for (offset, req_len) in [
        (epub_size, None),
        (epub_size, Some(1)),
        (epub_size + 1, Some(0)),
        (u64::MAX, Some(1)),
    ] {
        let err = library
            .book_file_service()
            .open_book_file_range(&epub_hash, offset, req_len)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            LibraryApplicationError::BookFile(BookFileApplicationError::RangeNotSatisfiable {
                file_size
            }) if file_size == epub_size
        ));
    }

    // read_exact_at across head, middle, tail, and zero-length at EOF without leaking storage metadata.
    let head = library
        .book_file_service()
        .read_book_file_exact_at(&epub_hash, 0, 30)
        .await
        .expect("read head exact");
    assert_eq!(head.as_ref(), &epub_bytes[..30]);

    let mid = library
        .book_file_service()
        .read_book_file_exact_at(&epub_hash, 128, 300)
        .await
        .expect("read mid exact");
    assert_eq!(mid.as_ref(), &epub_bytes[128..428]);

    let tail = library
        .book_file_service()
        .read_book_file_exact_at(&epub_hash, epub_size - 22, 22)
        .await
        .expect("read tail exact");
    assert_eq!(tail.as_ref(), &epub_bytes[epub_bytes.len() - 22..]);

    let empty_eof = library
        .book_file_service()
        .read_book_file_exact_at(&epub_hash, epub_size, 0)
        .await
        .expect("read zero bytes at EOF");
    assert!(empty_eof.is_empty());

    let pdf_full = library
        .book_file_service()
        .read_book_file_exact_at(&pdf_hash, 0, pdf_bytes.len())
        .await
        .expect("read full pdf exact");
    assert_eq!(pdf_full.as_ref(), pdf_bytes.as_slice());

    for (offset, len) in [
        (epub_size, 1usize),
        (epub_size - 4, 5usize),
        (epub_size + 1, 0usize),
        (u64::MAX - 2, 10usize),
    ] {
        let err = library
            .book_file_service()
            .read_book_file_exact_at(&epub_hash, offset, len)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            LibraryApplicationError::BookFile(BookFileApplicationError::RangeNotSatisfiable {
                file_size
            }) if file_size == epub_size
        ));
    }
}

#[tokio::test]
async fn local_library_book_metadata_extracts_persists_updates_and_cascades_on_permanent_delete() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
        .expect("sample_document.epub fixture");

    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    let hash = upload_bytes(&library, &epub_bytes).await;
    let created = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "Sample Metadata Book".into(),
            hash,
        ))
        .await
        .expect("create book");

    let initial_meta = library
        .book_query_service()
        .get_book_metadata(GetBookMetadataQuery {
            id: created.id.clone(),
        })
        .await
        .expect("get initial metadata");
    assert_eq!(initial_meta.book_id, created.id);
    assert_eq!(initial_meta.book_type, "EPUB");
    assert_eq!(initial_meta.file_size, epub_bytes.len() as u64);
    assert_eq!(initial_meta.page_count, None);
    assert_eq!(initial_meta.created_at, created.created_at);
    let initial_updated_at: jiff::Timestamp = initial_meta.updated_at.parse().unwrap();
    let created_updated_at: jiff::Timestamp = created.updated_at.parse().unwrap();
    assert!(initial_updated_at >= created_updated_at);

    // One edit command persists all seven metadata fields.
    let mut edit = empty_book_metadata_edit(created.id.clone());
    edit.subtitle = "Second Edition".into();
    edit.authors = vec!["Ada Lovelace".into(), "Grace Hopper".into()];
    edit.publisher = "Shiro Press".into();
    edit.published_date = "2025-08".into();
    edit.language = "zh-hans-cn".into();
    edit.description = "First paragraph.\nSecond paragraph.".into();
    edit.identifier = "CN 11-0106".into();
    library
        .book_command_service()
        .edit_book_metadata(edit)
        .await
        .expect("update metadata");

    // Restart library and verify persisted values & canonicalization.
    drop(library);
    let reopened = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library");

    let persisted = reopened
        .book_query_service()
        .get_book_metadata(GetBookMetadataQuery {
            id: created.id.clone(),
        })
        .await
        .expect("get persisted metadata");
    assert_eq!(persisted.subtitle.as_deref(), Some("Second Edition"));
    assert_eq!(persisted.authors, vec!["Ada Lovelace", "Grace Hopper"]);
    assert_eq!(persisted.publisher.as_deref(), Some("Shiro Press"));
    assert_eq!(persisted.published_date.as_deref(), Some("2025-08"));
    assert_eq!(persisted.language.as_deref(), Some("zh-Hans-CN"));
    assert_eq!(
        persisted.description.as_deref(),
        Some("First paragraph.\nSecond paragraph.")
    );
    assert_eq!(persisted.identifier.as_deref(), Some("CN:11-0106"));
    assert_eq!(persisted.page_count, None);
    assert_eq!(persisted.file_size, epub_bytes.len() as u64);
    assert_eq!(persisted.created_at, created.created_at);
    let persisted_updated_at: jiff::Timestamp = persisted.updated_at.parse().unwrap();
    assert!(persisted_updated_at >= initial_updated_at);
    assert!(persisted_updated_at > created_updated_at);

    // Empty strings and an empty authors list clear all editable metadata fields together.
    reopened
        .book_command_service()
        .edit_book_metadata(empty_book_metadata_edit(created.id.clone()))
        .await
        .expect("clear metadata");
    let after_clear = reopened
        .book_query_service()
        .get_book_metadata(GetBookMetadataQuery {
            id: created.id.clone(),
        })
        .await
        .expect("get metadata after clear");
    assert_eq!(after_clear.subtitle, None);
    assert!(after_clear.authors.is_empty());
    assert_eq!(after_clear.publisher, None);
    assert_eq!(after_clear.published_date, None);
    assert_eq!(after_clear.language, None);
    assert_eq!(after_clear.description, None);
    assert_eq!(after_clear.identifier, None);
    reopened
        .book_command_service()
        .edit_book_metadata(empty_book_metadata_edit(created.id.clone()))
        .await
        .expect("unchanged full edit is accepted");

    // Archiving blocks metadata access; restoring preserves the cleared metadata.
    reopened
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: created.id.clone(),
        })
        .await
        .expect("archive book");
    assert!(matches!(
        reopened
            .book_query_service()
            .get_book_metadata(GetBookMetadataQuery {
                id: created.id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    assert!(matches!(
        reopened
            .book_command_service()
            .edit_book_metadata(empty_book_metadata_edit(created.id.clone()))
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));

    reopened
        .book_command_service()
        .restore_book(RestoreBookCommand {
            id: created.id.clone(),
        })
        .await
        .expect("restore book");
    let after_restore = reopened
        .book_query_service()
        .get_book_metadata(GetBookMetadataQuery {
            id: created.id.clone(),
        })
        .await
        .expect("metadata preserved after restore");
    assert_eq!(after_restore.identifier, None);

    let mut edit = empty_book_metadata_edit(created.id.clone());
    edit.subtitle = after_restore.subtitle.unwrap_or_default();
    edit.authors = after_restore.authors;
    edit.publisher = after_restore.publisher.unwrap_or_default();
    edit.published_date = after_restore.published_date.unwrap_or_default();
    edit.language = "en".into();
    edit.description = after_restore.description.unwrap_or_default();
    edit.identifier = after_restore.identifier.unwrap_or_default();
    reopened
        .book_command_service()
        .edit_book_metadata(edit)
        .await
        .expect("metadata edit succeeds again after restore");

    // Purging cascades removal of book_metadata row.
    reopened
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: created.id.clone(),
        })
        .await
        .expect("archive before purge");
    reopened
        .book_command_service()
        .purge_archived_books(PurgeArchivedBooksCommand {
            ids: vec![created.id.clone()],
        })
        .await
        .expect("permanently delete book");

    assert!(matches!(
        reopened
            .book_query_service()
            .get_book_metadata(GetBookMetadataQuery { id: created.id })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
}

#[tokio::test]
async fn local_library_bookmarks_and_highlights_persist_query_merge_and_cascade() {
    let dir = tempfile::tempdir().unwrap();
    let epub_bytes = fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
        .expect("sample_document.epub fixture");
    let pdf_bytes = fs::read(workspace_root().join("crates/core/tests/samples/sample_document.pdf"))
        .expect("sample_document.pdf fixture");

    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    let epub_hash = upload_bytes(&library, &epub_bytes).await;
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;

    let epub_book = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "Bookmarks EPUB".into(),
            epub_hash,
        ))
        .await
        .expect("create epub book");
    let pdf_book = library
        .book_command_service()
        .add_book(AddBookCommand::new(
            "Bookmarks PDF".into(),
            pdf_hash,
        ))
        .await
        .expect("create pdf book");

    // 1. EPUB bookmarks normalize href, reject duplicates, support label updates & section queries.
    let bm1 = library
        .book_command_service()
        .add_bookmark(AddBookmarkCommand::new(
            epub_book.id.clone(),
            BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "./OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::Cfi {
                    cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
                },
            },
            Some(0.15),
            Some("Ch1 start".into()),
        ))
        .await
        .expect("create epub bookmark 1");
    assert!(matches!(
        &bm1.locator,
        BookmarkLocatorDto::Epub { href, .. } if href == "OEBPS/ch1.xhtml"
    ));

    assert!(matches!(
        library
            .book_command_service()
            .add_bookmark(AddBookmarkCommand::new(
                epub_book.id.clone(),
                BookmarkLocatorDto::Epub {
                    spine_index: Some(0),
                    href: "/OEBPS/ch1.xhtml".into(),
                    target: EpubPointTargetDto::Cfi {
                        cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
                    },
                },
                None,
                None,
            ))
            .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::AlreadyExists
        ))
    ));

    let bm2 = library
        .book_command_service()
        .add_bookmark(AddBookmarkCommand::new(
            epub_book.id.clone(),
            BookmarkLocatorDto::Epub {
                spine_index: Some(1),
                href: "OEBPS/ch2.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
            },
            Some(0.65),
            None,
        ))
        .await
        .expect("create epub bookmark 2");

    let updated_bm1 = library
        .book_command_service()
        .change_bookmark_label(ChangeBookmarkLabelCommand {
            book_id: epub_book.id.clone(),
            bookmark_id: bm1.id.clone(),
            label: "Updated Ch1".into(),
        })
        .await
        .expect("update bookmark label");
    assert_eq!(updated_bm1.label.as_deref(), Some("Updated Ch1"));

    let ch1_bookmarks = library
        .book_query_service()
        .list_bookmarks(ListBookmarksQuery {
            book_id: epub_book.id.clone(),
            href: Some("/OEBPS/ch1.xhtml".into()),
            page_index: None,
        })
        .await
        .expect("list ch1 bookmarks");
    assert_eq!(ch1_bookmarks.len(), 1);
    assert_eq!(ch1_bookmarks[0].id, bm1.id);

    // 2. PDF bookmarks canonicalize -0.0 and detect duplicates via SQLite unique index.
    let pdf_bm = library
        .book_command_service()
        .add_bookmark(AddBookmarkCommand::new(
            pdf_book.id.clone(),
            BookmarkLocatorDto::Pdf {
                page_index: 3,
                target: PdfDestDto::Xyz {
                    left: Some(-0.0),
                    top: Some(120.0),
                    zoom: Some(1.5),
                    normalized_top: Some(0.4),
                },
            },
            Some(0.3),
            Some("PDF Page 4".into()),
        ))
        .await
        .expect("create pdf bookmark");
    assert!(matches!(
        library
            .book_command_service()
            .add_bookmark(AddBookmarkCommand::new(
                pdf_book.id.clone(),
                BookmarkLocatorDto::Pdf {
                    page_index: 3,
                    target: PdfDestDto::Xyz {
                        left: Some(0.0),
                        top: Some(120.0),
                        zoom: Some(1.5),
                        normalized_top: Some(0.4),
                    },
                },
                None,
                None,
            ))
            .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::AlreadyExists
        ))
    ));

    // 3. EPUB highlight persists and merges idempotently when identical.
    let shared_locator = HighlightLocatorDto::Epub {
        spine_index: Some(0),
        href: "./OEBPS/ch1.xhtml".into(),
        target: EpubRangeTargetDto {
            cfi: "epubcfi(/6/4[ch1]!/4/2,/1:0,/3:15)".into(),
        },
    };
    let h1 = library
        .book_command_service()
        .add_highlight(AddHighlightCommand::new(
            epub_book.id.clone(),
            shared_locator.clone(),
            Some(0.12),
            "Highlighted sentence".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        ))
        .await
        .expect("create highlight h1");
    assert_eq!(h1.appearance.color.as_deref(), Some("#FFEB3BFF"));

    let h1_merged = library
        .book_command_service()
        .add_highlight(AddHighlightCommand::new(
            epub_book.id.clone(),
            shared_locator,
            Some(0.12),
            "Highlighted sentence".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        ))
        .await
        .expect("merge identical highlight");
    assert_eq!(h1_merged.id, h1.id);

    let ch1_highlights = library
        .book_query_service()
        .list_highlights(ListHighlightsQuery {
            book_id: epub_book.id.clone(),
            href: Some("/OEBPS/ch1.xhtml".into()),
            page_index: None,
        })
        .await
        .expect("list ch1 highlights");
    assert_eq!(ch1_highlights.len(), 1);
    assert_eq!(ch1_highlights[0].id, h1.id);

    // 4. Multi-page PDF highlight populates book_span_sections across every covered page.
    let pdf_hl = library
        .book_command_service()
        .add_highlight(AddHighlightCommand::new(
            pdf_book.id.clone(),
            HighlightLocatorDto::Pdf {
                page_index: 2,
                target: PdfSelectionTargetDto {
                    rects: vec![NormalizedRectDto {
                        left: 0.1,
                        top: 0.7,
                        width: 0.8,
                        height: 0.05,
                    }],
                    extra_pages: vec![
                        PdfPageRectsDto {
                            page_index: 3,
                            rects: vec![NormalizedRectDto {
                                left: 0.1,
                                top: 0.1,
                                width: 0.8,
                                height: 0.8,
                            }],
                        },
                        PdfPageRectsDto {
                            page_index: 4,
                            rects: vec![NormalizedRectDto {
                                left: 0.1,
                                top: 0.1,
                                width: 0.5,
                                height: 0.05,
                            }],
                        },
                    ],
                },
            },
            Some(0.5),
            "Multi-page PDF excerpt".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#00ff0080".into()),
            },
        ))
        .await
        .expect("create multi-page pdf highlight");

    for page in [2_u32, 3, 4] {
        let items = library
            .book_query_service()
            .list_highlights(ListHighlightsQuery {
                book_id: pdf_book.id.clone(),
                href: None,
                page_index: Some(page),
            })
            .await
            .expect("query covered pdf page");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, pdf_hl.id);
    }
    for page in [1_u32, 5] {
        let items = library
            .book_query_service()
            .list_highlights(ListHighlightsQuery {
                book_id: pdf_book.id.clone(),
                href: None,
                page_index: Some(page),
            })
            .await
            .expect("query uncovered pdf page");
        assert!(items.is_empty());
    }
    let all_pdf_hl = library
        .book_query_service()
        .list_highlights(ListHighlightsQuery {
            book_id: pdf_book.id.clone(),
            href: None,
            page_index: None,
        })
        .await
        .expect("list all pdf highlights");
    assert_eq!(all_pdf_hl.len(), 1);

    // 5. Reopen library, verify persistence, and test permanent hard deletes.
    drop(library);
    let reopened = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library");

    let persisted_bookmarks = reopened
        .book_query_service()
        .list_bookmarks(ListBookmarksQuery {
            book_id: epub_book.id.clone(),
            href: None,
            page_index: None,
        })
        .await
        .expect("list persisted epub bookmarks");
    assert_eq!(persisted_bookmarks.len(), 2);
    assert_eq!(persisted_bookmarks[0].label.as_deref(), Some("Updated Ch1"));
    assert_eq!(persisted_bookmarks[1].id, bm2.id);

    let cleared = reopened
        .book_command_service()
        .clear_bookmark_label(ClearBookmarkLabelCommand {
            book_id: epub_book.id.clone(),
            bookmark_id: bm1.id.clone(),
        })
        .await
        .expect("clear bookmark label");
    assert_eq!(cleared.label, None);

    reopened
        .book_command_service()
        .remove_highlight(RemoveHighlightCommand {
            book_id: epub_book.id.clone(),
            highlight_id: h1.id.clone(),
        })
        .await
        .expect("remove h1");
    reopened
        .book_command_service()
        .remove_bookmark(RemoveBookmarkCommand {
            book_id: pdf_book.id.clone(),
            bookmark_id: pdf_bm.id.clone(),
        })
        .await
        .expect("hard delete pdf bookmark");

    drop(reopened);
    let reopened_again = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library second time");

    assert!(matches!(
        reopened_again
            .book_query_service()
            .get_highlight(GetHighlightQuery {
                book_id: epub_book.id.clone(),
                highlight_id: h1.id,
            })
            .await,
        Err(LibraryApplicationError::Highlight(
            HighlightApplicationError::NotFound
        ))
    ));
    assert!(matches!(
        reopened_again
            .book_query_service()
            .get_bookmark(GetBookmarkQuery {
                book_id: pdf_book.id.clone(),
                bookmark_id: pdf_bm.id,
            })
            .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::NotFound
        ))
    ));

    // Add one fresh highlight before archiving/restoring/purging to verify ON DELETE CASCADE.
    let cascade_hl = reopened_again
        .book_command_service()
        .add_highlight(AddHighlightCommand::new(
            epub_book.id.clone(),
            HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "epubcfi(/6/4[ch1]!/4/2,/1:5,/3:20)".into(),
                },
            },
            Some(0.13),
            "sentence".into(),
            HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        ))
        .await
        .expect("create cascade highlight");

    // 6. Book archiving blocks access, restore retains annotations, purge cascades.
    reopened_again
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: epub_book.id.clone(),
        })
        .await
        .expect("archive epub book");
    assert!(matches!(
        reopened_again
            .book_query_service()
            .list_bookmarks(ListBookmarksQuery {
                book_id: epub_book.id.clone(),
                href: None,
                page_index: None,
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    assert!(matches!(
        reopened_again
            .book_query_service()
            .list_highlights(ListHighlightsQuery {
                book_id: epub_book.id.clone(),
                href: None,
                page_index: None,
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));

    reopened_again
        .book_command_service()
        .restore_book(RestoreBookCommand {
            id: epub_book.id.clone(),
        })
        .await
        .expect("restore epub book");
    let restored_hl = reopened_again
        .book_query_service()
        .list_highlights(ListHighlightsQuery {
            book_id: epub_book.id.clone(),
            href: None,
            page_index: None,
        })
        .await
        .expect("highlights preserved after restore");
    assert_eq!(restored_hl.len(), 1);
    assert_eq!(restored_hl[0].id, cascade_hl.id);

    reopened_again
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: epub_book.id.clone(),
        })
        .await
        .expect("archive epub before purge");
    reopened_again
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: pdf_book.id.clone(),
        })
        .await
        .expect("archive pdf before purge");
    reopened_again
        .book_command_service()
        .purge_archived_books(PurgeArchivedBooksCommand {
            ids: vec![epub_book.id.clone(), pdf_book.id.clone()],
        })
        .await
        .expect("permanently delete books");

    assert!(matches!(
        reopened_again
            .book_query_service()
            .list_bookmarks(ListBookmarksQuery {
                book_id: epub_book.id,
                href: None,
                page_index: None,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        reopened_again
            .book_query_service()
            .list_highlights(ListHighlightsQuery {
                book_id: pdf_book.id,
                href: None,
                page_index: None,
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).expect("create target dir");
    for entry in fs::read_dir(src).expect("read src dir") {
        let entry = entry.expect("dir entry");
        let ty = entry.file_type().expect("entry type");
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).expect("copy file");
        }
    }
}

#[tokio::test]
async fn book_command_and_query_sqlite_branches_enforce_rename_rollback_restore_purge_and_list_filters()
{
    use shiro_core::application::library::book::commands::{ArchiveBooksCommand, RenameBookCommand};
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub")).unwrap();
    let library = LocalLibrary::open(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;

    let b1 = library
        .book_command_service()
        .add_book(AddBookCommand::new("Alpha".into(), epub_hash.clone()))
        .await
        .unwrap();
    let b2 = library
        .book_command_service()
        .add_book(AddBookCommand::new("Beta".into(), epub_hash.clone()))
        .await
        .unwrap();
    let b_archived = library
        .book_command_service()
        .add_book(AddBookCommand::new("OldArchive".into(), epub_hash.clone()))
        .await
        .unwrap();
    library
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: b_archived.id.clone(),
        })
        .await
        .unwrap();

    // 1. rename_book error branches + SQLite unique constraint + archived-title reuse.
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: "bad-uuid".into(),
                title: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidId))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: b1.id.clone(),
                title: String::new(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::MissingTitle
        ))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: b1.id.clone(),
                title: " Padded ".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidTitleFormat
        ))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: Uuid::now_v7().to_string(),
                title: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: b_archived.id.clone(),
                title: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: b1.id.clone(),
                title: "Alpha".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::TitleUnchanged
        ))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .rename_book(RenameBookCommand {
                id: b1.id.clone(),
                title: "Beta".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::TitleConflict
        ))
    ));
    // Renaming active book to an archived book's title succeeds (partial unique index).
    library
        .book_command_service()
        .rename_book(RenameBookCommand {
            id: b1.id.clone(),
            title: "OldArchive".into(),
        })
        .await
        .unwrap();

    // 2. list_books single-ID, multi-ID, empty, and invalid-ID filters exclude archived books.
    assert!(matches!(
        library
            .book_query_service()
            .list_books(GetBooksQuery {
                ids: vec!["not-a-uuid".into()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidId))
    ));
    let single_active = library
        .book_query_service()
        .list_books(GetBooksQuery {
            ids: vec![b1.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(single_active.len(), 1);
    assert_eq!(single_active[0].title, "OldArchive");

    let single_archived = library
        .book_query_service()
        .list_books(GetBooksQuery {
            ids: vec![b_archived.id.clone()],
        })
        .await
        .unwrap();
    assert!(single_archived.is_empty());

    let multi = library
        .book_query_service()
        .list_books(GetBooksQuery {
            ids: vec![b1.id.clone(), b2.id.clone(), b_archived.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(multi.len(), 2);

    // 3. archive_books atomic batch rollback on missing ID and on already-archived ID.
    library
        .book_command_service()
        .archive_books(ArchiveBooksCommand { ids: vec![] })
        .await
        .unwrap();

    let tag = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "BatchTag".into(),
            None,
            "#112233".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: b2.id.clone(),
            tag_id: tag.id.clone(),
            value: None,
        })
        .await
        .unwrap();

    assert!(matches!(
        library
            .book_command_service()
            .archive_books(ArchiveBooksCommand {
                ids: vec![b2.id.clone(), Uuid::now_v7().to_string()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .archive_books(ArchiveBooksCommand {
                ids: vec![b2.id.clone(), b_archived.id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    // Verify b2, its metadata, and its tag binding were rolled back and stay active.
    assert_eq!(
        library
            .book_query_service()
            .list_books(GetBooksQuery {
                ids: vec![b2.id.clone()],
            })
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(
        library
            .book_query_service()
            .get_book_metadata(GetBookMetadataQuery { id: b2.id.clone() })
            .await
            .is_ok()
    );
    assert_eq!(
        library
            .tag_query_service()
            .get_book_tags(GetBookTagsQuery {
                book_id: b2.id.clone(),
            })
            .await
            .unwrap()
            .len(),
        1
    );

    // 4. restore_book auto-generates "Title (1)" when active "Title" exists, ignoring archived "Title (1)".
    let archived_suffix_one = library
        .book_command_service()
        .add_book(AddBookCommand::new("OldArchive (1)".into(), epub_hash.clone()))
        .await
        .unwrap();
    library
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: archived_suffix_one.id.clone(),
        })
        .await
        .unwrap();

    let second_dup = library
        .book_command_service()
        .add_book(AddBookCommand::new("TempName".into(), epub_hash))
        .await
        .unwrap();
    library
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: b1.id.clone(),
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .rename_book(RenameBookCommand {
            id: second_dup.id.clone(),
            title: "OldArchive".into(),
        })
        .await
        .unwrap();

    // Now active has "OldArchive", archived has b_archived ("OldArchive"), b1 ("OldArchive"), and archived_suffix_one ("OldArchive (1)").
    // Restoring b_archived ignores archived "OldArchive (1)" and claims "OldArchive (1)".
    library
        .book_command_service()
        .restore_book(RestoreBookCommand {
            id: b_archived.id.clone(),
        })
        .await
        .unwrap();
    let restored_first = library
        .book_query_service()
        .list_books(GetBooksQuery {
            ids: vec![b_archived.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(restored_first[0].title, "OldArchive (1)");

    // Restoring b1 now sees both "OldArchive" and "OldArchive (1)" active, so it claims "OldArchive (2)".
    library
        .book_command_service()
        .restore_book(RestoreBookCommand { id: b1.id.clone() })
        .await
        .unwrap();
    let restored_second = library
        .book_query_service()
        .list_books(GetBooksQuery {
            ids: vec![b1.id.clone()],
        })
        .await
        .unwrap();
    assert_eq!(restored_second[0].title, "OldArchive (2)");

    // 5. purge_archived_books rejects active books and rolls back on partial missing IDs.
    library
        .book_command_service()
        .purge_archived_books(PurgeArchivedBooksCommand { ids: vec![] })
        .await
        .unwrap();

    assert!(matches!(
        library
            .book_command_service()
            .purge_archived_books(PurgeArchivedBooksCommand {
                ids: vec![archived_suffix_one.id.clone(), b2.id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .purge_archived_books(PurgeArchivedBooksCommand {
                ids: vec![archived_suffix_one.id.clone(), Uuid::now_v7().to_string()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    // Verify archived_suffix_one is still in recycle bin after both failed purges.
    let recycle = library
        .book_query_service()
        .list_archived_books()
        .await
        .unwrap();
    assert!(
        recycle
            .iter()
            .any(|item| item.book.id == archived_suffix_one.id)
    );
}

#[tokio::test]
async fn tag_command_service_and_sqlite_error_mappings_enforce_move_unbind_rebind_undefine_and_constraints()
{
    use shiro_core::{
        application::library::{
            ports::{BookRepository, BookRepositoryError, BookTransaction},
            tag::{
                commands::{MoveTagCommand, RecolorTagCommand, RenameTagCommand, UnbindBookTagCommand},
                errors::TagApplicationError,
            },
        },
        domain::library::{
            book::{
                entity::Bookmark,
                locator::{BookmarkLocator, EpubResourcePath},
                value_objects::{BookId, BookmarkId},
            },
            span::{
                entity::BookSpan,
                value_objects::{BookSpanId, HighlightAppearance, HighlightStyle, SpanQuote},
            },
            tag::errors::TagDomainError,
        },
        infrastructure::{db::pool::connect_library, repositories::book_repository::SqliteBookRepository},
    };
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub")).unwrap();
    let library = LocalLibrary::open(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;

    let active_book = library
        .book_command_service()
        .add_book(AddBookCommand::new("TagTarget".into(), epub_hash.clone()))
        .await
        .unwrap();
    let archived_book = library
        .book_command_service()
        .add_book(AddBookCommand::new("ArchivedTagTarget".into(), epub_hash))
        .await
        .unwrap();

    // 1. define_tag SQLite constraint mappings: ParentNotFound (FK) & SiblingNameConflict (Unique).
    assert!(matches!(
        library
            .tag_command_service()
            .define_tag(DefineTagCommand::new(
                "Orphan".into(),
                Some(Uuid::now_v7().to_string()),
                "#112233".into(),
                false,
                None,
            ))
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::ParentNotFound
        ))
    ));

    let root_a = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "RootA".into(),
            None,
            "#112233".into(),
            true,
            Some("^[0-9]+$".into()),
        ))
        .await
        .unwrap();
    let root_b = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "RootB".into(),
            None,
            "#445566".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    assert!(matches!(
        library
            .tag_command_service()
            .define_tag(DefineTagCommand::new(
                "RootA".into(),
                None,
                "#112233".into(),
                false,
                None,
            ))
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    let child_a1 = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "SharedName".into(),
            Some(root_a.id.clone()),
            "#778899".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    let grandchild = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "Leaf".into(),
            Some(child_a1.id.clone()),
            "#99AABB".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    let _child_b_conflict = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "SharedName".into(),
            Some(root_b.id.clone()),
            "#AABBCC".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    assert!(matches!(
        library
            .tag_command_service()
            .define_tag(DefineTagCommand::new(
                "SharedName".into(),
                Some(root_a.id.clone()),
                "#778899".into(),
                false,
                None,
            ))
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    // 2. rename_tag & recolor_tag error branches + SQLite unique conflict.
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: "bad-id".into(),
                name: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidId
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: root_a.id.clone(),
                name: String::new(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::MissingName
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: root_a.id.clone(),
                name: "bad space".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidNameFormat
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: Uuid::now_v7().to_string(),
                name: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::NotFound
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: root_a.id.clone(),
                name: "RootA".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::NameUnchanged
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .rename_tag(RenameTagCommand {
                id: root_a.id.clone(),
                name: "RootB".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    assert!(matches!(
        library
            .tag_command_service()
            .recolor_tag(RecolorTagCommand {
                id: "bad-id".into(),
                color: "#112233".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidId
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .recolor_tag(RecolorTagCommand {
                id: root_a.id.clone(),
                color: "invalid".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidColor
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .recolor_tag(RecolorTagCommand {
                id: Uuid::now_v7().to_string(),
                color: "#654321".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::NotFound
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .recolor_tag(RecolorTagCommand {
                id: root_a.id.clone(),
                color: "#112233".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::ColorUnchanged
        )))
    ));
    library
        .tag_command_service()
        .recolor_tag(RecolorTagCommand {
            id: root_a.id.clone(),
            color: "#654321".into(),
        })
        .await
        .unwrap();

    // 3. move_tag success & all error branches.
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: "bad-id".into(),
                parent_id: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidId
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: child_a1.id.clone(),
                parent_id: Some("bad-parent".into()),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidId
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: Uuid::now_v7().to_string(),
                parent_id: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::NotFound
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: child_a1.id.clone(),
                parent_id: Some(Uuid::now_v7().to_string()),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::ParentNotFound
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: root_a.id.clone(),
                parent_id: Some(grandchild.id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidMove
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: child_a1.id.clone(),
                parent_id: Some(root_a.id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidMove
        )))
    ));
    // Moving child_a1 ("SharedName") under root_b conflicts with existing "SharedName" under root_b.
    assert!(matches!(
        library
            .tag_command_service()
            .move_tag(MoveTagCommand {
                id: child_a1.id.clone(),
                parent_id: Some(root_b.id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));
    // Moving grandchild ("Leaf") under root_b, then to root (None), then back under child_a1 succeeds.
    library
        .tag_command_service()
        .move_tag(MoveTagCommand {
            id: grandchild.id.clone(),
            parent_id: Some(root_b.id.clone()),
        })
        .await
        .unwrap();
    library
        .tag_command_service()
        .move_tag(MoveTagCommand {
            id: grandchild.id.clone(),
            parent_id: None,
        })
        .await
        .unwrap();
    let tree = library.tag_query_service().get_tree().await.unwrap();
    assert!(tree.iter().any(|n| n.tag.id == grandchild.id));
    library
        .tag_command_service()
        .move_tag(MoveTagCommand {
            id: grandchild.id.clone(),
            parent_id: Some(child_a1.id.clone()),
        })
        .await
        .unwrap();

    // 4. bind_book_tag rebind & unbind_book_tag (including SqliteTagTransaction::delete_binding).
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: active_book.id.clone(),
            tag_id: root_a.id.clone(),
            value: Some("100".into()),
        })
        .await
        .unwrap();
    // Duplicate bind updates value via BookTag::rebind.
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: active_book.id.clone(),
            tag_id: root_a.id.clone(),
            value: Some("250".into()),
        })
        .await
        .unwrap();
    // Idempotent duplicate bind with identical value hits empty-change path cleanly.
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: active_book.id.clone(),
            tag_id: root_a.id.clone(),
            value: Some("250".into()),
        })
        .await
        .unwrap();
    let tags = library
        .tag_query_service()
        .get_book_tags(GetBookTagsQuery {
            book_id: active_book.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].value.as_deref(), Some("250"));

    // Unbind deletes the row via SqliteTagTransaction::delete_binding; repeat unbind is idempotent.
    library
        .tag_command_service()
        .unbind_book_tag(UnbindBookTagCommand {
            book_id: active_book.id.clone(),
            tag_id: root_a.id.clone(),
        })
        .await
        .unwrap();
    assert!(
        library
            .tag_query_service()
            .get_book_tags(GetBookTagsQuery {
                book_id: active_book.id.clone(),
            })
            .await
            .unwrap()
            .is_empty()
    );
    library
        .tag_command_service()
        .unbind_book_tag(UnbindBookTagCommand {
            book_id: active_book.id.clone(),
            tag_id: root_a.id.clone(),
        })
        .await
        .unwrap();

    // Unbind error branches: missing tag, missing book, archived book (with and without binding), invalid IDs.
    assert!(matches!(
        library
            .tag_command_service()
            .unbind_book_tag(UnbindBookTagCommand {
                book_id: active_book.id.clone(),
                tag_id: Uuid::now_v7().to_string(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::NotFound
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .unbind_book_tag(UnbindBookTagCommand {
                book_id: Uuid::now_v7().to_string(),
                tag_id: root_a.id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    library
        .tag_command_service()
        .bind_book_tag(BindBookTagCommand {
            book_id: archived_book.id.clone(),
            tag_id: root_b.id.clone(),
            value: None,
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .archive_book(ArchiveBookCommand {
            id: archived_book.id.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        library
            .tag_command_service()
            .unbind_book_tag(UnbindBookTagCommand {
                book_id: archived_book.id.clone(),
                tag_id: root_b.id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .unbind_book_tag(UnbindBookTagCommand {
                book_id: archived_book.id.clone(),
                tag_id: root_a.id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));

    // 5. UndefineTagCommand Promote (SiblingNameConflict + success) & Cascade.
    let _root_leaf_conflict = library
        .tag_command_service()
        .define_tag(DefineTagCommand::new(
            "SharedName".into(),
            None,
            "#123456".into(),
            false,
            None,
        ))
        .await
        .unwrap();
    // Promoting root_a would move child_a1 ("SharedName") to root, colliding with _root_leaf_conflict.
    assert!(matches!(
        library
            .tag_command_service()
            .undefine_tag(UndefineTagCommand {
                id: root_a.id.clone(),
                strategy: TagUndefineStrategy::Promote,
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    // Promoting child_a1 moves grandchild ("Leaf") directly under root_a.
    library
        .tag_command_service()
        .undefine_tag(UndefineTagCommand {
            id: child_a1.id.clone(),
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .unwrap();
    let after_promote = library.tag_query_service().get_tree().await.unwrap();
    let root_a_node = after_promote
        .iter()
        .find(|n| n.tag.id == root_a.id)
        .unwrap();
    assert_eq!(root_a_node.children.len(), 1);
    assert_eq!(root_a_node.children[0].tag.id, grandchild.id);

    // Cascade undefine on root_a deletes root_a and promoted grandchild.
    library
        .tag_command_service()
        .undefine_tag(UndefineTagCommand {
            id: root_a.id.clone(),
            strategy: TagUndefineStrategy::Cascade,
        })
        .await
        .unwrap();
    let after_cascade = library.tag_query_service().get_tree().await.unwrap();
    assert!(!after_cascade.iter().any(|n| n.tag.id == root_a.id));

    // 6. SqliteBookRepository FK constraint mappings for bookmarks and spans.
    let direct_db_path = dir.path().join("direct_repo_fk.db");
    let direct_db = connect_library(&direct_db_path).await.unwrap();
    let mut direct_repo = SqliteBookRepository::new(direct_db);
    let missing_book_id = BookId::from_uuid(Uuid::now_v7());

    let orphan_bm = Bookmark::new(
        BookmarkId::from_uuid(Uuid::now_v7()),
        missing_book_id.clone(),
        BookmarkLocator::epub(
            Some(0),
            EpubResourcePath::parse("OEBPS/ch1.xhtml").unwrap(),
            shiro_core::domain::library::book::locator::EpubPointTarget::UnitOffset(
                shiro_core::domain::library::book::locator::ReadingUnitOffset::ZERO,
            ),
        )
        .unwrap(),
        None,
        None,
    )
    .unwrap();
    let mut tx = direct_repo.begin_transaction().await.unwrap();
    assert!(matches!(
        tx.create_bookmark(orphan_bm).await,
        Err(BookRepositoryError::NotFound)
    ));
    drop(tx);

    let orphan_span = BookSpan::new_highlight(
        BookSpanId::from_uuid(Uuid::now_v7()),
        missing_book_id,
        shiro_core::domain::library::book::locator::HighlightLocator::epub(
            Some(0),
            EpubResourcePath::parse("OEBPS/ch1.xhtml").unwrap(),
            shiro_core::domain::library::book::locator::EpubRangeCfi::parse(
                "epubcfi(/6/4[ch1]!/4/2,/1:0,/1:4)",
            )
            .unwrap(),
        )
        .unwrap(),
        None,
        SpanQuote::parse("orphan").unwrap(),
        HighlightAppearance::from_parts(HighlightStyle::Strikethrough, None).unwrap(),
    )
    .unwrap();
    let mut tx2 = direct_repo.begin_transaction().await.unwrap();
    assert!(matches!(
        tx2.create_span(orphan_span).await,
        Err(BookRepositoryError::NotFound)
    ));
}
