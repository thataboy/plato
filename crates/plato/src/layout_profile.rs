//! Feature-gated layout timing for the main reader. The launcher writes stderr
//! to info.log, so each completed spine produces one compact report there.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    thread::ThreadId,
    time::{Duration, Instant},
};
use tracing::{
    field::{Field, Visit},
    span::{self, Attributes, Record},
    Event, Metadata, Subscriber,
};

#[derive(Default)]
struct Stat {
    calls: u64,
    elapsed: Duration,
}
struct Span {
    name: &'static str,
    path: String,
    started: Option<Instant>,
}
#[derive(Default)]
struct State {
    spans: HashMap<u64, Span>,
    active: HashMap<ThreadId, Vec<u64>>,
    spine_stats: HashMap<u64, HashMap<&'static str, Stat>>,
}
struct Collector {
    next: AtomicU64,
    state: Mutex<State>,
}

#[derive(Default)]
struct PathVisitor(String);
impl Visit for PathVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "path" {
            self.0 = format!("{value:?}");
        }
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "path" {
            self.0 = value.to_string();
        }
    }
}

impl Subscriber for Collector {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.is_span()
            && matches!(
                metadata.name(),
                "epub_spine_layout"
                    | "html_engine_layout"
                    | "font_plan"
                    | "font_shape"
                    | "paragraph_items"
                    | "place_paragraphs"
                    | "hyphenation"
                    | "hyphenation_cleanup"
            )
    }
    fn new_span(&self, attrs: &Attributes<'_>) -> span::Id {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut path = PathVisitor::default();
        attrs.record(&mut path);
        let mut state = self.state.lock().unwrap();
        state.spans.insert(
            id,
            Span {
                name: attrs.metadata().name(),
                path: path.0,
                started: None,
            },
        );
        if attrs.metadata().name() == "epub_spine_layout" {
            state.spine_stats.insert(id, HashMap::new());
        }
        span::Id::from_u64(id)
    }
    fn record(&self, _: &span::Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, _: &Event<'_>) {}
    fn enter(&self, id: &span::Id) {
        let mut state = self.state.lock().unwrap();
        if let Some(span) = state.spans.get_mut(&id.into_u64()) {
            span.started = Some(Instant::now());
        }
        state
            .active
            .entry(std::thread::current().id())
            .or_default()
            .push(id.into_u64());
    }
    fn exit(&self, id: &span::Id) {
        let report = {
            let mut state = self.state.lock().unwrap();
            let thread = std::thread::current().id();
            if state.active.entry(thread).or_default().pop() != Some(id.into_u64()) {
                return;
            }
            let (name, elapsed) = match state.spans.get_mut(&id.into_u64()) {
                Some(span) => (
                    span.name,
                    span.started.take().map(|t| t.elapsed()).unwrap_or_default(),
                ),
                None => return,
            };
            let spine_id = if name == "epub_spine_layout" {
                Some(id.into_u64())
            } else {
                state.active.get(&thread).and_then(|stack| {
                    stack
                        .iter()
                        .rev()
                        .copied()
                        .find(|id| state.spine_stats.contains_key(id))
                })
            };
            if let Some(spine_id) = spine_id {
                let stats = state.spine_stats.get_mut(&spine_id).unwrap();
                let stat = stats.entry(name).or_default();
                stat.calls += 1;
                stat.elapsed += elapsed;
            }
            if name == "epub_spine_layout" {
                let path = state.spans.get(&id.into_u64()).unwrap().path.clone();
                Some((
                    thread,
                    path,
                    state.spine_stats.remove(&id.into_u64()).unwrap(),
                ))
            } else {
                None
            }
        };
        if let Some((thread, path, stats)) = report {
            let get = |name| {
                stats
                    .get(name)
                    .map(|s| (s.elapsed.as_secs_f64() * 1000.0, s.calls))
                    .unwrap_or((0.0, 0))
            };
            eprintln!("LAYOUT_PROFILE variant={} thread={thread:?} path={path:?} spine_ms={:.2} engine_ms={:.2} plan_ms={:.2} plan_calls={} shape_ms={:.2} shape_calls={} items_ms={:.2} place_ms={:.2} hyphen_ms={:.2} cleanup_ms={:.2}",
                if cfg!(feature = "uncached-shaping") { "uncached" } else { "cached" },
                get("epub_spine_layout").0, get("html_engine_layout").0,
                get("font_plan").0, get("font_plan").1, get("font_shape").0, get("font_shape").1,
                get("paragraph_items").0, get("place_paragraphs").0,
                get("hyphenation").0, get("hyphenation_cleanup").0);
        }
    }
    fn try_close(&self, id: span::Id) -> bool {
        self.state.lock().unwrap().spans.remove(&id.into_u64());
        true
    }
}

pub fn install() {
    tracing::subscriber::set_global_default(Collector {
        next: AtomicU64::new(1),
        state: Mutex::new(State::default()),
    })
    .expect("install layout profiler");
    eprintln!(
        "LAYOUT_PROFILE enabled variant={}",
        if cfg!(feature = "uncached-shaping") {
            "uncached"
        } else {
            "cached"
        }
    );
}
