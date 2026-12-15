mod annotations;
mod book_create_delete;
mod book_meta_move;
mod book_tag;
mod group_basic;
mod group_move;
mod group_resurrect;
mod name_split;
mod tag_basic;
mod tag_topo;

use shiro_protocol::{CommandEnvelope, LibraryCommand};

use crate::{AdjudicationOutcome, AttrHlcMap, CasLookup, DomainSliceSnapshot, TombstoneSet};

/// Rule G-6(2): Unified 5-tuple isomorphic pure adjudication entrypoint.
pub fn apply_command(
    snapshot: &DomainSliceSnapshot,
    attr_hlc: &AttrHlcMap,
    tombstones: &TombstoneSet,
    cas: &impl CasLookup,
    envelope: &CommandEnvelope,
) -> AdjudicationOutcome {
    let book_ctx = book_create_delete::BookCtx { snapshot, attr_hlc, tombstones, env: envelope };
    let group_ctx = group_basic::GroupCtx { snapshot, attr_hlc, tombstones, env: envelope };
    let tag_ctx = tag_basic::TagCtx { snapshot, attr_hlc, tombstones, env: envelope };
    let book_tag_ctx = book_tag::BookTagCtx { snapshot, attr_hlc, tombstones, env: envelope };
    let ann_ctx = annotations::AnnotationCtx { snapshot, attr_hlc, tombstones, env: envelope };
    match &envelope.command {
        LibraryCommand::AddBook { book_id, file_hash, book_type, file_size, page_count, title, group_id } => {
            let input = book_create_delete::AddBookInput {
                book_id: *book_id, file_hash: *file_hash, book_type: *book_type,
                file_size: *file_size, page_count: *page_count, title, group_id: *group_id,
            };
            book_create_delete::apply_add_book(book_ctx, cas, input)
        }
        LibraryCommand::SetBookTitle { book_id, title } => book_create_delete::apply_set_book_title(book_ctx, *book_id, title),
        LibraryCommand::SetBookMetadata { book_id, patch } => {
            book_meta_move::apply_set_book_metadata(book_ctx, *book_id, patch)
        }
        LibraryCommand::MoveBook { book_id, group_id } => {
            book_meta_move::apply_move_book(book_ctx, *book_id, *group_id)
        }
        LibraryCommand::ArchiveBook { book_id, archived } => book_create_delete::apply_archive_book(book_ctx, *book_id, *archived),
        LibraryCommand::DeleteBook { book_id } => book_create_delete::apply_delete_book(book_ctx, *book_id),
        LibraryCommand::CreateGroup { group_id, name, parent_id } => {
            group_basic::apply_create_group(group_ctx, *group_id, name, *parent_id)
        }
        LibraryCommand::RenameGroup { group_id, name } => group_basic::apply_rename_group(group_ctx, *group_id, name),
        LibraryCommand::ArchiveGroup { group_id, archived } => group_basic::apply_archive_group(group_ctx, *group_id, *archived),
        LibraryCommand::MoveGroup { group_id, parent_id } => {
            group_move::apply_move_group(snapshot, attr_hlc, tombstones, envelope, *group_id, *parent_id)
        }
        LibraryCommand::DeleteGroup { group_id } => group_basic::apply_delete_group(group_ctx, *group_id),
        LibraryCommand::CreateTag { tag_id, name, parent_id, color, value_rule } => {
            tag_basic::apply_create_tag(tag_ctx, *tag_id, name, *parent_id, color, value_rule)
        }
        LibraryCommand::RenameTag { tag_id, name } => {
            tag_basic::apply_rename_tag(tag_ctx, *tag_id, name)
        }
        LibraryCommand::RecolorTag { tag_id, color } => {
            tag_basic::apply_recolor_tag(tag_ctx, *tag_id, color)
        }
        LibraryCommand::MoveTag { tag_id, parent_id } => {
            tag_topo::apply_move_tag(tag_ctx, *tag_id, *parent_id)
        }
        LibraryCommand::DeleteTag { tag_id } => tag_topo::apply_delete_tag(tag_ctx, *tag_id),
        LibraryCommand::AttachBookTag { book_id, tag_id, value } => {
            book_tag::apply_attach_book_tag(book_tag_ctx, *book_id, *tag_id, value.as_ref())
        }
        LibraryCommand::DetachBookTag { book_id, tag_id } => {
            book_tag::apply_detach_book_tag(book_tag_ctx, *book_id, *tag_id)
        }
        LibraryCommand::AddBookmark { bookmark_id, book_id, locator, progression, label } => {
            let input = annotations::AddBookmarkInput {
                bookmark_id: *bookmark_id, book_id: *book_id, locator,
                progression: progression.as_ref(), label: label.as_ref(),
            };
            annotations::apply_add_bookmark(ann_ctx, input)
        }
        LibraryCommand::UpdateBookmarkLabel { book_id, bookmark_id, label } => {
            annotations::apply_update_bookmark_label(ann_ctx, *book_id, *bookmark_id, label.as_ref())
        }
        LibraryCommand::DeleteBookmark { book_id, bookmark_id } => {
            annotations::apply_delete_bookmark(ann_ctx, *book_id, *bookmark_id)
        }
        LibraryCommand::AddBookSpan { span_id, book_id, locator, progression, quote, appearance } => {
            let input = annotations::AddBookSpanInput {
                span_id: *span_id, book_id: *book_id, locator,
                progression: progression.as_ref(), quote, appearance,
            };
            annotations::apply_add_book_span(ann_ctx, input)
        }
        LibraryCommand::RestyleBookSpan { book_id, span_id, appearance } => {
            annotations::apply_restyle_book_span(ann_ctx, *book_id, *span_id, appearance)
        }
        LibraryCommand::DeleteBookSpan { book_id, span_id } => {
            annotations::apply_delete_book_span(ann_ctx, *book_id, *span_id)
        }
    }
}

