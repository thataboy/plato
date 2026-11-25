//! Compare identical profiled builds with and without `uncached-shaping`.
//! Run from Plato's resource directory: epub-layout-profile CASES.json [ROUNDS]
use std::{collections::HashMap, fs, sync::{Arc, Mutex}, sync::atomic::{AtomicU64, Ordering}, time::{Duration, Instant}};
use plato_core::{document::{open, Location}, serde::Deserialize};
use tracing::{Event, Metadata, Subscriber, span::{self, Attributes, Record}};

#[derive(Deserialize)]
struct Case { name: String, book: String, member: String }

#[derive(Clone, Copy, Default)]
struct Stat { calls: u64, elapsed: Duration }

#[derive(Clone)]
struct Collector { inner: Arc<Inner> }
struct Inner {
    next: AtomicU64,
    spans: Mutex<HashMap<u64, (&'static str, Option<Instant>)>>,
    stats: Mutex<HashMap<&'static str, Stat>>,
}

impl Collector {
    fn new() -> Self {
        Self { inner: Arc::new(Inner {
            next: AtomicU64::new(1), spans: Mutex::new(HashMap::new()),
            stats: Mutex::new(HashMap::new()),
        }) }
    }
    fn snapshot(&self) -> HashMap<&'static str, Stat> {
        self.inner.stats.lock().unwrap().clone()
    }
}

impl Subscriber for Collector {
    fn enabled(&self, _: &Metadata<'_>) -> bool { true }
    fn new_span(&self, attributes: &Attributes<'_>) -> span::Id {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        self.inner.spans.lock().unwrap().insert(id, (attributes.metadata().name(), None));
        span::Id::from_u64(id)
    }
    fn record(&self, _: &span::Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, _: &Event<'_>) {}
    fn enter(&self, id: &span::Id) {
        if let Some((_, start)) = self.inner.spans.lock().unwrap().get_mut(&id.into_u64()) {
            *start = Some(Instant::now());
        }
    }
    fn exit(&self, id: &span::Id) {
        let result = self.inner.spans.lock().unwrap().get_mut(&id.into_u64())
            .and_then(|(name, start)| start.take().map(|time| (*name, time.elapsed())));
        if let Some((name, elapsed)) = result {
            let mut stats = self.inner.stats.lock().unwrap();
            let stat = stats.entry(name).or_default();
            stat.calls += 1;
            stat.elapsed += elapsed;
        }
    }
    fn try_close(&self, id: span::Id) -> bool {
        self.inner.spans.lock().unwrap().remove(&id.into_u64());
        true
    }
}

fn difference(after: &HashMap<&'static str, Stat>, before: &HashMap<&'static str, Stat>, name: &'static str) -> Stat {
    let a = after.get(name).copied().unwrap_or_default();
    let b = before.get(name).copied().unwrap_or_default();
    Stat { calls: a.calls - b.calls, elapsed: a.elapsed - b.elapsed }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cases: Vec<Case> = serde_json::from_slice(&fs::read(&args[1]).unwrap()).unwrap();
    let rounds = args.get(2).map(|s| s.parse::<usize>().unwrap()).unwrap_or(5);
    let collector = Collector::new();
    tracing::subscriber::set_global_default(collector.clone()).unwrap();
    let variant = if cfg!(feature = "uncached-shaping") { "uncached" } else { "cached" };
    println!("case\tvariant\tround\ttotal_ms\tspine_ms\tengine_ms\tplan_ms\tplan_calls\tshape_ms\tshape_calls\titems_ms\tplace_ms\thyphen_ms\tcleanup_ms");
    for case in cases {
        for round in 0..rounds {
            let mut doc = open(&case.book).expect("EPUB open failed");
            doc.layout(1264, 1680, 17.36567, 300);
            doc.set_margin_width(1, true);
            doc.set_line_height(1.1755);
            let before = collector.snapshot();
            let start = Instant::now();
            doc.resolve_location(Location::Uri(case.member.clone())).expect("location failed");
            let total = start.elapsed().as_secs_f64() * 1000.0;
            let after = collector.snapshot();
            let stat = |name| difference(&after, &before, name);
            let ms = |name| stat(name).elapsed.as_secs_f64() * 1000.0;
            println!("{}\t{}\t{}\t{total:.3}\t{:.3}\t{:.3}\t{:.3}\t{}\t{:.3}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
                case.name, variant, round, ms("epub_spine_layout"), ms("html_engine_layout"),
                ms("font_plan"), stat("font_plan").calls, ms("font_shape"), stat("font_shape").calls,
                ms("paragraph_items"), ms("place_paragraphs"), ms("hyphenation"), ms("hyphenation_cleanup"));
        }
    }
}
