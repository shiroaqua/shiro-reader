#![cfg(test)]

mod common;

use std::collections::BTreeSet;

use common::{
    book_id, default_cfg, driver_cfg, fsize, gname, group_id, hash_b, hlc, quote,
    span_id, tag_id, tcolor, title, tname, ts, yellow_appearance,
};
use shiro_client_engine::{WorkspaceHandle, db::query_book_spans};
use shiro_domain::{
    AnnotationId, ArchiveState, BookSnapshot, BookSpanSnapshot, BookType, GroupSnapshot,
    HighlightLocator, NormalizedRect, PageCount, PdfPageRects, PdfSelectionTarget, SectionKey,
    TagSnapshot, TagValueRule,
};
use shiro_sync_kernel::{
    AttrClearScope, AttrKey, DomainSliceSnapshot, Footprint, HlcDelta, RichGroupTombstone,
    SliceMutation, StateSliceId, StateTransitionEffect, TagTombstone, Tombstone, TombstoneDelta,
};
use tempfile::tempdir;

fn pdf_hl_loc(pages: &[u32]) -> HighlightLocator {
    let rect = NormalizedRect::try_new(0.1, 0.1, 0.5, 0.2).unwrap();
    HighlightLocator::Pdf {
        selection: PdfSelectionTarget {
            pages: pages
                .iter()
                .map(|&page_index| PdfPageRects {
                    page_index,
                    rects: vec![rect],
                })
                .collect(),
        },
    }
}

