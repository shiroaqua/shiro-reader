use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
};

use futures_util::TryStreamExt;
use shiro_core::{
    application::library::{
        book::{
            commands::BookCommand,
            dto::{
                ArchivedItemDto, BookFileDescriptor, BookSyncState, BookmarkLocatorDto,
                EpubPointTargetDto, EpubRangeTargetDto, HighlightAppearanceDto,
                HighlightLocatorDto, HighlightStyleDto, NormalizedRectDto, PdfDestDto,
                PdfPageRectsDto, PdfSelectionTargetDto,
            },
            errors::{BookApplicationError, BookmarkApplicationError},
            file::{errors::BookFileApplicationError, service::BookFileService},
            queries::{
                GetBookCoverQuery, GetBookFileDescriptorQuery, GetBookNavigationQuery,
                OpenBookFileRangeQuery,
            },
        },
        context::LibraryContext,
        errors::LibraryApplicationError,
        group::{commands::GroupCommand, errors::GroupApplicationError},
        ports::{BookFileMetadata, InvalidationSink, LibraryInvalidation},
        tag::{commands::TagCommand, dto::BookTagIndexEntryDto},
    },
    domain::library::{
        book::value_objects::{BookId, BookType},
        group::errors::GroupDomainError,
        tag::value_objects::TagUndefineStrategy,
    },
    infrastructure::library_runtime::LocalLibrary,
};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

async fn add_book_returning_id(
    library: &LocalLibrary,
    title: impl Into<String>,
    file_hash: impl Into<String>,
) -> String {
    let id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::Add {
            id: id.clone(),
            title: title.into(),
            file_hash: file_hash.into(),
            group_id: None,
        })
        .await
        .expect("create book");
    id
}

async fn define_tag_returning_id(
    library: &LocalLibrary,
    name: impl Into<String>,
    parent_id: Option<String>,
    color: impl Into<String>,
    allows_value: bool,
    value_regex: Option<String>,
) -> String {
    let id = Uuid::now_v7().to_string();
    library
        .tag_command_service()
        .execute(TagCommand::Define {
            id: id.clone(),
            name: name.into(),
            parent_id,
            color: color.into(),
            allows_value,
            value_regex,
        })
        .await
        .expect("define tag");
    id
}

fn empty_book_metadata_edit(id: impl Into<String>) -> BookCommand {
    BookCommand::EditMetadata {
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
        .project_tag_tree()
        .await
        .expect("project tag tree");
    assert!(initial_tags.is_empty());

    // Upload PDF and EPUB directly via LocalLibrary context.
    let pdf_hash = upload_bytes(&library, &pdf_bytes).await;
    let epub_hash = upload_bytes(&library, &epub_bytes).await;

    let pdf_book_id = add_book_returning_id(&library, "Smoke Pattern PDF", pdf_hash.clone()).await;
    let epub_book_id = add_book_returning_id(&library, "Smoke Cover EPUB", epub_hash.clone()).await;

    let bookshelf = library
        .book_query_service()
        .project_bookshelf()
        .await
        .expect("project bookshelf");
    let pdf_book = bookshelf
        .iter()
        .find(|b| b.id == pdf_book_id)
        .expect("pdf book in bookshelf");
    assert_eq!(pdf_book.book_type, "PDF");
    assert_eq!(pdf_book.file_size, pdf_bytes.len() as u64);
    assert_eq!(pdf_book.sync_state, BookSyncState::LocalOnly);
    assert!(pdf_book.has_local_file);

    let epub_book = bookshelf
        .iter()
        .find(|b| b.id == epub_book_id)
        .expect("epub book in bookshelf");
    assert_eq!(epub_book.book_type, "EPUB");
    assert_eq!(epub_book.file_size, epub_bytes.len() as u64);
    assert_eq!(epub_book.sync_state, BookSyncState::LocalOnly);
    assert!(epub_book.has_local_file);

    // Verify EPUB cover is the real embedded 128x192 PNG cover.
    let (epub_cover, epub_mime) = read_cover_bytes(&library, &epub_book_id).await;
    assert_eq!(epub_mime, "image/png");
    let epub_img = image::load_from_memory(&epub_cover)
        .expect("decode epub cover")
        .to_rgba8();
    assert_eq!(epub_img.dimensions(), (128, 192));

    // Without PDFium configured, PDF cover deterministically falls back to a 1000x1600 blank PNG.
    let (pdf_cover, pdf_mime) = read_cover_bytes(&library, &pdf_book_id).await;
    assert_eq!(pdf_mime, "image/png");
    let pdf_img = image::load_from_memory(&pdf_cover)
        .expect("decode pdf cover")
        .to_rgba8();
    assert_eq!(pdf_img.dimensions(), (1000, 1600));
    assert!(pdf_img.pixels().all(|px| px.0 == [255, 255, 255, 255]));

    // Create custom tag and bind it to the PDF book.
    let custom_tag_id = define_tag_returning_id(
        &library,
        "Science",
        None,
        "#336699",
        true,
        Some(r"[A-Za-z]+".into()),
    )
    .await;
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: pdf_book_id.clone(),
            tag_id: custom_tag_id.clone(),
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
        .project_bookshelf()
        .await
        .expect("project bookshelf after restart");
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
        .project_tag_tree()
        .await
        .expect("tag tree after restart");
    assert_eq!(tags_after.len(), 1);
    assert_eq!(tags_after[0].tag.name, "Science");

    let tag_index = reopened
        .tag_query_service()
        .project_bookshelf_tag_index()
        .await
        .expect("bookshelf tag index after restart");
    assert_eq!(
        tag_index,
        vec![BookTagIndexEntryDto {
            book_id: pdf_book_id.clone(),
            tags: vec![shiro_core::application::library::tag::dto::BookTagOutput {
                tag_id: custom_tag_id,
                value: Some("Physics".into()),
            }],
        }]
    );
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
    let book_id = add_book_returning_id(&library, "WAL Checkpoint Book", hash).await;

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
        .project_bookshelf()
        .await
        .expect("project bookshelf in copied library");
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].id, book_id);
    assert_eq!(books[0].title, "WAL Checkpoint Book");
}

