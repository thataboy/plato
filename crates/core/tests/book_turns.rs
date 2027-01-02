use plato_core::battery::FakeBattery;
use plato_core::context::Context;
use plato_core::device::CURRENT_DEVICE;
use plato_core::font::Fonts;
use plato_core::framebuffer::Pixmap;
use plato_core::frontlight::LightLevels;
use plato_core::geom::{CycleDir, Point};
use plato_core::gesture::GestureEvent;
use plato_core::library::Library;
use plato_core::settings::{LibraryMode, Settings, Theme};
use plato_core::view::{
    keyboard::Keyboard, reader::Reader, Bus, EntryId, Event, Hub, RenderQueue, View, ViewId,
};
use std::{fs, sync::mpsc, time::Duration};

fn send(reader: &mut Reader, context: &mut Context, hub: &Hub, event: Event) {
    reader.handle_event(
        &event,
        hub,
        &mut Bus::new(),
        &mut RenderQueue::new(),
        context,
    );
}

fn fixture(name: &str) -> (std::path::PathBuf, Context) {
    std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
    let dir = std::env::temp_dir().join(format!("plato-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::copy("contrib/unicode_test.epub", dir.join("book.epub")).unwrap();
    let library = Library::new(&dir, LibraryMode::Filesystem).unwrap();
    let ctx = Context::new(
        Box::new(Pixmap::new(1072, 1448, 1)),
        None,
        library,
        Settings::default(),
        Fonts::load().unwrap(),
        Box::new(FakeBattery::new()),
        Box::new(LightLevels::default()),
        Box::new(0u16),
    );
    (dir, ctx)
}

#[test]
fn turn_label_toggles_before_pagination_and_remembers_scope() {
    let (dir, mut ctx) = fixture("book-turns");
    let point = Point::new(1000, 1420);
    let tap = Event::Gesture(GestureEvent::Tap(point));
    let hold = Event::Gesture(GestureEvent::HoldFingerShort(point, 1));
    let book = |ctx: &Context| ctx.library.list(&dir, None, false).0.remove(0);
    let (hub, events) = mpsc::channel();
    assert!(!ctx.settings.reader.progress_bar.book_turns);
    let mut reader = Reader::new(ctx.fb.rect(), book(&ctx), &hub, &mut ctx).unwrap();
    // Change size using the batched theme path before the first count is ready.
    send(&mut reader, &mut ctx, &hub, events.recv().unwrap());
    ctx.settings.themes = vec![Theme {
        font_size: Some(13.0),
        ..Theme::default()
    }];
    send(
        &mut reader,
        &mut ctx,
        &hub,
        Event::Select(EntryId::ApplyTheme(0)),
    );
    // Stop before delivering the count, even on a fast machine.
    let mut finished = None;
    for event in events.try_iter() {
        if matches!(event, Event::PaginationFinished(..)) {
            finished = Some(event);
            break;
        }
        send(&mut reader, &mut ctx, &hub, event);
    }
    send(&mut reader, &mut ctx, &hub, tap.clone());
    send(&mut reader, &mut ctx, &hub, hold.clone());
    assert!(ctx.settings.reader.progress_bar.book_turns);
    send(&mut reader, &mut ctx, &hub, tap.clone());
    send(&mut reader, &mut ctx, &hub, hold.clone());
    assert!(!ctx.settings.reader.progress_bar.book_turns);
    send(&mut reader, &mut ctx, &hub, tap.clone());
    send(&mut reader, &mut ctx, &hub, Event::Page(CycleDir::Next));
    let mut pending = Pixmap::new(1072, 1448, 1);
    reader.render(&mut pending, ctx.fb.rect(), &mut ctx.fonts);
    // The original pass must survive navigation even without processing any new count requests.
    loop {
        let event = finished
            .take()
            .unwrap_or_else(|| events.recv_timeout(Duration::from_secs(10)).unwrap());
        assert!(!matches!(
            event,
            Event::Toggle(plato_core::view::ViewId::GoToPage)
        ));
        if matches!(event, Event::PaginationFinished(..)) {
            send(&mut reader, &mut ctx, &hub, event);
            break;
        }
    }
    let mut fb = Pixmap::new(1072, 1448, 1);
    reader.render(&mut fb, ctx.fb.rect(), &mut ctx.fonts);
    assert!(pending
        .data()
        .chunks_exact(1072)
        .zip(fb.data().chunks_exact(1072))
        .rev()
        .take(48)
        .any(|(before, after)| before[980..] != after[980..]));
    assert!(fb
        .data()
        .chunks_exact(1072)
        .rev()
        .take(48)
        .any(|row| row[980..].iter().any(|pixel| *pixel < 64)));
    send(&mut reader, &mut ctx, &hub, Event::Back);
    let saved = book(&ctx);
    assert_eq!(saved.reader.as_ref().unwrap().font_size, Some(13.0));
    assert_eq!(saved.reader.as_ref().unwrap().book_turns, Some(true));
    assert!(!ctx.settings.reader.progress_bar.book_turns);

    let (hub, events) = mpsc::channel();
    let mut reopened = Reader::new(ctx.fb.rect(), saved, &hub, &mut ctx).unwrap();
    send(&mut reopened, &mut ctx, &hub, events.recv().unwrap());
    send(&mut reopened, &mut ctx, &hub, hold);
    assert!(ctx.settings.reader.progress_bar.book_turns);
    send(&mut reopened, &mut ctx, &hub, Event::Back);
    assert_eq!(book(&ctx).reader.unwrap().book_turns, None);

    // A chapter override must also survive when book turns are the default.
    let (hub, events) = mpsc::channel();
    let mut reader = Reader::new(ctx.fb.rect(), book(&ctx), &hub, &mut ctx).unwrap();
    send(&mut reader, &mut ctx, &hub, events.recv().unwrap());
    send(&mut reader, &mut ctx, &hub, tap);
    send(&mut reader, &mut ctx, &hub, Event::Suspend);
    assert_eq!(book(&ctx).reader.unwrap().book_turns, Some(false));
    fs::remove_dir_all(dir).unwrap();
}

fn label(reader: &Reader, ctx: &mut Context) -> Vec<u8> {
    let mut fb = Pixmap::new(1072, 1448, 1);
    reader.render(&mut fb, ctx.fb.rect(), &mut ctx.fonts);
    fb.data()
        .chunks_exact(1072)
        .rev()
        .take(48)
        .flat_map(|row| row[980..].iter().copied())
        .collect()
}

#[test]
fn chapter_mode_previews_new_book_count_then_restores_chapter() {
    let (dir, mut ctx) = fixture("chapter-preview");
    ctx.settings.reader.progress_bar.vert_margin = 10;
    let tap = Event::Gesture(GestureEvent::Tap(Point::new(1000, 1420)));
    // A second tap slightly higher up still belongs to the counter.
    let higher = Point::new(1000, 1448 - i32::from(CURRENT_DEVICE.dpi) / 4);
    let book = |ctx: &Context| ctx.library.list(&dir, None, false).0.remove(0);
    for cold in [true, false] {
        let (hub, events) = mpsc::channel();
        let mut reader = Reader::new(ctx.fb.rect(), book(&ctx), &hub, &mut ctx).unwrap();
        if cold {
            loop {
                let event = events.recv_timeout(Duration::from_secs(10)).unwrap();
                let done = matches!(event, Event::PaginationFinished(..));
                send(&mut reader, &mut ctx, &hub, event);
                if done {
                    break;
                }
            }
        } else {
            for event in events.try_iter() {
                assert!(!matches!(
                    event,
                    Event::StartPagination(..) | Event::PaginationFinished(..)
                ));
                send(&mut reader, &mut ctx, &hub, event);
            }
        }
        let initial = label(&reader, &mut ctx);
        if cold {
            let start = std::time::Instant::now();
            loop {
                let event = events.recv_timeout(Duration::from_secs(11)).unwrap();
                let expired = matches!(event, Event::EndBookTurnsPreview(..));
                send(&mut reader, &mut ctx, &hub, event);
                if expired {
                    break;
                }
            }
            assert!(start.elapsed() >= Duration::from_millis(7700));
        }
        let chapter = label(&reader, &mut ctx);
        send(&mut reader, &mut ctx, &hub, tap.clone());
        let whole = label(&reader, &mut ctx);
        assert_ne!(whole, chapter);
        assert_eq!(&initial, if cold { &whole } else { &chapter });
        send(
            &mut reader,
            &mut ctx,
            &hub,
            Event::Gesture(GestureEvent::Tap(higher)),
        );
        assert!(!events
            .try_iter()
            .any(|e| matches!(e, Event::Toggle(ViewId::GoToPage))));
        assert_eq!(label(&reader, &mut ctx), chapter);
        send(&mut reader, &mut ctx, &hub, Event::Back);
        assert_eq!(book(&ctx).reader.unwrap().book_turns, None);
        assert!(!ctx.settings.reader.progress_bar.book_turns);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn corner_opens_numeric_keyboard_with_missing_preferred_layout() {
    let (dir, mut ctx) = fixture("missing-keyboard");
    ctx.settings.keyboard_layout = "Custom".into();
    ctx.load_keyboard_layouts();
    assert!(ctx.keyboard_layouts.contains_key("English"));
    ctx.keyboard_layouts.remove("Custom");
    let book = ctx.library.list(&dir, None, false).0.remove(0);
    let (hub, events) = mpsc::channel();
    let mut reader = Reader::new(ctx.fb.rect(), book, &hub, &mut ctx).unwrap();
    send(&mut reader, &mut ctx, &hub, events.recv().unwrap());
    let corner = Event::Gesture(GestureEvent::Tap(Point::new(1040, 1308)));
    send(&mut reader, &mut ctx, &hub, corner);
    for expected in [ViewId::GoToPage, ViewId::GoToPageInput] {
        let event = events
            .try_iter()
            .find(|e| match e {
                Event::Toggle(id) | Event::Focus(Some(id)) => *id == expected,
                _ => false,
            })
            .unwrap();
        send(&mut reader, &mut ctx, &hub, event);
    }
    assert!(reader.children().iter().any(|child| child.is::<Keyboard>()));
    assert_eq!(ctx.settings.keyboard_layout, "Custom");
    send(&mut reader, &mut ctx, &hub, Event::Back);

    // A missing keyboard directory should still allow typing and layout selection.
    ctx.keyboard_layouts.clear();
    let mut rect = ctx.fb.rect();
    let keyboard = Keyboard::new(&mut rect, false, &mut ctx);
    assert!(!keyboard.children().is_empty());
    assert!(ctx.keyboard_layouts.contains_key("English"));
    assert_eq!(ctx.settings.keyboard_layout, "Custom");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn whole_book_pass_reports_a_long_chapter_before_completion_with_zero_lookahead() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let (dir, mut ctx) = fixture("priority-chapter");
    let path = dir.join("book.epub");
    let mut archive = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let mut add = |name: &str, text: &str| {
        archive
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(text.as_bytes()).unwrap();
    };
    add(
        "META-INF/container.xml",
        r#"<container><rootfiles><rootfile full-path="book.opf"/></rootfiles></container>"#,
    );
    let mut manifest = String::from(r#"<item id="nav" href="nav.xhtml" properties="nav"/>"#);
    let mut spine = String::new();
    for i in 0..10 {
        manifest.push_str(&format!(r#"<item id="c{i}" href="{i}.xhtml"/>"#));
        spine.push_str(&format!(r#"<itemref idref="c{i}"/>"#));
        add(
            &format!("{i}.xhtml"),
            "<html><body><p>One page.</p></body></html>",
        );
    }
    add(
        "book.opf",
        &format!("<package><manifest>{manifest}</manifest><spine>{spine}</spine></package>"),
    );
    add(
        "nav.xhtml",
        r#"<html><body><nav epub:type="toc"><ol>
        <li><a href="0.xhtml">First</a></li><li><a href="7.xhtml">Second</a></li>
        </ol></nav></body></html>"#,
    );
    archive.finish().unwrap();

    assert!(ctx.settings.reader.idle_pagination);
    ctx.settings.reader.chapter_endpoint_lookahead_files = 0;
    let (hub, events) = mpsc::channel();
    let book = ctx.library.list(&dir, None, false).0.remove(0);
    let mut reader = Reader::new(ctx.fb.rect(), book, &hub, &mut ctx).unwrap();
    let initial = label(&reader, &mut ctx);
    let mut started = false;
    let mut reported = false;
    loop {
        let event = events.recv_timeout(Duration::from_secs(10)).unwrap();
        match &event {
            Event::StartPagination(..) => {
                assert!(!started);
                started = true;
            }
            Event::ChapterTurnsReady(_, _, _, turns) => {
                assert!(started && !reported);
                assert_eq!(*turns, Some(6));
                reported = true;
                send(&mut reader, &mut ctx, &hub, event);
                assert_ne!(label(&reader, &mut ctx), initial);
                continue;
            }
            Event::PaginationFinished(_, _, index) => {
                assert!(reported);
                assert_eq!(index.counts, vec![1; 10]);
                assert_eq!(index.chapters, Some(vec![0, 7]));
                send(&mut reader, &mut ctx, &hub, event);
                break;
            }
            _ => (),
        }
        send(&mut reader, &mut ctx, &hub, event);
    }
    send(&mut reader, &mut ctx, &hub, Event::Back);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn switching_back_to_builtin_serif_reuses_the_opening_layout_and_font() {
    use plato_core::document::{epub::EpubDocument, Document, Location};
    use plato_core::settings::DEFAULT_FONT_FAMILY;

    let (dir, _ctx) = fixture("builtin-serif");
    let mut doc = EpubDocument::new(dir.join("book.epub")).unwrap();
    doc.set_layout_cache_root(&dir);
    doc.layout(600, 800, 11.0, 300);
    let page = Location::Exact(doc.pages_count() - 1);
    let render = |doc: &mut EpubDocument| doc.pixmap(page.clone(), 1.0, 1).unwrap().0.data;
    let original = render(&mut doc);
    doc.flush_layout_cache();
    for _ in 0..200 {
        if fs::read_dir(dir.join(".layout-cache"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|d| {
                fs::read_dir(d.path())
                    .unwrap()
                    .flatten()
                    .any(|e| e.path().extension().is_some_and(|ext| ext == "zst"))
            })
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    doc.set_font_family("Noto Serif", "fonts");
    assert!(doc.pending_layout_bytes(page.clone(), &[], 0) > 0);
    assert!(render(&mut doc) != original);
    doc.set_font_family(DEFAULT_FONT_FAMILY, "fonts");
    assert_eq!(doc.pending_layout_bytes(page.clone(), &[], 0), 0);
    assert!(render(&mut doc) == original);
    fs::remove_dir_all(dir).unwrap();
}
