//! Concrete library model families expanded from `define_library_table_family!`:
//! - `base_models`: client base-state tables (`base_*`)
//! - `work_models`: client working-projection tables (`work_*`)
//! - `proj_models`: server projection tables (unprefixed names)

crate::define_library_table_family! {
    mod base_models {
        books: "base_books",
        book_metadata: "base_book_metadata",
        book_groups: "base_book_groups",
        tag_definitions: "base_tag_definitions",
        book_tags: "base_book_tags",
        book_bookmarks: "base_book_bookmarks",
        book_spans: "base_book_spans",
        book_span_sections: "base_book_span_sections",
        attr_hlc: "base_attr_hlc",
        tombstones: "base_tombstones",
    }
}

crate::define_library_table_family! {
    mod work_models {
        books: "work_books",
        book_metadata: "work_book_metadata",
        book_groups: "work_book_groups",
        tag_definitions: "work_tag_definitions",
        book_tags: "work_book_tags",
        book_bookmarks: "work_book_bookmarks",
        book_spans: "work_book_spans",
        book_span_sections: "work_book_span_sections",
        attr_hlc: "work_attr_hlc",
        tombstones: "work_tombstones",
    }
}

crate::define_library_table_family! {
    mod proj_models {
        books: "books",
        book_metadata: "book_metadata",
        book_groups: "book_groups",
        tag_definitions: "tag_definitions",
        book_tags: "book_tags",
        book_bookmarks: "book_bookmarks",
        book_spans: "book_spans",
        book_span_sections: "book_span_sections",
        attr_hlc: "attr_hlc",
        tombstones: "tombstones",
    }
}

#[cfg(test)]
mod tests {
    use super::{base_models, proj_models, work_models};
    use crate::MAX_COLS_PER_MODEL;

    macro_rules! assert_family_models {
        ($family:ident) => {
            let _ = $family::BookRecord::all;
            let _ = $family::BookMetadataRecord::all;
            let _ = $family::BookGroupRecord::all;
            let _ = $family::TagDefinitionRecord::all;
            let _ = $family::BookTagRecord::all;
            let _ = $family::BookBookmarkRecord::all;
            let _ = |book_id: crate::scalars::DbBookId,
                     locator: crate::scalars::DbBookmarkLocator| {
                $family::BookBookmarkRecord::filter_by_book_id_and_locator(book_id, locator)
            };
            let _ = $family::BookSpanRecord::all;
            let _ = $family::BookSpanSectionRecord::all;
            let _ = $family::AttrHlcRecord::all;
            let _ = $family::TombstoneRecord::all;
        };
    }

    #[test]
    fn max_cols_and_all_three_families_compile_as_models() {
        assert_eq!(MAX_COLS_PER_MODEL.get(), 12);
        assert_family_models!(base_models);
        assert_family_models!(work_models);
        assert_family_models!(proj_models);
    }
}