#[tokio::test]
async fn undefine_tag_promote_allows_child_with_same_name_as_deleted_parent() {
    let dir = tempfile::tempdir().unwrap();
    let library = LocalLibrary::open(dir.path(), None)
        .await
        .expect("open local library");

    // Case 1: Root tag "Same" -> child tag "Same" promoted to root.
    let root_id = define_tag_returning_id(&library, "Same", None, "#112233", false, None).await;
    let child_id =
        define_tag_returning_id(&library, "Same", Some(root_id.clone()), "#445566", false, None)
            .await;

    library
        .tag_command_service()
        .execute(TagCommand::Undefine {
            id: root_id.clone(),
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .expect("promoting same-named child to root must succeed");

    let tree = library
        .tag_query_service()
        .project_tag_tree()
        .await
        .expect("list tag tree");
    assert!(tree.iter().all(|node| node.tag.id != root_id));
    let promoted_root = tree
        .iter()
        .find(|node| node.tag.id == child_id)
        .expect("promoted child should be a root tag");
    assert_eq!(promoted_root.tag.name, "Same");
    assert_eq!(promoted_root.tag.parent_id, None);
    assert_eq!(promoted_root.tag.color, "#445566");

    // Case 2: Nested Grandparent -> Parent("Nested") -> Child("Nested") promoted under Grandparent.
    let parent_id = define_tag_returning_id(
        &library,
        "Nested",
        Some(child_id.clone()),
        "#223344",
        false,
        None,
    )
    .await;
    let grandchild_id = define_tag_returning_id(
        &library,
        "Nested",
        Some(parent_id.clone()),
        "#778899",
        false,
        None,
    )
    .await;

    library
        .tag_command_service()
        .execute(TagCommand::Undefine {
            id: parent_id,
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .expect("promoting same-named grandchild under grandparent must succeed");

    let tree = library
        .tag_query_service()
        .project_tag_tree()
        .await
        .expect("list tag tree after nested promote");
    let grandparent = tree
        .iter()
        .find(|node| node.tag.id == child_id)
        .expect("grandparent tag should still exist");
    assert_eq!(grandparent.children.len(), 1);
    assert_eq!(grandparent.children[0].tag.id, grandchild_id);
    assert_eq!(grandparent.children[0].tag.name, "Nested");
    assert_eq!(
        grandparent.children[0].tag.parent_id.as_deref(),
        Some(child_id.as_str())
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
    let created_id = add_book_returning_id(&library, "Sample Metadata Book", hash).await;
    let created_book_id = BookId::parse(&created_id).unwrap();
    let created = library
        .book_query_service()
        .project_bookshelf()
        .await
        .unwrap()
        .into_iter()
        .find(|b| b.id == created_id)
        .expect("created book in bookshelf");

    let initial_detail = library
        .book_query_service()
        .project_book_detail(created_book_id.clone())
        .await
        .expect("project initial detail")
        .expect("active book detail");
    let initial_meta = initial_detail.metadata;
    assert_eq!(initial_meta.book_id, created.id);
    assert_eq!(initial_meta.book_type, "EPUB");
    assert_eq!(initial_meta.file_size, epub_bytes.len() as u64);
    assert_eq!(initial_meta.page_count, None);
    assert_eq!(initial_meta.created_at, created.created_at);
    let initial_updated_at: jiff::Timestamp = initial_meta.updated_at.parse().unwrap();
    let created_updated_at: jiff::Timestamp = created.updated_at.parse().unwrap();
    assert!(initial_updated_at >= created_updated_at);

    // One edit command persists all seven metadata fields.
    library
        .book_command_service()
        .execute(BookCommand::EditMetadata {
            id: created.id.clone(),
            subtitle: "Second Edition".into(),
            authors: vec!["Ada Lovelace".into(), "Grace Hopper".into()],
            publisher: "Shiro Press".into(),
            published_date: "2025-08".into(),
            language: "zh-hans-cn".into(),
            description: "First paragraph.\nSecond paragraph.".into(),
            identifier: "CN 11-0106".into(),
        })
        .await
        .expect("update metadata");

    // Restart library and verify persisted values & canonicalization.
    drop(library);
    let reopened = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library");

    let persisted = reopened
        .book_query_service()
        .project_book_detail(created_book_id.clone())
        .await
        .expect("project persisted detail")
        .expect("active book detail")
        .metadata;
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
        .execute(empty_book_metadata_edit(created.id.clone()))
        .await
        .expect("clear metadata");
    let after_clear = reopened
        .book_query_service()
        .project_book_detail(created_book_id.clone())
        .await
        .expect("project detail after clear")
        .expect("active book detail")
        .metadata;
    assert_eq!(after_clear.subtitle, None);
    assert!(after_clear.authors.is_empty());
    assert_eq!(after_clear.publisher, None);
    assert_eq!(after_clear.published_date, None);
    assert_eq!(after_clear.language, None);
    assert_eq!(after_clear.description, None);
    assert_eq!(after_clear.identifier, None);
    reopened
        .book_command_service()
        .execute(empty_book_metadata_edit(created.id.clone()))
        .await
        .expect("unchanged full edit is accepted");

    // Archiving yields None on project_book_detail and blocks metadata edits; restoring preserves cleared metadata.
    reopened
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![created.id.clone()],
        })
        .await
        .expect("archive book");
    assert_eq!(
        reopened
            .book_query_service()
            .project_book_detail(created_book_id.clone())
            .await
            .unwrap(),
        None
    );
    assert!(matches!(
        reopened
            .book_command_service()
            .execute(empty_book_metadata_edit(created.id.clone()))
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));

    reopened
        .book_command_service()
        .execute(BookCommand::Restore {
            id: created.id.clone(),
        })
        .await
        .expect("restore book");
    let after_restore = reopened
        .book_query_service()
        .project_book_detail(created_book_id.clone())
        .await
        .expect("metadata preserved after restore")
        .expect("active book detail")
        .metadata;
    assert_eq!(after_restore.identifier, None);

    reopened
        .book_command_service()
        .execute(BookCommand::EditMetadata {
            id: created.id.clone(),
            subtitle: after_restore.subtitle.unwrap_or_default(),
            authors: after_restore.authors,
            publisher: after_restore.publisher.unwrap_or_default(),
            published_date: after_restore.published_date.unwrap_or_default(),
            language: "en".into(),
            description: after_restore.description.unwrap_or_default(),
            identifier: after_restore.identifier.unwrap_or_default(),
        })
        .await
        .expect("metadata edit succeeds again after restore");

    // Purging cascades removal of book_metadata row.
    reopened
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![created.id.clone()],
        })
        .await
        .expect("archive before purge");
    reopened
        .book_command_service()
        .execute(BookCommand::PurgeArchived {
            ids: vec![created.id.clone()],
        })
        .await
        .expect("permanently delete book");

    assert_eq!(
        reopened
            .book_query_service()
            .project_book_detail(created_book_id)
            .await
            .unwrap(),
        None
    );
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

    let epub_book_id = add_book_returning_id(&library, "Bookmarks EPUB", epub_hash).await;
    let pdf_book_id = add_book_returning_id(&library, "Bookmarks PDF", pdf_hash).await;
    let epub_bid = BookId::parse(&epub_book_id).unwrap();
    let pdf_bid = BookId::parse(&pdf_book_id).unwrap();

    // 1. EPUB bookmarks normalize href, reject duplicates, support label updates & region projection.
    let bm1_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddBookmark {
            id: bm1_id.clone(),
            book_id: epub_book_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(0),
                href: "./OEBPS/ch1.xhtml".into(),
                target: EpubPointTargetDto::Cfi {
                    cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
                },
            },
            progression: Some(0.15),
            label: Some("Ch1 start".into()),
        })
        .await
        .expect("create epub bookmark 1");
    let epub_bookmarks = library
        .book_query_service()
        .project_book_bookmarks(epub_bid.clone())
        .await
        .unwrap();
    assert!(matches!(
        &epub_bookmarks[0].locator,
        BookmarkLocatorDto::Epub { href, .. } if href == "OEBPS/ch1.xhtml"
    ));

    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::AddBookmark {
                id: Uuid::now_v7().to_string(),
                book_id: epub_book_id.clone(),
                locator: BookmarkLocatorDto::Epub {
                    spine_index: Some(0),
                    href: "/OEBPS/ch1.xhtml".into(),
                    target: EpubPointTargetDto::Cfi {
                        cfi: "epubcfi(/6/4[ch1]!/4/2/1:4)".into(),
                    },
                },
                progression: None,
                label: None,
            })
            .await,
        Err(LibraryApplicationError::Bookmark(
            BookmarkApplicationError::AlreadyExists
        ))
    ));

    let bm2_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddBookmark {
            id: bm2_id.clone(),
            book_id: epub_book_id.clone(),
            locator: BookmarkLocatorDto::Epub {
                spine_index: Some(1),
                href: "OEBPS/ch2.xhtml".into(),
                target: EpubPointTargetDto::UnitOffset { offset: 0.5 },
            },
            progression: Some(0.65),
            label: None,
        })
        .await
        .expect("create epub bookmark 2");

    library
        .book_command_service()
        .execute(BookCommand::ChangeBookmarkLabel {
            book_id: epub_book_id.clone(),
            bookmark_id: bm1_id.clone(),
            label: "Updated Ch1".into(),
        })
        .await
        .expect("update bookmark label");

    let all_epub_bookmarks = library
        .book_query_service()
        .project_book_bookmarks(epub_bid.clone())
        .await
        .expect("project epub bookmarks");
    assert_eq!(all_epub_bookmarks.len(), 2);
    assert_eq!(all_epub_bookmarks[0].id, bm1_id);
    assert_eq!(all_epub_bookmarks[0].label.as_deref(), Some("Updated Ch1"));

    // 2. PDF bookmarks canonicalize -0.0 and detect duplicates via SQLite unique index.
    let pdf_bm_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddBookmark {
            id: pdf_bm_id.clone(),
            book_id: pdf_book_id.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 3,
                target: PdfDestDto::Xyz {
                    left: Some(-0.0),
                    top: Some(120.0),
                    zoom: Some(1.5),
                    normalized_top: Some(0.4),
                },
            },
            progression: Some(0.3),
            label: Some("PDF Page 4".into()),
        })
        .await
        .expect("create pdf bookmark");
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::AddBookmark {
                id: Uuid::now_v7().to_string(),
                book_id: pdf_book_id.clone(),
                locator: BookmarkLocatorDto::Pdf {
                    page_index: 3,
                    target: PdfDestDto::Xyz {
                        left: Some(0.0),
                        top: Some(120.0),
                        zoom: Some(1.5),
                        normalized_top: Some(0.4),
                    },
                },
                progression: None,
                label: None,
            })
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
    let h1_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: h1_id.clone(),
            book_id: epub_book_id.clone(),
            locator: shared_locator.clone(),
            progression: Some(0.12),
            quote: "Highlighted sentence".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#ffeb3b".into()),
            },
        })
        .await
        .expect("create highlight h1");

    let dup_err = library
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: Uuid::now_v7().to_string(),
            book_id: epub_book_id.clone(),
            locator: shared_locator,
            progression: Some(0.12),
            quote: "Highlighted sentence".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        })
        .await
        .unwrap_err();
    assert!(matches!(
        dup_err,
        shiro_core::application::library::errors::LibraryApplicationError::Highlight(
            shiro_core::application::library::book::errors::HighlightApplicationError::AlreadyExists
        )
    ));

    let ch1_highlights = library
        .book_query_service()
        .project_book_highlights(epub_bid.clone())
        .await
        .expect("project epub highlights");
    assert_eq!(ch1_highlights.len(), 1);
    assert_eq!(ch1_highlights[0].id, h1_id);
    assert_eq!(ch1_highlights[0].appearance.color.as_deref(), Some("#FFEB3BFF"));

    // 4. Multi-page PDF highlight persists cleanly.
    let pdf_hl_id = Uuid::now_v7().to_string();
    library
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: pdf_hl_id.clone(),
            book_id: pdf_book_id.clone(),
            locator: HighlightLocatorDto::Pdf {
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
            progression: Some(0.5),
            quote: "Multi-page PDF excerpt".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#00ff0080".into()),
            },
        })
        .await
        .expect("create multi-page pdf highlight");

    let all_pdf_hl = library
        .book_query_service()
        .project_book_highlights(pdf_bid.clone())
        .await
        .expect("project all pdf highlights");
    assert_eq!(all_pdf_hl.len(), 1);
    assert_eq!(all_pdf_hl[0].id, pdf_hl_id);

    // 5. Reopen library, verify persistence, and test permanent hard deletes.
    drop(library);
    let reopened = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library");

    let persisted_bookmarks = reopened
        .book_query_service()
        .project_book_bookmarks(epub_bid.clone())
        .await
        .expect("project persisted epub bookmarks");
    assert_eq!(persisted_bookmarks.len(), 2);
    assert_eq!(persisted_bookmarks[0].label.as_deref(), Some("Updated Ch1"));
    assert_eq!(persisted_bookmarks[1].id, bm2_id);

    reopened
        .book_command_service()
        .execute(BookCommand::ClearBookmarkLabel {
            book_id: epub_book_id.clone(),
            bookmark_id: bm1_id.clone(),
        })
        .await
        .expect("clear bookmark label");
    let after_clear_bm = reopened
        .book_query_service()
        .project_book_bookmarks(epub_bid.clone())
        .await
        .unwrap();
    assert_eq!(after_clear_bm[0].label, None);

    reopened
        .book_command_service()
        .execute(BookCommand::RemoveHighlight {
            book_id: epub_book_id.clone(),
            highlight_id: h1_id.clone(),
        })
        .await
        .expect("remove h1");
    reopened
        .book_command_service()
        .execute(BookCommand::RemoveBookmark {
            book_id: pdf_book_id.clone(),
            bookmark_id: pdf_bm_id.clone(),
        })
        .await
        .expect("hard delete pdf bookmark");

    drop(reopened);
    let reopened_again = LocalLibrary::open(dir.path(), None)
        .await
        .expect("reopen local library second time");

    assert!(
        reopened_again
            .book_query_service()
            .project_book_highlights(epub_bid.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened_again
            .book_query_service()
            .project_book_bookmarks(pdf_bid.clone())
            .await
            .unwrap()
            .is_empty()
    );

    // Add one fresh highlight before archiving/restoring/purging to verify ON DELETE CASCADE.
    let cascade_hl_id = Uuid::now_v7().to_string();
    reopened_again
        .book_command_service()
        .execute(BookCommand::AddHighlight {
            id: cascade_hl_id.clone(),
            book_id: epub_book_id.clone(),
            locator: HighlightLocatorDto::Epub {
                spine_index: Some(0),
                href: "OEBPS/ch1.xhtml".into(),
                target: EpubRangeTargetDto {
                    cfi: "epubcfi(/6/4[ch1]!/4/2,/1:5,/3:20)".into(),
                },
            },
            progression: Some(0.13),
            quote: "sentence".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        })
        .await
        .expect("create cascade highlight");

    // 6. Book archiving returns empty projections, restore retains annotations, purge cascades.
    reopened_again
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![epub_book_id.clone()],
        })
        .await
        .expect("archive epub book");
    assert!(
        reopened_again
            .book_query_service()
            .project_book_bookmarks(epub_bid.clone())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened_again
            .book_query_service()
            .project_book_highlights(epub_bid.clone())
            .await
            .unwrap()
            .is_empty()
    );

    reopened_again
        .book_command_service()
        .execute(BookCommand::Restore {
            id: epub_book_id.clone(),
        })
        .await
        .expect("restore epub book");
    let restored_hl = reopened_again
        .book_query_service()
        .project_book_highlights(epub_bid.clone())
        .await
        .expect("highlights preserved after restore");
    assert_eq!(restored_hl.len(), 1);
    assert_eq!(restored_hl[0].id, cascade_hl_id);

    reopened_again
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![epub_book_id.clone()],
        })
        .await
        .expect("archive epub before purge");
    reopened_again
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![pdf_book_id.clone()],
        })
        .await
        .expect("archive pdf before purge");
    reopened_again
        .book_command_service()
        .execute(BookCommand::PurgeArchived {
            ids: vec![epub_book_id, pdf_book_id],
        })
        .await
        .expect("permanently delete books");

    assert!(
        reopened_again
            .book_query_service()
            .project_book_bookmarks(epub_bid)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        reopened_again
            .book_query_service()
            .project_book_highlights(pdf_bid)
            .await
            .unwrap()
            .is_empty()
    );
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
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub")).unwrap();
    let library = LocalLibrary::open(dir.path(), None).await.unwrap();
    let epub_hash = upload_bytes(&library, &epub_bytes).await;

    let b1_id = add_book_returning_id(&library, "Alpha", epub_hash.clone()).await;
    let b2_id = add_book_returning_id(&library, "Beta", epub_hash.clone()).await;
    let b_archived_id = add_book_returning_id(&library, "OldArchive", epub_hash.clone()).await;
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![b_archived_id.clone()],
        })
        .await
        .unwrap();

    // 1. rename_book error branches + SQLite unique constraint + archived-title reuse.
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::Rename {
                id: "bad-uuid".into(),
                title: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::InvalidId))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::Rename {
                id: b1_id.clone(),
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
            .execute(BookCommand::Rename {
                id: b1_id.clone(),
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
            .execute(BookCommand::Rename {
                id: Uuid::now_v7().to_string(),
                title: "Valid".into(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::Rename {
                id: b_archived_id.clone(),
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
            .execute(BookCommand::Rename {
                id: b1_id.clone(),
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
            .execute(BookCommand::Rename {
                id: b1_id.clone(),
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
        .execute(BookCommand::Rename {
            id: b1_id.clone(),
            title: "OldArchive".into(),
        })
        .await
        .unwrap();

    // 2. project_bookshelf excludes archived books and reflects renamed title.
    let active_books = library.book_query_service().project_bookshelf().await.unwrap();
    assert_eq!(active_books.len(), 2);
    assert!(
        active_books
            .iter()
            .any(|b| b.id == b1_id && b.title == "OldArchive")
    );
    assert!(!active_books.iter().any(|b| b.id == b_archived_id));

    // 3. archive_books atomic batch rollback on missing ID and on already-archived ID.
    library
        .book_command_service()
        .execute(BookCommand::Archive { ids: vec![] })
        .await
        .unwrap();

    let tag_id = define_tag_returning_id(&library, "BatchTag", None, "#112233", false, None).await;
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: b2_id.clone(),
            tag_id: tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();

    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::Archive {
                ids: vec![b2_id.clone(), Uuid::now_v7().to_string()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::Archive {
                ids: vec![b2_id.clone(), b_archived_id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    // Verify b2, its metadata, and its tag binding were rolled back and stay active.
    let detail_b2 = library
        .book_query_service()
        .project_book_detail(BookId::parse(&b2_id).unwrap())
        .await
        .unwrap()
        .expect("b2 stays active");
    assert_eq!(detail_b2.tags.len(), 1);
    assert_eq!(detail_b2.tags[0].tag_id, tag_id);

    // 4. restore_book auto-generates "Title (1)" when active "Title" exists, ignoring archived "Title (1)".
    let archived_suffix_one_id =
        add_book_returning_id(&library, "OldArchive (1)", epub_hash.clone()).await;
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![archived_suffix_one_id.clone()],
        })
        .await
        .unwrap();

    let second_dup_id = add_book_returning_id(&library, "TempName", epub_hash).await;
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![b1_id.clone()],
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .execute(BookCommand::Rename {
            id: second_dup_id.clone(),
            title: "OldArchive".into(),
        })
        .await
        .unwrap();

    // Restoring b_archived ignores archived "OldArchive (1)" and claims "OldArchive (1)".
    library
        .book_command_service()
        .execute(BookCommand::Restore {
            id: b_archived_id.clone(),
        })
        .await
        .unwrap();
    let restored_first = library
        .book_query_service()
        .project_book_detail(BookId::parse(&b_archived_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored_first.title, "OldArchive (1)");

    // Restoring b1 now sees both "OldArchive" and "OldArchive (1)" active, so it claims "OldArchive (2)".
    library
        .book_command_service()
        .execute(BookCommand::Restore { id: b1_id.clone() })
        .await
        .unwrap();
    let restored_second = library
        .book_query_service()
        .project_book_detail(BookId::parse(&b1_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored_second.title, "OldArchive (2)");

    // 5. purge_archived_books rejects active books and rolls back on partial missing IDs.
    library
        .book_command_service()
        .execute(BookCommand::PurgeArchived { ids: vec![] })
        .await
        .unwrap();

    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::PurgeArchived {
                ids: vec![archived_suffix_one_id.clone(), b2_id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .book_command_service()
            .execute(BookCommand::PurgeArchived {
                ids: vec![archived_suffix_one_id.clone(), Uuid::now_v7().to_string()],
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    // Verify archived_suffix_one is still in recycle bin after both failed purges.
    let recycle = library
        .book_query_service()
        .project_archived_items()
        .await
        .unwrap();
    assert!(recycle.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Book(archived) if archived.book.id == archived_suffix_one_id
    )));
}

#[tokio::test]
async fn tag_command_service_and_sqlite_error_mappings_enforce_move_unbind_rebind_undefine_and_constraints()
{
    use shiro_core::{
        application::library::{
            ports::{BookRepository, BookRepositoryError, BookTransaction},
            tag::errors::TagApplicationError,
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

    let active_book_id = add_book_returning_id(&library, "TagTarget", epub_hash.clone()).await;
    let archived_book_id = add_book_returning_id(&library, "ArchivedTagTarget", epub_hash).await;

    // 1. define_tag SQLite constraint mappings: ParentNotFound (FK) & SiblingNameConflict (Unique).
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Define {
                id: Uuid::now_v7().to_string(),
                name: "Orphan".into(),
                parent_id: Some(Uuid::now_v7().to_string()),
                color: "#112233".into(),
                allows_value: false,
                value_regex: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::ParentNotFound
        ))
    ));

    let root_a_id = define_tag_returning_id(
        &library,
        "RootA",
        None,
        "#112233",
        true,
        Some("^[0-9]+$".into()),
    )
    .await;
    let root_b_id = define_tag_returning_id(&library, "RootB", None, "#445566", false, None).await;
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Define {
                id: Uuid::now_v7().to_string(),
                name: "RootA".into(),
                parent_id: None,
                color: "#112233".into(),
                allows_value: false,
                value_regex: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    let child_a1_id = define_tag_returning_id(
        &library,
        "SharedName",
        Some(root_a_id.clone()),
        "#778899",
        false,
        None,
    )
    .await;
    let grandchild_id = define_tag_returning_id(
        &library,
        "Leaf",
        Some(child_a1_id.clone()),
        "#99AABB",
        false,
        None,
    )
    .await;
    let _child_b_conflict = define_tag_returning_id(
        &library,
        "SharedName",
        Some(root_b_id.clone()),
        "#AABBCC",
        false,
        None,
    )
    .await;
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Define {
                id: Uuid::now_v7().to_string(),
                name: "SharedName".into(),
                parent_id: Some(root_a_id.clone()),
                color: "#778899".into(),
                allows_value: false,
                value_regex: None,
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));

    // 2. rename_tag & recolor_tag error branches + SQLite unique conflict.
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Rename {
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
            .execute(TagCommand::Rename {
                id: root_a_id.clone(),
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
            .execute(TagCommand::Rename {
                id: root_a_id.clone(),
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
            .execute(TagCommand::Rename {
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
            .execute(TagCommand::Rename {
                id: root_a_id.clone(),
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
            .execute(TagCommand::Rename {
                id: root_a_id.clone(),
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
            .execute(TagCommand::Recolor {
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
            .execute(TagCommand::Recolor {
                id: root_a_id.clone(),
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
            .execute(TagCommand::Recolor {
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
            .execute(TagCommand::Recolor {
                id: root_a_id.clone(),
                color: "#112233".into(),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::ColorUnchanged
        )))
    ));
    library
        .tag_command_service()
        .execute(TagCommand::Recolor {
            id: root_a_id.clone(),
            color: "#654321".into(),
        })
        .await
        .unwrap();

    // 3. move_tag success & all error branches.
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Move {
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
            .execute(TagCommand::Move {
                id: child_a1_id.clone(),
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
            .execute(TagCommand::Move {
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
            .execute(TagCommand::Move {
                id: child_a1_id.clone(),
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
            .execute(TagCommand::Move {
                id: root_a_id.clone(),
                parent_id: Some(grandchild_id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Tag(TagApplicationError::Domain(
            TagDomainError::InvalidMove
        )))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Move {
                id: child_a1_id.clone(),
                parent_id: Some(root_a_id.clone()),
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
            .execute(TagCommand::Move {
                id: child_a1_id.clone(),
                parent_id: Some(root_b_id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Tag(
            TagApplicationError::SiblingNameConflict
        ))
    ));
    // Moving grandchild ("Leaf") under root_b, then to root (None), then back under child_a1 succeeds.
    library
        .tag_command_service()
        .execute(TagCommand::Move {
            id: grandchild_id.clone(),
            parent_id: Some(root_b_id.clone()),
        })
        .await
        .unwrap();
    library
        .tag_command_service()
        .execute(TagCommand::Move {
            id: grandchild_id.clone(),
            parent_id: None,
        })
        .await
        .unwrap();
    let tree = library.tag_query_service().project_tag_tree().await.unwrap();
    assert!(tree.iter().any(|n| n.tag.id == grandchild_id));
    library
        .tag_command_service()
        .execute(TagCommand::Move {
            id: grandchild_id.clone(),
            parent_id: Some(child_a1_id.clone()),
        })
        .await
        .unwrap();

    // 4. bind_book_tag rebind & unbind_book_tag (including SqliteTagTransaction::delete_binding).
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: active_book_id.clone(),
            tag_id: root_a_id.clone(),
            value: Some("100".into()),
        })
        .await
        .unwrap();
    // Duplicate bind updates value via BookTag::rebind.
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: active_book_id.clone(),
            tag_id: root_a_id.clone(),
            value: Some("250".into()),
        })
        .await
        .unwrap();
    // Idempotent duplicate bind with identical value hits empty-change path cleanly.
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: active_book_id.clone(),
            tag_id: root_a_id.clone(),
            value: Some("250".into()),
        })
        .await
        .unwrap();
    let tags = library
        .book_query_service()
        .project_book_detail(BookId::parse(&active_book_id).unwrap())
        .await
        .unwrap()
        .unwrap()
        .tags;
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].value.as_deref(), Some("250"));

    // Unbind deletes the row via SqliteTagTransaction::delete_binding; repeat unbind is idempotent.
    library
        .tag_command_service()
        .execute(TagCommand::UnbindBook {
            book_id: active_book_id.clone(),
            tag_id: root_a_id.clone(),
        })
        .await
        .unwrap();
    assert!(
        library
            .tag_query_service()
            .project_bookshelf_tag_index()
            .await
            .unwrap()
            .is_empty()
    );
    library
        .tag_command_service()
        .execute(TagCommand::UnbindBook {
            book_id: active_book_id.clone(),
            tag_id: root_a_id.clone(),
        })
        .await
        .unwrap();

    // Unbind error branches: missing tag, missing book, archived book (with and without binding), invalid IDs.
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::UnbindBook {
                book_id: active_book_id.clone(),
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
            .execute(TagCommand::UnbindBook {
                book_id: Uuid::now_v7().to_string(),
                tag_id: root_a_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    library
        .tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: archived_book_id.clone(),
            tag_id: root_b_id.clone(),
            value: None,
        })
        .await
        .unwrap();
    library
        .book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![archived_book_id.clone()],
        })
        .await
        .unwrap();
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::UnbindBook {
                book_id: archived_book_id.clone(),
                tag_id: root_b_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::UnbindBook {
                book_id: archived_book_id.clone(),
                tag_id: root_a_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(BookApplicationError::NotFound))
    ));

    // 5. TagCommand::Undefine Promote (SiblingNameConflict + success) & Cascade.
    let _root_leaf_conflict =
        define_tag_returning_id(&library, "SharedName", None, "#123456", false, None).await;
    // Promoting root_a would move child_a1 ("SharedName") to root, colliding with _root_leaf_conflict.
    assert!(matches!(
        library
            .tag_command_service()
            .execute(TagCommand::Undefine {
                id: root_a_id.clone(),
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
        .execute(TagCommand::Undefine {
            id: child_a1_id.clone(),
            strategy: TagUndefineStrategy::Promote,
        })
        .await
        .unwrap();
    let after_promote = library.tag_query_service().project_tag_tree().await.unwrap();
    let root_a_node = after_promote
        .iter()
        .find(|n| n.tag.id == root_a_id)
        .unwrap();
    assert_eq!(root_a_node.children.len(), 1);
    assert_eq!(root_a_node.children[0].tag.id, grandchild_id);

    // Cascade undefine on root_a deletes root_a and promoted grandchild.
    library
        .tag_command_service()
        .execute(TagCommand::Undefine {
            id: root_a_id.clone(),
            strategy: TagUndefineStrategy::Cascade,
        })
        .await
        .unwrap();
    let after_cascade = library.tag_query_service().project_tag_tree().await.unwrap();
    assert!(!after_cascade.iter().any(|n| n.tag.id == root_a_id));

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

#[derive(Default, Clone)]
struct RecordingInvalidationSink {
    events: std::sync::Arc<std::sync::Mutex<Vec<LibraryInvalidation>>>,
}

impl RecordingInvalidationSink {
    fn drain(&self) -> Vec<LibraryInvalidation> {
        std::mem::take(&mut *self.events.lock().unwrap())
    }
}

impl InvalidationSink for RecordingInvalidationSink {
    fn invalidate(&self, invalidation: LibraryInvalidation) {
        self.events.lock().unwrap().push(invalidation);
    }
}

#[tokio::test]
async fn cloud_book_lifecycle_invalidation_sink_restyle_merge_and_file_descriptor_end_to_end() {
    use shiro_core::{
        infrastructure::{
            db::pool::connect_library,
            repositories::{
                book_repository::SqliteBookRepository, group_repository::SqliteGroupRepository,
                tag_repository::SqliteTagRepository,
            },
            storage::book_file_storage::LocalBookFileStorage,
        },
    };
    use std::{sync::Arc, time::Duration};
    use uuid::Uuid;

    let dir = tempfile::tempdir().unwrap();
    let pdf_bytes = fs::read(workspace_root().join("crates/core/tests/samples/sample_document.pdf"))
        .expect("sample_document.pdf fixture");
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
            .expect("sample_document.epub fixture");
    let pdf_hash_obj = blake3::hash(&pdf_bytes);
    let pdf_hash_hex = pdf_hash_obj.to_hex().to_string();

    let db = connect_library(&dir.path().join("library.db"))
        .await
        .unwrap();
    let storage = LocalBookFileStorage::new(
        dir.path().join("books"),
        "book",
        None,
        moka::future::Cache::builder()
            .max_capacity(8)
            .time_to_idle(Duration::from_secs(60))
            .build(),
    )
    .unwrap()
    .scan_async()
    .await
    .unwrap();

    let sink = RecordingInvalidationSink::default();
    let book_files = Arc::new(BookFileService::with_invalidation_sink(
        storage,
        sink.clone(),
    ));
    let ctx = LibraryContext::with_invalidation_sink(
        db.clone(),
        SqliteBookRepository::new(db.clone()),
        SqliteGroupRepository::new(db.clone()),
        SqliteTagRepository::new(db),
        book_files,
        sink.clone(),
    );

    // 1. register_cloud_book creates a CloudSynced book with no local physical file.
    let cloud_id_str = Uuid::now_v7().to_string();
    let cloud_id = BookId::parse(&cloud_id_str).unwrap();
    ctx.book_command_service()
        .execute(BookCommand::RegisterCloud {
            id: cloud_id_str.clone(),
            title: "Cloud Synced PDF".into(),
            file_hash: pdf_hash_hex.clone(),
            book_type: BookType::PDF,
            file_size: pdf_bytes.len() as u64,
            page_count: Some(10),
            group_id: None,
            subtitle: Some("Remote Subtitle".into()),
            authors: vec!["Cloud Author".into()],
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .expect("register cloud book without local file");
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookAdded {
            book_id: cloud_id.clone(),
            has_tags: false,
        }]
    );

    let shelf = ctx.book_query_service().project_bookshelf().await.unwrap();
    assert_eq!(shelf.len(), 1);
    assert_eq!(shelf[0].id, cloud_id_str);
    assert_eq!(shelf[0].sync_state, BookSyncState::CloudSynced);
    assert!(!shelf[0].has_local_file);
    assert_eq!(shelf[0].book_type, "PDF");
    assert_eq!(shelf[0].file_size, pdf_bytes.len() as u64);

    let detail = ctx
        .book_query_service()
        .project_book_detail(cloud_id.clone())
        .await
        .unwrap()
        .expect("cloud book detail");
    assert_eq!(detail.sync_state, BookSyncState::CloudSynced);
    assert!(!detail.has_local_file);
    assert_eq!(detail.metadata.page_count, Some(10));
    assert_eq!(detail.metadata.subtitle.as_deref(), Some("Remote Subtitle"));

    // O(1) get_book_file_descriptor succeeds with has_local_file == false; file stream calls return NotDownloaded (2109).
    let desc = ctx
        .book_query_service()
        .get_book_file_descriptor(GetBookFileDescriptorQuery {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        desc,
        BookFileDescriptor {
            title: "Cloud Synced PDF".into(),
            file_hash: pdf_hash_obj,
            book_type: BookType::PDF,
            file_size: pdf_bytes.len() as u64,
            sync_state: BookSyncState::CloudSynced,
            is_archived: false,
            has_local_file: false,
        }
    );
    assert!(matches!(
        ctx.book_query_service()
            .open_book_file_range(OpenBookFileRangeQuery {
                id: cloud_id_str.clone(),
                offset: 0,
                length: None,
            })
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotDownloaded
        ))
    ));
    assert!(matches!(
        ctx.book_query_service()
            .get_cover(GetBookCoverQuery {
                id: cloud_id_str.clone(),
            })
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotDownloaded
        ))
    ));
    assert!(matches!(
        ctx.book_query_service()
            .get_book_navigation(GetBookNavigationQuery {
                id: cloud_id_str.clone(),
            })
            .await,
        Err(LibraryApplicationError::BookFile(
            BookFileApplicationError::NotDownloaded
        ))
    ));

    // 2. Undownloaded CloudSynced book supports tags, bookmarks, highlights (using DB page_count guard),
    //    AND archive/restore without requiring the physical file locally!
    let tag_id = Uuid::now_v7().to_string();
    ctx.tag_command_service()
        .execute(TagCommand::Define {
            id: tag_id.clone(),
            name: "SyncTag".into(),
            parent_id: None,
            color: "#224466".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::BindBook {
            book_id: cloud_id_str.clone(),
            tag_id: tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();

    let bm_id = Uuid::now_v7().to_string();
    ctx.book_command_service()
        .execute(BookCommand::AddBookmark {
            id: bm_id.clone(),
            book_id: cloud_id_str.clone(),
            locator: BookmarkLocatorDto::Pdf {
                page_index: 9,
                target: PdfDestDto::PageOnly,
            },
            progression: Some(0.9),
            label: Some("Cloud BM".into()),
        })
        .await
        .expect("bookmark on undownloaded cloud book");
    // Out-of-bounds page_index >= 10 rejected purely from SQLite book_metadata.page_count!
    assert!(matches!(
        ctx.book_command_service()
            .execute(BookCommand::AddBookmark {
                id: Uuid::now_v7().to_string(),
                book_id: cloud_id_str.clone(),
                locator: BookmarkLocatorDto::Pdf {
                    page_index: 10,
                    target: PdfDestDto::PageOnly,
                },
                progression: None,
                label: None,
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::InvalidPdfDestination
        ))
    ));

    let shared_pdf_loc = HighlightLocatorDto::Pdf {
        page_index: 1,
        target: PdfSelectionTargetDto {
            rects: vec![NormalizedRectDto {
                left: 0.1,
                top: 0.2,
                width: 0.5,
                height: 0.05,
            }],
            extra_pages: Vec::new(),
        },
    };
    let hl_yellow_id = Uuid::now_v7().to_string();
    ctx.book_command_service()
        .execute(BookCommand::AddHighlight {
            id: hl_yellow_id.clone(),
            book_id: cloud_id_str.clone(),
            locator: shared_pdf_loc.clone(),
            progression: Some(0.2),
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        })
        .await
        .unwrap();
    let hl_caller_id = Uuid::now_v7().to_string();
    ctx.book_command_service()
        .execute(BookCommand::AddHighlight {
            id: hl_caller_id.clone(),
            book_id: cloud_id_str.clone(),
            locator: shared_pdf_loc,
            progression: Some(0.2),
            quote: "Quote".into(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Strikethrough,
                color: None,
            },
        })
        .await
        .unwrap();

    // Restyle hl_caller_id onto the existing yellow appearance -> keeps hl_caller_id and removes hl_yellow_id!
    ctx.book_command_service()
        .execute(BookCommand::RestyleHighlight {
            book_id: cloud_id_str.clone(),
            highlight_id: hl_caller_id.clone(),
            appearance: HighlightAppearanceDto {
                style: HighlightStyleDto::Highlight,
                color: Some("#FFEB3BFF".into()),
            },
        })
        .await
        .expect("restyle merge preserves caller highlight_id");
    let highlights = ctx
        .book_query_service()
        .project_book_highlights(cloud_id.clone())
        .await
        .unwrap();
    assert_eq!(highlights.len(), 1);
    assert_eq!(highlights[0].id, hl_caller_id);
    assert_eq!(highlights[0].appearance.style, HighlightStyleDto::Highlight);

    let _ = sink.drain();

    // Archiving an undownloaded CloudSynced book succeeds, preserves CloudSynced, and emits BooksArchived!
    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BooksArchived {
            book_ids: vec![cloud_id.clone()],
        }]
    );
    let archived_undownloaded = ctx
        .book_query_service()
        .project_archived_items()
        .await
        .unwrap();
    assert_eq!(archived_undownloaded.len(), 1);
    let ArchivedItemDto::Book(ref archived_undownloaded_book) = archived_undownloaded[0] else {
        panic!("expected archived book item");
    };
    assert_eq!(
        archived_undownloaded_book.book.sync_state,
        BookSyncState::CloudSynced
    );
    assert!(!archived_undownloaded_book.book.has_local_file);

    // Restoring the undownloaded CloudSynced book returns it to Bookshelf with CloudSynced & !has_local_file.
    ctx.book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookRestored {
            book_id: cloud_id.clone(),
        }]
    );
    let restored_undownloaded = &ctx
        .book_query_service()
        .project_bookshelf()
        .await
        .unwrap()[0];
    assert_eq!(restored_undownloaded.sync_state, BookSyncState::CloudSynced);
    assert!(!restored_undownloaded.has_local_file);

    // 3. Uploading matching <hash>.book emits BookFileStored and flips has_local_file to true!
    ctx.book_file_service()
        .upload_book_file(
            pdf_hash_hex.clone(),
            pdf_bytes.len() as u64,
            Cursor::new(pdf_bytes),
        )
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookFileStored {
            file_hash: pdf_hash_obj,
        }]
    );
    assert!(
        ctx.book_query_service()
            .project_bookshelf()
            .await
            .unwrap()[0]
            .has_local_file
    );

    // Idempotent mark_book_cloud_synced on already-CloudSynced book emits NO invalidation!
    ctx.book_command_service()
        .execute(BookCommand::MarkCloudSynced {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert!(sink.drain().is_empty());

    // Archiving now succeeds and preserves CloudSynced!
    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BooksArchived {
            book_ids: vec![cloud_id.clone()],
        }]
    );
    let archived = ctx
        .book_query_service()
        .project_archived_items()
        .await
        .unwrap();
    assert_eq!(archived.len(), 1);
    let ArchivedItemDto::Book(ref archived_book) = archived[0] else {
        panic!("expected archived book item");
    };
    assert_eq!(archived_book.book.sync_state, BookSyncState::CloudSynced);
    assert!(archived_book.book.has_local_file);

    // mark_book_cloud_synced on archived book fails with AlreadyArchived (2009).
    assert!(matches!(
        ctx.book_command_service()
            .execute(BookCommand::MarkCloudSynced {
                id: cloud_id_str.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::AlreadyArchived
        ))
    ));
    assert!(sink.drain().is_empty());

    // Restoring while CloudSynced keeps CloudSynced; archiving again then downgrading via mark_book_local_only
    // while archived emits BookSyncStateChanged and subsequently restores as LocalOnly!
    ctx.book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookRestored {
            book_id: cloud_id.clone(),
        }]
    );
    assert_eq!(
        ctx.book_query_service()
            .project_bookshelf()
            .await
            .unwrap()[0]
            .sync_state,
        BookSyncState::CloudSynced
    );

    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![cloud_id_str.clone()],
        })
        .await
        .unwrap();
    let _ = sink.drain();

    ctx.book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookSyncStateChanged {
            book_id: cloud_id.clone(),
        }]
    );
    // Idempotent second mark_book_local_only emits NO invalidation.
    ctx.book_command_service()
        .execute(BookCommand::MarkLocalOnly {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert!(sink.drain().is_empty());

    let archived_desc = ctx
        .book_query_service()
        .get_book_file_descriptor(GetBookFileDescriptorQuery {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert!(archived_desc.is_archived);
    assert_eq!(archived_desc.sync_state, BookSyncState::LocalOnly);

    ctx.book_command_service()
        .execute(BookCommand::Restore {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    let _ = sink.drain();
    assert_eq!(
        ctx.book_query_service()
            .project_bookshelf()
            .await
            .unwrap()[0]
            .sync_state,
        BookSyncState::LocalOnly
    );

    // Promote LocalOnly -> CloudSynced while active emits BookSyncStateChanged!
    ctx.book_command_service()
        .execute(BookCommand::MarkCloudSynced {
            id: cloud_id_str.clone(),
        })
        .await
        .unwrap();
    assert_eq!(
        sink.drain(),
        vec![LibraryInvalidation::BookSyncStateChanged {
            book_id: cloud_id.clone(),
        }]
    );

    // Verify remaining write commands emit expected invalidation sequence.
    let epub_hash_obj = blake3::hash(&epub_bytes);
    let epub_hash_hex = epub_hash_obj.to_hex().to_string();
    ctx.book_file_service()
        .upload_book_file(
            epub_hash_hex.clone(),
            epub_bytes.len() as u64,
            Cursor::new(epub_bytes),
        )
        .await
        .unwrap();
    let local_id_str = Uuid::now_v7().to_string();
    let local_id = BookId::parse(&local_id_str).unwrap();
    ctx.book_command_service()
        .execute(BookCommand::Add {
            id: local_id_str.clone(),
            title: "Local EPUB".into(),
            file_hash: epub_hash_hex,
            group_id: None,
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::Rename {
            id: local_id_str.clone(),
            title: "Local EPUB Renamed".into(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::EditMetadata {
            id: local_id_str.clone(),
            subtitle: "Edited Sub".into(),
            authors: Vec::new(),
            publisher: String::new(),
            published_date: String::new(),
            language: String::new(),
            description: String::new(),
            identifier: String::new(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::ChangeBookmarkLabel {
            book_id: cloud_id_str.clone(),
            bookmark_id: bm_id.clone(),
            label: "Relabeled".into(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::ClearBookmarkLabel {
            book_id: cloud_id_str.clone(),
            bookmark_id: bm_id.clone(),
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::RemoveBookmark {
            book_id: cloud_id_str.clone(),
            bookmark_id: bm_id,
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::RemoveHighlight {
            book_id: cloud_id_str.clone(),
            highlight_id: hl_caller_id,
        })
        .await
        .unwrap();

    let child_tag_id = Uuid::now_v7().to_string();
    ctx.tag_command_service()
        .execute(TagCommand::Define {
            id: child_tag_id.clone(),
            name: "Child".into(),
            parent_id: None,
            color: "#335577".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::Rename {
            id: child_tag_id.clone(),
            name: "ChildRenamed".into(),
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::Recolor {
            id: child_tag_id.clone(),
            color: "#775533".into(),
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::Move {
            id: child_tag_id.clone(),
            parent_id: Some(tag_id.clone()),
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::UnbindBook {
            book_id: cloud_id_str.clone(),
            tag_id: tag_id.clone(),
        })
        .await
        .unwrap();
    ctx.tag_command_service()
        .execute(TagCommand::Undefine {
            id: tag_id,
            strategy: TagUndefineStrategy::Cascade,
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::Archive {
            ids: vec![local_id_str.clone()],
        })
        .await
        .unwrap();
    ctx.book_command_service()
        .execute(BookCommand::PurgeArchived {
            ids: vec![local_id_str],
        })
        .await
        .unwrap();

    assert_eq!(
        sink.drain(),
        vec![
            LibraryInvalidation::BookFileStored {
                file_hash: epub_hash_obj,
            },
            LibraryInvalidation::BookAdded {
                book_id: local_id.clone(),
                has_tags: false,
            },
            LibraryInvalidation::BookRenamed {
                book_id: local_id.clone(),
            },
            LibraryInvalidation::BookMetadataEdited {
                book_id: local_id.clone(),
            },
            LibraryInvalidation::BookBookmarksChanged {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::BookBookmarksChanged {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::BookBookmarksChanged {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::BookHighlightsChanged {
                book_id: cloud_id.clone(),
            },
            LibraryInvalidation::TagTreeChanged,
            LibraryInvalidation::TagTreeChanged,
            LibraryInvalidation::TagTreeChanged,
            LibraryInvalidation::TagTreeChanged,
            LibraryInvalidation::BookTagBindingsChanged { book_id: cloud_id },
            LibraryInvalidation::TagUndefined,
            LibraryInvalidation::BooksArchived {
                book_ids: vec![local_id.clone()],
            },
            LibraryInvalidation::ArchivedBooksPurged {
                book_ids: vec![local_id],
            },
        ]
    );
}

#[tokio::test]
async fn group_crud_uniqueness_dissolve_and_per_group_book_titles_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let library = LocalLibrary::open(dir.path(), None).await.unwrap();
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
            .expect("sample_document.epub fixture");
    let epub_hash = blake3::hash(&epub_bytes).to_hex().to_string();
    library
        .book_file_service()
        .upload_book_file(
            epub_hash.clone(),
            epub_bytes.len() as u64,
            Cursor::new(epub_bytes.clone()),
        )
        .await
        .unwrap();

    let group_cmd = library.group_command_service();
    let group_query = library.group_query_service();
    let book_cmd = library.book_command_service();
    let book_query = library.book_query_service();

    // 1. Create root & nested groups; enforce sibling uniqueness at same level, allow across levels.
    let g_fiction_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_fiction_id.clone(),
            name: "Fiction".into(),
            parent_id: None,
        })
        .await
        .unwrap();

    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Create {
                id: Uuid::now_v7().to_string(),
                name: "Fiction".into(),
                parent_id: None,
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::SiblingNameConflict
        ))
    ));

    let g_sub_fiction_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_sub_fiction_id.clone(),
            name: "Fiction".into(),
            parent_id: Some(g_fiction_id.clone()),
        })
        .await
        .unwrap();

    let g_other_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_other_id.clone(),
            name: "Other".into(),
            parent_id: None,
        })
        .await
        .unwrap();

    let g_sub_other_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_sub_other_id.clone(),
            name: "Sub".into(),
            parent_id: Some(g_other_id.clone()),
        })
        .await
        .unwrap();

    // Rename group checks: unchanged, sibling conflict, and valid rename.
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Rename {
                id: g_other_id.clone(),
                name: "Other".into(),
            })
            .await,
        Err(LibraryApplicationError::Group(GroupApplicationError::Domain(
            GroupDomainError::NameUnchanged
        )))
    ));
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Rename {
                id: g_other_id.clone(),
                name: "Fiction".into(),
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::SiblingNameConflict
        ))
    ));
    group_cmd
        .execute(GroupCommand::Rename {
            id: g_other_id.clone(),
            name: "Other Renamed".into(),
        })
        .await
        .unwrap();

    // Missing parent fails with ParentNotFound.
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Create {
                id: Uuid::now_v7().to_string(),
                name: "Orphan".into(),
                parent_id: Some(uuid::Uuid::now_v7().to_string()),
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::ParentNotFound
        ))
    ));

    // Moving parent under descendant fails; moving Fiction/Fiction to root fails on SiblingNameConflict.
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Move {
                id: g_fiction_id.clone(),
                parent_id: Some(g_sub_fiction_id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Group(GroupApplicationError::Domain(
            GroupDomainError::InvalidMove
        )))
    ));
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Move {
                id: g_sub_fiction_id.clone(),
                parent_id: None,
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::SiblingNameConflict
        ))
    ));

    // 2. Same book title allowed across root, Fiction, and Sub; rejected within same group.
    let root_book_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: root_book_id.clone(),
            title: "Shared Title".into(),
            file_hash: epub_hash.clone(),
            group_id: None,
        })
        .await
        .unwrap();

    assert!(matches!(
        book_cmd
            .execute(BookCommand::Add {
                id: Uuid::now_v7().to_string(),
                title: "Shared Title".into(),
                file_hash: epub_hash.clone(),
                group_id: None,
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::TitleConflict
        ))
    ));

    let fiction_book_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: fiction_book_id.clone(),
            title: "Shared Title".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(g_fiction_id.clone()),
        })
        .await
        .unwrap();

    let sub_book_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: sub_book_id.clone(),
            title: "Unique Sub".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(g_sub_fiction_id.clone()),
        })
        .await
        .unwrap();

    // 3. Dissolving Fiction fails on TitleConflict because both root & Fiction contain "Shared Title".
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Dissolve {
                id: g_fiction_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::TitleConflict
        ))
    ));

    // Dissolving g_sub_fiction (named "Fiction" under "Fiction"!) promotes "Unique Sub" and
    // exercises temporary in-transaction parent rename? Wait: g_sub_fiction has child named "Fiction"?
    // Let's create a grandchild also named "Fiction" under g_sub_fiction, and rename root "Fiction" -> "Literature" first,
    // OR add child "Fiction" under g_sub_fiction!
    let g_grand_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_grand_id.clone(),
            name: "Fiction".into(),
            parent_id: Some(g_sub_fiction_id.clone()),
        })
        .await
        .unwrap();

    // Also place an independently archived book and independently archived subgroup inside g_sub_fiction.
    let ind_arch_book_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: ind_arch_book_id.clone(),
            title: "Archived Inside Sub".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(g_sub_fiction_id.clone()),
        })
        .await
        .unwrap();
    book_cmd
        .execute(BookCommand::Archive {
            ids: vec![ind_arch_book_id.clone()],
        })
        .await
        .unwrap();

    let ind_arch_group_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: ind_arch_group_id.clone(),
            name: "Archived Sub".into(),
            parent_id: Some(g_sub_fiction_id.clone()),
        })
        .await
        .unwrap();
    group_cmd
        .execute(GroupCommand::Archive {
            id: ind_arch_group_id.clone(),
        })
        .await
        .unwrap();

    // Dissolving g_sub_fiction promotes same-named child g_grand ("Fiction") -> parent g_fiction ("Fiction"),
    // moves active book `sub_book_id` -> g_fiction, and re-parents independent archived items -> g_fiction.
    group_cmd
        .execute(GroupCommand::Dissolve {
            id: g_sub_fiction_id.clone(),
        })
        .await
        .unwrap();

    let tree = group_query.project_group_tree().await.unwrap();
    assert!(tree
        .iter()
        .find(|n| n.group.id == g_other_id)
        .is_some_and(|n| n.group.name == "Other Renamed"
            && n.children.len() == 1
            && n.children[0].group.id == g_sub_other_id));
    let fiction_node = tree
        .iter()
        .find(|n| n.group.id == g_fiction_id)
        .expect("Fiction root exists");
    assert_eq!(fiction_node.children.len(), 1);
    assert_eq!(fiction_node.children[0].group.id, g_grand_id);
    assert_eq!(fiction_node.children[0].group.name, "Fiction");
    assert_eq!(
        fiction_node.children[0].group.parent_id.as_deref(),
        Some(g_fiction_id.as_str())
    );

    let shelf = book_query.project_bookshelf().await.unwrap();
    let sub_book = shelf.iter().find(|b| b.id == sub_book_id).unwrap();
    assert_eq!(sub_book.group_id.as_deref(), Some(g_fiction_id.as_str()));

    let archived_items = book_query.project_archived_items().await.unwrap();
    assert!(archived_items.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Book(b) if b.book.id == ind_arch_book_id && b.book.group_id.as_deref() == Some(g_fiction_id.as_str())
    )));
    assert!(archived_items.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Group(g) if g.id == ind_arch_group_id && g.parent_id.as_deref() == Some(g_fiction_id.as_str())
    )));

    // 4. Archived sibling does not block creating an active sibling with the same name!
    group_cmd
        .execute(GroupCommand::Create {
            id: Uuid::now_v7().to_string(),
            name: "Archived Sub".into(),
            parent_id: Some(g_fiction_id.clone()),
        })
        .await
        .unwrap();

    // Dissolving g_fiction fails on SiblingNameConflict if moving active child "Fiction" would collide with root?
    // Wait: g_grand ("Fiction") under g_fiction would collide with... let's test explicit SiblingNameConflict!
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Create {
                id: Uuid::now_v7().to_string(),
                name: "Sub".into(),
                parent_id: Some(g_other_id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::SiblingNameConflict
        ))
    ));
    group_cmd
        .execute(GroupCommand::Create {
            id: Uuid::now_v7().to_string(),
            name: "Sub".into(),
            parent_id: None,
        })
        .await
        .unwrap();
    // Now dissolving g_other would promote g_sub_other ("Sub") to root where "Sub" already exists -> SiblingNameConflict!
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Dissolve {
                id: g_other_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Group(
            GroupApplicationError::SiblingNameConflict
        ))
    ));

    // Keep root_book_id & fiction_book_id clean check.
    assert!(shelf.iter().any(|b| b.id == root_book_id && b.group_id.is_none()));
    assert!(
        shelf
            .iter()
            .any(|b| b.id == fiction_book_id && b.group_id.as_deref() == Some(g_fiction_id.as_str()))
    );
}

