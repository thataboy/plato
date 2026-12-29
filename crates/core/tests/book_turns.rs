use plato_core::battery::FakeBattery;
use plato_core::context::Context;
use plato_core::font::Fonts;
use plato_core::framebuffer::Pixmap;
use plato_core::frontlight::LightLevels;
use plato_core::geom::{CycleDir, Point};
use plato_core::gesture::GestureEvent;
use plato_core::library::Library;
use plato_core::settings::{LibraryMode, Settings, Theme};
use plato_core::view::{reader::Reader, Bus, EntryId, Event, Hub, RenderQueue, View};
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

#[test]
fn turn_label_toggles_before_pagination_and_remembers_scope() {
    std::env::set_current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).unwrap();
    let dir = std::env::temp_dir().join(format!("plato-book-turns-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::copy("contrib/unicode_test.epub", dir.join("book.epub")).unwrap();
    let library = Library::new(&dir, LibraryMode::Filesystem).unwrap();
    let mut ctx = Context::new(
        Box::new(Pixmap::new(1072, 1448, 1)),
        None,
        library,
        Settings::default(),
        Fonts::load().unwrap(),
        Box::new(FakeBattery::new()),
        Box::new(LightLevels::default()),
        Box::new(0u16),
    );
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
    for event in events.try_iter() {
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
        let event = events.recv_timeout(Duration::from_secs(10)).unwrap();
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
