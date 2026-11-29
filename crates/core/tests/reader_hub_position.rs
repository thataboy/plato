// Nested so that `cargo test -p plato-core reader_hub::epub` selects these tests.
mod reader_hub {
    mod epub {
        use plato_core::document::epub::EpubDocument;
        use plato_core::document::{Document, Location, TextLocation};
        use plato_core::reader_hub::adapters::epub::{to_native, to_protocol};
        use plato_core::reader_hub::domain::types::Position;
        use plato_core::settings::DEFAULT_FONT_SIZE;

        const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reader_hub/article.epub");

        // Laid out like a Kobo Libra H2O at Plato's default font size.
        fn open() -> EpubDocument {
            // Fonts and CSS are resolved relative to Plato's working directory.
            std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
            let mut doc = EpubDocument::new(FIXTURE).unwrap();
            doc.layout(1264, 1680, DEFAULT_FONT_SIZE, 300);
            doc
        }

        fn page_starts(doc: &mut EpubDocument) -> Vec<usize> {
            let mut starts = vec![doc.resolve_location(Location::Exact(0)).unwrap()];
            while let Some(next) = doc.resolve_location(Location::Next(*starts.last().unwrap())) {
                starts.push(next);
            }
            starts
        }

        fn word_offsets(doc: &mut EpubDocument, page: usize) -> Vec<usize> {
            doc.words(Location::Exact(page)).unwrap().0.into_iter()
               .map(|w| match w.location { TextLocation::Dynamic(o) => o, TextLocation::Static(..) => unreachable!() })
               .collect()
        }

        #[test]
        fn start_is_zero() {
            let mut doc = open();
            let first = word_offsets(&mut doc, 0)[0];
            let pos = to_protocol(&mut doc, "v1", first).unwrap();
            assert_eq!(pos, Position { format: 1, file: "v1".into(), spine: 0, fraction: 0.0, approximate: true });
        }

        #[test]
        fn end_is_one() {
            let mut doc = open();
            let last_page = *page_starts(&mut doc).last().unwrap();
            let last = *word_offsets(&mut doc, last_page).last().unwrap();
            let pos = to_protocol(&mut doc, "v1", last).unwrap();
            assert!(pos.fraction >= 0.99 && pos.fraction <= 1.0, "{}", pos.fraction);
        }

        #[test]
        fn fraction_is_monotonic() {
            let mut doc = open();
            let mut previous = 0.0;
            for offset in (0..doc.pages_count()).step_by(97) {
                let fraction = to_protocol(&mut doc, "v1", offset).unwrap().fraction;
                assert!(fraction >= previous, "offset {offset}: {fraction} < {previous}");
                previous = fraction;
            }
            assert!(previous > 0.9);
        }

        #[test]
        fn round_trip_lands_on_same_page() {
            let mut doc = open();
            let starts = page_starts(&mut doc);
            assert!(starts.len() >= 5, "only {} pages", starts.len());
            let step = (starts.len() / 10).max(1);
            for (i, &start) in starts.iter().enumerate().step_by(step).take(10) {
                let end = starts.get(i + 1).copied().unwrap_or(doc.pages_count());
                for offset in [start, start + (end - start) / 2] {
                    let pos = to_protocol(&mut doc, "v1", offset).unwrap();
                    let back = to_native(&mut doc, &pos).unwrap();
                    assert_eq!(doc.resolve_location(Location::Exact(back)), Some(start),
                               "page {i}: {offset} -> {} -> {back}", pos.fraction);
                }
            }
        }

        #[test]
        fn out_of_range_spine_is_none() {
            let mut doc = open();
            let pos = Position { format: 1, file: "v1".into(), spine: 1, fraction: 0.5, approximate: true };
            assert_eq!(to_native(&mut doc, &pos), None);
            let other_format = Position { format: 2, spine: 0, ..pos };
            assert_eq!(to_native(&mut doc, &other_format), None);
            let size = doc.pages_count();
            assert_eq!(to_protocol(&mut doc, "v1", size), None);
        }
    }
}