#[tokio::test]
async fn group_archive_restore_purge_and_standalone_book_group_rules_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let sink = RecordingInvalidationSink::default();
    let library = LocalLibrary::open_with_invalidation_sink(dir.path(), None, sink.clone())
        .await
        .unwrap();
    let epub_bytes =
        fs::read(workspace_root().join("crates/core/tests/samples/sample_document.epub"))
            .expect("sample_document.epub fixture");
    let epub_hash = blake3::hash(&epub_bytes).to_hex().to_string();
    library
        .book_file_service()
        .upload_book_file(
            epub_hash.clone(),
            epub_bytes.len() as u64,
            Cursor::new(epub_bytes.clone()),
        )
        .await
        .unwrap();

    let group_cmd = library.group_command_service();
    let group_query = library.group_query_service();
    let book_cmd = library.book_command_service();
    let book_query = library.book_query_service();
    let tag_cmd = library.tag_command_service();
    let tag_query = library.tag_query_service();

    // Build parent -> child -> grandchild + tag + books.
    let parent_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: parent_id.clone(),
            name: "Parent".into(),
            parent_id: None,
        })
        .await
        .unwrap();

    let target_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: target_id.clone(),
            name: "Target".into(),
            parent_id: Some(parent_id.clone()),
        })
        .await
        .unwrap();

    let child_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: child_id.clone(),
            name: "Child".into(),
            parent_id: Some(target_id.clone()),
        })
        .await
        .unwrap();

    let tag_id = Uuid::now_v7().to_string();
    tag_cmd
        .execute(TagCommand::Define {
            id: tag_id.clone(),
            name: "Topic".into(),
            parent_id: None,
            color: "#224466".into(),
            allows_value: false,
            value_regex: None,
        })
        .await
        .unwrap();

    let b1_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: b1_id.clone(),
            title: "Book One".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(target_id.clone()),
        })
        .await
        .unwrap();
    tag_cmd
        .execute(TagCommand::BindBook {
            book_id: b1_id.clone(),
            tag_id: tag_id.clone(),
            value: None,
        })
        .await
        .unwrap();

    let b2_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: b2_id.clone(),
            title: "Book Two".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(child_id.clone()),
        })
        .await
        .unwrap();

    // Pre-existing independently archived book and subgroup inside Target.
    let b_ind_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: b_ind_id.clone(),
            title: "Independent Archived Book".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(target_id.clone()),
        })
        .await
        .unwrap();
    book_cmd
        .execute(BookCommand::Archive {
            ids: vec![b_ind_id.clone()],
        })
        .await
        .unwrap();

    let g_ind_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: g_ind_id.clone(),
            name: "Independent Archived Subgroup".into(),
            parent_id: Some(target_id.clone()),
        })
        .await
        .unwrap();
    group_cmd
        .execute(GroupCommand::Archive {
            id: g_ind_id.clone(),
        })
        .await
        .unwrap();

    // Add an undownloaded CloudSynced book into Child -> archive_group(Target) archives the whole
    // subtree regardless of local file download status!
    let cloud_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::RegisterCloud {
            id: cloud_id.clone(),
            title: "Cloud Undownloaded".into(),
            file_hash: "c".repeat(64),
            book_type: BookType::EPUB,
            file_size: 1024,
            page_count: None,
            group_id: Some(child_id.clone()),
            subtitle: None,
            authors: Vec::new(),
            publisher: None,
            published_date: None,
            language: None,
            description: None,
            identifier: None,
        })
        .await
        .unwrap();

    let _ = sink.drain();
    group_cmd
        .execute(GroupCommand::Archive {
            id: target_id.clone(),
        })
        .await
        .unwrap();
    let archive_events = sink.drain();
    let Some(LibraryInvalidation::GroupArchived {
        book_ids: archived_book_ids,
    }) = archive_events.last()
    else {
        panic!("expected GroupArchived invalidation, got {archive_events:?}");
    };
    let archived_book_id_strs: std::collections::HashSet<String> =
        archived_book_ids.iter().map(|id| id.to_string()).collect();
    assert_eq!(archived_book_id_strs.len(), 3);
    assert!(archived_book_id_strs.contains(&b1_id));
    assert!(archived_book_id_strs.contains(&b2_id));
    assert!(archived_book_id_strs.contains(&cloud_id));

    // Archived Target, Child, b1, b2, and cloud_id are all hidden from active projections.
    assert!(book_query.project_bookshelf().await.unwrap().is_empty());
    assert!(tag_query.project_bookshelf_tag_index().await.unwrap().is_empty());

    // ArchivedItems contains Target (with child_group_count=1, book_count=3), plus independent b_ind & g_ind (NOT Child, NOT b1/b2/cloud_id).
    let recycled = book_query.project_archived_items().await.unwrap();
    assert_eq!(recycled.len(), 3);
    assert!(recycled.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Group(g)
            if g.id == target_id
                && g.child_group_count == 1
                && g.book_count == 3
                && g.preview_books.len() == 3
                && g.preview_books[0].id == b1_id
                && g.preview_books[0].has_local_file
                && g.preview_books.iter().any(|p| p.id == b2_id && p.has_local_file)
                && g.preview_books.iter().any(|p| p.id == cloud_id && !p.has_local_file)
    )));
    assert!(recycled.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Group(g)
            if g.id == g_ind_id
                && g.child_group_count == 0
                && g.book_count == 0
                && g.preview_books.is_empty()
    )));
    assert!(recycled.iter().any(|item| matches!(
        item,
        ArchivedItemDto::Book(b) if b.book.id == b_ind_id
    )));

    // Standalone restore/purge on cascade-archived child group or books must fail with *ArchivedWith*.
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::Restore {
                id: child_id.clone(),
            })
            .await,
        Err(LibraryApplicationError::Group(GroupApplicationError::Domain(
            GroupDomainError::ArchivedWithParent
        )))
    ));
    assert!(matches!(
        group_cmd
            .execute(GroupCommand::PurgeArchived {
                ids: vec![child_id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Group(GroupApplicationError::Domain(
            GroupDomainError::ArchivedWithParent
        )))
    ));
    assert!(matches!(
        book_cmd
            .execute(BookCommand::Restore { id: b1_id.clone() })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::ArchivedWithGroup
        ))
    ));
    assert!(matches!(
        book_cmd
            .execute(BookCommand::PurgeArchived {
                ids: vec![b1_id.clone()],
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::ArchivedWithGroup
        ))
    ));

    // Dissolve Parent while Target is archived, then create a root group named "Target" so
    // restore_group falls back to root AND auto-suffixes to "Target (1)"!
    group_cmd
        .execute(GroupCommand::Dissolve {
            id: parent_id.clone(),
        })
        .await
        .unwrap();
    let colliding_root_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: colliding_root_id.clone(),
            name: "Target".into(),
            parent_id: None,
        })
        .await
        .unwrap();

    group_cmd
        .execute(GroupCommand::Restore {
            id: target_id.clone(),
        })
        .await
        .unwrap();

    let tree_after_restore = group_query.project_group_tree().await.unwrap();
    let restored_target = tree_after_restore
        .iter()
        .find(|n| n.group.id == target_id)
        .expect("Target restored to root");
    assert_eq!(restored_target.group.name, "Target (1)");
    assert_eq!(restored_target.group.parent_id, None);
    assert_eq!(restored_target.children.len(), 1);
    assert_eq!(restored_target.children[0].group.id, child_id);
    assert_eq!(
        tag_query.project_bookshelf_tag_index().await.unwrap().len(),
        1
    );

    // Move colliding_root_id away from test and check standalone move_books_to_group (idempotency + conflict + archived rejection).
    let b1_detail = book_query
        .project_book_detail(BookId::parse(&b1_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b1_detail.group_id.as_deref(), Some(target_id.as_str()));

    // Independent archived book b_ind was in Target; Target is now Active -> restoring b_ind restores into Target!
    book_cmd
        .execute(BookCommand::Restore {
            id: b_ind_id.clone(),
        })
        .await
        .unwrap();
    let b_ind_detail = book_query
        .project_book_detail(BookId::parse(&b_ind_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b_ind_detail.group_id.as_deref(), Some(target_id.as_str()));

    // Archive b_ind again, then archive Target again, then restore b_ind while Target is archived -> falls back to root!
    book_cmd
        .execute(BookCommand::Archive {
            ids: vec![b_ind_id.clone()],
        })
        .await
        .unwrap();
    group_cmd
        .execute(GroupCommand::Archive {
            id: target_id.clone(),
        })
        .await
        .unwrap();
    book_cmd
        .execute(BookCommand::Restore {
            id: b_ind_id.clone(),
        })
        .await
        .unwrap();
    let b_ind_fallback = book_query
        .project_book_detail(BookId::parse(&b_ind_id).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(b_ind_fallback.group_id, None);

    // Verify purge_archived_groups leaves independent archived g_ind intact with parent_id = None!
    let _ = sink.drain();
    group_cmd
        .execute(GroupCommand::PurgeArchived {
            ids: vec![target_id.clone()],
        })
        .await
        .unwrap();
    let purge_events = sink.drain();
    assert!(matches!(
        purge_events.as_slice(),
        [LibraryInvalidation::ArchivedGroupsPurged { book_ids, .. }] if book_ids.len() == 3
    ));

    // g_ind MUST survive purge of Target with parent_id = None, and Target/Child/b1/b2 are gone!
    let recycled_after_purge = book_query.project_archived_items().await.unwrap();
    assert_eq!(recycled_after_purge.len(), 1);
    let ArchivedItemDto::Group(ref surviving_g_ind) = recycled_after_purge[0] else {
        panic!("expected surviving independent archived group");
    };
    assert_eq!(surviving_g_ind.id, g_ind_id);
    assert_eq!(surviving_g_ind.parent_id, None);

    // Clean up g_ind and verify move_books_to_group batch conflict rollback & idempotency.
    let _ = sink.drain();
    group_cmd
        .execute(GroupCommand::PurgeArchived {
            ids: vec![g_ind_id],
        })
        .await
        .unwrap();
    let clean_purge_events = sink.drain();
    assert!(matches!(
        clean_purge_events.as_slice(),
        [LibraryInvalidation::ArchivedGroupsPurged { book_ids, .. }] if book_ids.is_empty()
    ));

    // Batch move_books_to_group: two books with same title in different groups cannot both move to colliding_root_id.
    let dup_a_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: dup_a_id.clone(),
            title: "Batch Title".into(),
            file_hash: epub_hash.clone(),
            group_id: None,
        })
        .await
        .unwrap();

    let extra_group_id = Uuid::now_v7().to_string();
    group_cmd
        .execute(GroupCommand::Create {
            id: extra_group_id.clone(),
            name: "Extra".into(),
            parent_id: None,
        })
        .await
        .unwrap();

    let dup_b_id = Uuid::now_v7().to_string();
    book_cmd
        .execute(BookCommand::Add {
            id: dup_b_id.clone(),
            title: "Batch Title".into(),
            file_hash: epub_hash.clone(),
            group_id: Some(extra_group_id.clone()),
        })
        .await
        .unwrap();

    assert!(matches!(
        book_cmd
            .execute(BookCommand::MoveToGroup {
                book_ids: vec![dup_a_id.clone(), dup_b_id.clone()],
                group_id: Some(colliding_root_id.clone()),
            })
            .await,
        Err(LibraryApplicationError::Book(
            BookApplicationError::TitleConflict
        ))
    ));
    // Verify neither book moved on rollback, and idempotent move succeeds cleanly.
    book_cmd
        .execute(BookCommand::MoveToGroup {
            book_ids: vec![dup_a_id.clone()],
            group_id: None,
        })
        .await
        .unwrap();
    let shelf_after = book_query.project_bookshelf().await.unwrap();
    assert_eq!(
        shelf_after.iter().find(|b| b.id == dup_a_id).unwrap().group_id,
        None
    );
    assert_eq!(
        shelf_after
            .iter()
            .find(|b| b.id == dup_b_id)
            .unwrap()
            .group_id
            .as_deref(),
        Some(extra_group_id.as_str())
    );
}