#[cfg(test)]
mod round1_regression_tests {
    use std::collections::BTreeMap;

    use shiro_domain::{
        AnnotationId, ArchiveState, BookId, BookSnapshot, BookTitle, BookType, BookmarkId,
        BookmarkLocator, CommandId, ContentHash, DeviceId, DomainError, EntityRef, FileSize,
        GroupId, GroupName, GroupSnapshot, PageCount, PdfDestination, TagColor, TagId, TagName,
        TagSnapshot, TagValueRule, Timestamp,
    };
    use shiro_protocol::{
        AttrKey, CommandEnvelope, Hlc, LibraryCommand, RichGroupTombstone,
    };
    use uuid::Uuid;

    use crate::{
        AdjudicationOutcome, AttrHlcMap, CasLookup, DomainSliceSnapshot, ReconciliationKind,
        RejectionReason, TombstoneSet, apply_command,
    };

    struct MapCas(BTreeMap<ContentHash, (BookType, FileSize)>);
    impl CasLookup for MapCas {
        fn lookup(&self, hash: ContentHash) -> Option<(BookType, FileSize)> {
            self.0.get(&hash).copied()
        }
    }

    fn hlc(ms: u64, logical: u16, dev: u128) -> Hlc {
        Hlc::new(ms, logical, DeviceId::from_uuid(Uuid::from_u128(dev)))
    }

    fn ts(ms: i64) -> Timestamp {
        Timestamp::from_millis(ms)
    }

    fn env(id: u128, h: Hlc, cmd: LibraryCommand) -> CommandEnvelope {
        CommandEnvelope {
            command_id: CommandId::from_uuid(Uuid::from_u128(id)),
            hlc: h,
            occurred_at: ts(i64::try_from(h.wall_ms()).unwrap_or(0)),
            precondition_cmd_ids: Vec::new(),
            command: cmd,
        }
    }

    fn gname(s: &str) -> Result<GroupName, DomainError> {
        GroupName::parse(s.to_owned())
    }

    fn tname(s: &str) -> Result<TagName, DomainError> {
        TagName::parse(s.to_owned())
    }