#[tokio::test]
async fn four_phase_persists_span_sections_hlc_delta_tombstone_delta_and_slice_loaders() {
    let dir = tempdir().unwrap();
    let mut ws = WorkspaceHandle::open_local(dir.path(), &driver_cfg()).await.unwrap();
    let cfg = default_cfg();

    let (g1, g_resurrect, b1, b_del, t1, t_del, sp1, sp_del) = (
        group_id(50), group_id(51), book_id(50), book_id(51),
        tag_id(50), tag_id(51), span_id(50), span_id(51),
    );
    let p1 = SectionKey::Pdf(1);
    let p2 = SectionKey::Pdf(2);
    let p3 = SectionKey::Pdf(3);

    // Step 1: Seed initial state with groups, books (b1 is PDF for legitimate multi-page span sections),
    // tags, spans, HLC watermarks, and a RichGroup tombstone.
    let mut before = DomainSliceSnapshot::default();
    let seed_mut = SliceMutation {
        upsert_groups: vec![GroupSnapshot {
            id: g1, parent_id: None, name: gname("Primary"),
            archive_state: ArchiveState::Active, created_at: ts(1_000), updated_at: ts(1_000),
        }],
        upsert_books: vec![
            BookSnapshot {
                id: b1, group_id: Some(g1), file_hash: hash_b(50), book_type: BookType::Pdf,
                file_size: fsize(2048), page_count: PageCount::new(80), title: title("MainBook"),
                archive_state: ArchiveState::Active, created_at: ts(1_000), updated_at: ts(1_000),
            },
            BookSnapshot {
                id: b_del, group_id: None, file_hash: hash_b(51), book_type: BookType::Epub,
                file_size: fsize(1024), page_count: PageCount::new(40), title: title("ToDelete"),
                archive_state: ArchiveState::Active, created_at: ts(1_000), updated_at: ts(1_000),
            },
        ],
        upsert_tags: vec![
            TagSnapshot {
                id: t1, parent_id: None, name: tname("KeepTag"), color: tcolor("#112233"),
                value_rule: TagValueRule::FlagOnly, created_at: ts(1_000), updated_at: ts(1_000),
            },
            TagSnapshot {
                id: t_del, parent_id: None, name: tname("DropTag"), color: tcolor("#332211"),
                value_rule: TagValueRule::FlagOnly, created_at: ts(1_000), updated_at: ts(1_000),
            },
        ],
        upsert_spans: vec![
            BookSpanSnapshot {
                id: sp1, book_id: b1, locator: pdf_hl_loc(&[1, 2]),
                progression: None, quote: quote("Initial quote"), appearance: yellow_appearance(),
                section_keys: vec![p1.clone(), p2.clone()], created_at: ts(1_000), updated_at: ts(1_000),
            },
            BookSpanSnapshot {
                id: sp_del, book_id: b1, locator: pdf_hl_loc(&[2]),
                progression: None, quote: quote("Transient quote"), appearance: yellow_appearance(),
                section_keys: vec![p2.clone()], created_at: ts(1_000), updated_at: ts(1_000),
            },
        ],
        ..Default::default()
    };
    let seed_effect = StateTransitionEffect {
        slice_delta: Some(seed_mut.clone()),
        hlc_delta: HlcDelta {
            upserted: vec![
                (AttrKey::BookCreate(b1), hlc(1_000, 0, 1)),
                (AttrKey::BookTitle(b1), hlc(1_000, 1, 1)),
                (AttrKey::BookCreate(b_del), hlc(1_000, 2, 1)),
                (AttrKey::TagName(t_del), hlc(1_000, 3, 1)),
                (AttrKey::BookTagVal { book_id: b1, tag_id: t_del }, hlc(1_000, 4, 1)),
                (AttrKey::SpanCreate { book_id: b1, span_id: sp1 }, hlc(1_000, 5, 1)),
                (AttrKey::SpanCreate { book_id: b1, span_id: sp_del }, hlc(1_000, 6, 1)),
            ],
            cleared_scopes: vec![],
        },
        tombstone_delta: TombstoneDelta {
            upserted: vec![Tombstone::RichGroup(RichGroupTombstone {
                group_id: g_resurrect, deleted_hlc: hlc(900, 0, 1), last_name: gname("Phoenix"),
                last_parent_id: None, last_created_at: ts(500), last_updated_at: ts(800),
                last_archive_state: ArchiveState::Active,
            })],
            removed_rich_groups: vec![],
        },
    };
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        tx.work_write().apply_work_slice_mutation_four_phase(&before, &seed_effect, &cfg).await.unwrap();
        tx.commit().await.unwrap();
    }
    before.apply_mutation(&seed_mut);

    // Step 2: Mutate span section_keys (drop page 1, keep page 2, add page 3), delete sp_del/b_del/t_del,
    // clear HLC scopes (TagOwnAttrs preserves BookTagVal!), resurrect g_resurrect (remove rich group tombstone),
    // and insert Book + Tag tombstones.
    let step2_mut = SliceMutation {
        upsert_groups: vec![GroupSnapshot {
            id: g_resurrect, parent_id: None, name: gname("Phoenix"),
            archive_state: ArchiveState::Active, created_at: ts(500), updated_at: ts(2_000),
        }],
        upsert_spans: vec![BookSpanSnapshot {
            id: sp1, book_id: b1, locator: pdf_hl_loc(&[2, 3]),
            progression: None, quote: quote("Initial quote"), appearance: yellow_appearance(),
            section_keys: vec![p2.clone(), p3.clone()], created_at: ts(1_000), updated_at: ts(2_000),
        }],
        delete_spans: vec![sp_del],
        delete_books: vec![b_del],
        delete_tags: vec![t_del],
        ..Default::default()
    };
    let step2_effect = StateTransitionEffect {
        slice_delta: Some(step2_mut),
        hlc_delta: HlcDelta {
            upserted: vec![
                (AttrKey::BookTitle(b1), hlc(2_000, 0, 1)),
                (AttrKey::GroupName(g_resurrect), hlc(2_000, 1, 1)),
            ],
            cleared_scopes: vec![
                AttrClearScope::BookSlice(b_del),
                AttrClearScope::TagOwnAttrs(t_del),
                AttrClearScope::Annotation { book_id: b1, annotation_id: AnnotationId::Span(sp_del) },
            ],
        },
        tombstone_delta: TombstoneDelta {
            upserted: vec![
                Tombstone::Book { book_id: b_del, deleted_hlc: hlc(2_000, 2, 1) },
                Tombstone::Tag(TagTombstone { tag_id: t_del, deleted_hlc: hlc(2_000, 3, 1), last_parent_id: None }),
            ],
            removed_rich_groups: vec![g_resurrect],
        },
    };
    {
        let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
        tx.work_write().apply_work_slice_mutation_four_phase(&before, &step2_effect, &cfg).await.unwrap();
        tx.commit().await.unwrap();
    }

    // Verify derived book_span_sections via read pool projection.
    let spans = query_book_spans(ws.read_pool(), b1).await.unwrap();
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].id, sp1);
    assert_eq!(spans[0].section_keys, vec![p2.clone(), p3.clone()]);

    // Verify work_write loaders (`load_work_slice`, `load_work_book_directory`, `load_work_group_tree`, `load_work_tag_tree`)
    // and confirm base_read loaders remain isolated/empty on Write Path A.
    let mut tx = ws.write_db_mut().begin_local_write_tx().await.unwrap();
    let fp = Footprint {
        slices: BTreeSet::from([
            StateSliceId::GroupTree, StateSliceId::TagTree,
            StateSliceId::BookSlice(b1), StateSliceId::BookSlice(b_del),
        ]),
    };
    let (slice, hlcs, tombs) = tx.work_write().load_work_slice(&fp, &cfg).await.unwrap();
    assert!(slice.groups.contains_key(&g1) && slice.groups.contains_key(&g_resurrect));
    assert!(slice.books.contains_key(&b1) && !slice.books.contains_key(&b_del));
    assert!(slice.tags.contains_key(&t1) && !slice.tags.contains_key(&t_del));
    assert_eq!(slice.spans.get(&sp1).unwrap().section_keys, vec![p2, p3]);
    assert!(!slice.spans.contains_key(&sp_del));

    // HlcDelta assertions: updated, cleared scopes removed, BookTagVal preserved despite TagOwnAttrs clear!
    assert_eq!(hlcs.get(AttrKey::BookTitle(b1)), Some(hlc(2_000, 0, 1)));
    assert_eq!(hlcs.get(AttrKey::GroupName(g_resurrect)), Some(hlc(2_000, 1, 1)));
    assert_eq!(hlcs.get(AttrKey::BookCreate(b_del)), None);
    assert_eq!(hlcs.get(AttrKey::TagName(t_del)), None);
    assert_eq!(hlcs.get(AttrKey::SpanCreate { book_id: b1, span_id: sp_del }), None);
    assert_eq!(hlcs.get(AttrKey::BookTagVal { book_id: b1, tag_id: t_del }), Some(hlc(1_000, 4, 1)));

    // TombstoneDelta assertions: resurrected rich group removed; book & tag tombstones persisted.
    assert!(!tombs.rich_groups.contains_key(&g_resurrect));
    assert_eq!(tombs.books.get(&b_del), Some(&hlc(2_000, 2, 1)));
    assert_eq!(tombs.tags.get(&t_del).unwrap().deleted_hlc, hlc(2_000, 3, 1));

    // Direct work tree & directory loaders.
    let work_dir = tx.work_write().load_work_book_directory().await.unwrap();
    assert_eq!(work_dir.len(), 1);
    assert_eq!(work_dir.get(&b1), Some(&(Some(g1), title("MainBook"))));
    let work_groups = tx.work_write().load_work_group_tree().await.unwrap();
    assert_eq!(work_groups.len(), 2);
    let work_tags = tx.work_write().load_work_tag_tree().await.unwrap();
    assert_eq!(work_tags.len(), 1);
    assert_eq!(work_tags[0].id, t1);

    // Base read loaders must stay completely untouched by Write Path A.
    assert!(tx.base_read().load_base_book_directory().await.unwrap().is_empty());
    assert!(tx.base_read().load_base_group_tree().await.unwrap().is_empty());
    assert!(tx.base_read().load_base_tag_tree().await.unwrap().is_empty());
    tx.commit().await.unwrap();
}