    #[test]
    fn move_group_branch2_resurrected_u_min_preserves_bystander_and_acyclic_vacates_gid() -> Result<(), DomainError> {
        let cas = MapCas(BTreeMap::new());
        // Case 1: Branch 2 resurrected u_min must not collide with bystander under u_min.last_parent_id
        let ga = GroupId::from_uuid(Uuid::from_u128(1));
        let gb = GroupId::from_uuid(Uuid::from_u128(2));
        let gbys = GroupId::from_uuid(Uuid::from_u128(3));
        let mut snap = DomainSliceSnapshot::default();
        snap.groups.insert(ga, GroupSnapshot {
            id: ga, parent_id: None, name: gname("Alpha")?,
            archive_state: ArchiveState::Active, created_at: ts(1), updated_at: ts(1),
        });
        snap.groups.insert(gbys, GroupSnapshot {
            id: gbys, parent_id: Some(ga), name: gname("Child")?,
            archive_state: ArchiveState::Active, created_at: ts(2), updated_at: ts(2),
        });
        let mut attr = AttrHlcMap::default();
        attr.insert(AttrKey::GroupParent(ga), hlc(5, 0, 1));
        attr.insert(AttrKey::GroupName(ga), hlc(5, 0, 1));
        attr.insert(AttrKey::GroupParent(gb), hlc(10, 0, 1));
        attr.insert(AttrKey::GroupName(gb), hlc(10, 0, 1));
        attr.insert(AttrKey::GroupName(gbys), hlc(40, 0, 1));
        let mut tombs = TombstoneSet::default();
        tombs.rich_groups.insert(gb, RichGroupTombstone {
            group_id: gb, last_parent_id: Some(ga), last_name: gname("Child")?,
            last_archive_state: ArchiveState::Active, last_created_at: ts(1),
            last_updated_at: ts(1), deleted_hlc: hlc(20, 0, 1),
        });
        let out = apply_command(
            &snap, &attr, &tombs, &cas,
            &env(10, hlc(60, 0, 2), LibraryCommand::MoveGroup { group_id: ga, parent_id: Some(gb) }),
        );
        let AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::CycleBrokenByOldestEdge,
            effect: Some(eff),
        } = out else {
            return Err(DomainError::EmptyCollection);
        };
        if let Some(delta) = eff.slice_delta {
            snap.apply_mutation(&delta);
        }
        assert_eq!(snap.groups.get(&gb).map(|g| (g.parent_id, g.name.as_str())), Some((None, "Child")));
        assert_eq!(snap.groups.get(&gbys).map(|g| (g.parent_id, g.name.as_str())), Some((Some(ga), "Child")));
        assert_eq!(snap.groups.get(&ga).map(|g| (g.parent_id, g.name.as_str())), Some((Some(gb), "Alpha")));

        // Case 2: Acyclic move detaches gid from root BEFORE resurrecting ancestor at root with same name
        let g1 = GroupId::from_uuid(Uuid::from_u128(11));
        let g2 = GroupId::from_uuid(Uuid::from_u128(12));
        let mut snap2 = DomainSliceSnapshot::default();
        snap2.groups.insert(g1, GroupSnapshot {
            id: g1, parent_id: None, name: gname("Shared")?,
            archive_state: ArchiveState::Active, created_at: ts(1), updated_at: ts(1),
        });
        let mut attr2 = AttrHlcMap::default();
        attr2.insert(AttrKey::GroupName(g1), hlc(10, 0, 1));
        attr2.insert(AttrKey::GroupName(g2), hlc(20, 0, 1));
        let mut tombs2 = TombstoneSet::default();
        tombs2.rich_groups.insert(g2, RichGroupTombstone {
            group_id: g2, last_parent_id: None, last_name: gname("Shared")?,
            last_archive_state: ArchiveState::Active, last_created_at: ts(1),
            last_updated_at: ts(1), deleted_hlc: hlc(25, 0, 1),
        });
        let out2 = apply_command(
            &snap2, &attr2, &tombs2, &cas,
            &env(11, hlc(30, 0, 2), LibraryCommand::MoveGroup { group_id: g1, parent_id: Some(g2) }),
        );
        let AdjudicationOutcome::SemanticReconciliation {
            kind: ReconciliationKind::GroupResurrection,
            effect: Some(eff2),
        } = out2 else {
            return Err(DomainError::EmptyCollection);
        };
        if let Some(delta) = eff2.slice_delta {
            snap2.apply_mutation(&delta);
        }
        assert_eq!(snap2.groups.get(&g2).map(|g| (g.parent_id, g.name.as_str())), Some((None, "Shared")));
        assert_eq!(snap2.groups.get(&g1).map(|g| (g.parent_id, g.name.as_str())), Some((Some(g2), "Shared")));
        Ok(())
    }

    #[test]
    fn tag_split_with_missing_sibling_watermark_converges_across_orders() -> Result<(), DomainError> {
        let cas = MapCas(BTreeMap::new());
        let t_base = TagId::from_uuid(Uuid::from_u128(5));
        let t1 = TagId::from_uuid(Uuid::from_u128(1));
        let t9 = TagId::from_uuid(Uuid::from_u128(9));
        let color = TagColor::parse("#112233".to_owned())?;
        let mut base_snap = DomainSliceSnapshot::default();
        base_snap.tags.insert(t_base, TagSnapshot {
            id: t_base, parent_id: None, name: tname("Rust")?, color: color.clone(),
            value_rule: TagValueRule::FlagOnly, created_at: ts(1), updated_at: ts(1),
        });
        let c1 = env(1, hlc(100, 0, 1), LibraryCommand::CreateTag {
            tag_id: t1, name: tname("Rust")?, parent_id: None, color: color.clone(), value_rule: TagValueRule::FlagOnly,
        });
        let c2 = env(2, hlc(50, 0, 2), LibraryCommand::CreateTag {
            tag_id: t9, name: tname("Rust")?, parent_id: None, color, value_rule: TagValueRule::FlagOnly,
        });
        let run = |order: [&CommandEnvelope; 2]| {
            let mut s = base_snap.clone();
            let mut a = AttrHlcMap::default();
            let mut t = TombstoneSet::default();
            for cmd in order {
                match apply_command(&s, &a, &t, &cas, cmd) {
                    AdjudicationOutcome::OrthogonalMerge(eff)
                    | AdjudicationOutcome::SemanticReconciliation { effect: Some(eff), .. } => {
                        if let Some(d) = eff.slice_delta { s.apply_mutation(&d); }
                        a.apply_delta(&eff.hlc_delta);
                        t.apply_delta(&eff.tombstone_delta);
                    }
                    _ => {}
                }
            }
            s.tags.into_iter().map(|(k, v)| (k, v.name.into_inner())).collect::<BTreeMap<_, _>>()
        };
        assert_eq!(run([&c1, &c2]), run([&c2, &c1]));
        Ok(())
    }

    #[test]
    fn add_book_precedence_and_cross_book_tombstoned_annotation_pk() -> Result<(), DomainError> {
        let hash_a = ContentHash::from_bytes([1_u8; 32]);
        let hash_b = ContentHash::from_bytes([2_u8; 32]);
        let sz = FileSize::try_new(1024)?;
        let mut cas_map = BTreeMap::new();
        cas_map.insert(hash_a, (BookType::Pdf, sz));
        cas_map.insert(hash_b, (BookType::Pdf, sz));
        let cas = MapCas(cas_map);

        let b1 = BookId::from_uuid(Uuid::from_u128(1));
        let b2 = BookId::from_uuid(Uuid::from_u128(2));
        let g_missing = GroupId::from_uuid(Uuid::from_u128(99));

        // Purged book + unknown group => AlreadyExists(Book), not EntityNotFound(Group)
        let mut tombs = TombstoneSet::default();
        tombs.books.insert(b1, hlc(10, 0, 1));
        let out_purged = apply_command(
            &DomainSliceSnapshot::default(), &AttrHlcMap::default(), &tombs, &cas,
            &env(1, hlc(20, 0, 1), LibraryCommand::AddBook {
                book_id: b1, title: BookTitle::parse("T".to_owned())?, group_id: Some(g_missing),
                file_hash: hash_a, book_type: BookType::Pdf, file_size: sz, page_count: PageCount::new(10),
            }),
        );
        assert_eq!(out_purged, AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b1) }));

        // Live book with mismatched hash + unknown group => AlreadyExists(Book)
        let mut snap = DomainSliceSnapshot::default();
        snap.books.insert(b2, BookSnapshot {
            id: b2, group_id: None, file_hash: hash_a, book_type: BookType::Pdf, file_size: sz,
            page_count: PageCount::new(10), title: BookTitle::parse("T".to_owned())?,
            archive_state: ArchiveState::Active, created_at: ts(1), updated_at: ts(1),
        });
        let out_mismatch = apply_command(
            &snap, &AttrHlcMap::default(), &TombstoneSet::default(), &cas,
            &env(2, hlc(21, 0, 1), LibraryCommand::AddBook {
                book_id: b2, title: BookTitle::parse("T".to_owned())?, group_id: Some(g_missing),
                file_hash: hash_b, book_type: BookType::Pdf, file_size: sz, page_count: PageCount::new(10),
            }),
        );
        assert_eq!(out_mismatch, AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Book(b2) }));

        // Cross-book tombstoned BookmarkId reuse => AlreadyExists(Bookmark)
        let bm = BookmarkId::from_uuid(Uuid::from_u128(7));
        let mut tombs_ann = TombstoneSet::default();
        tombs_ann.annotations.insert((b1, AnnotationId::Bookmark(bm)), hlc(15, 0, 1));
        let out_bm = apply_command(
            &snap, &AttrHlcMap::default(), &tombs_ann, &cas,
            &env(3, hlc(22, 0, 1), LibraryCommand::AddBookmark {
                bookmark_id: bm, book_id: b2,
                locator: BookmarkLocator::Pdf { destination: PdfDestination::PageOnly { page_index: 0 } },
                progression: None, label: None,
            }),
        );
        assert_eq!(out_bm, AdjudicationOutcome::HardRejection(RejectionReason::AlreadyExists { entity: EntityRef::Bookmark(bm) }));
        Ok(())
    }
}
