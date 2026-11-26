//! Run from Plato's resource directory with and without `uncached-glyphs`.
//! epub-raster-profile BOOK.epub BYTE_OFFSET PAGE_COUNT
use std::time::Instant;
use plato_core::document::{open, Location};

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut doc = open(&args[1]).expect("EPUB open failed");
    let offset = args[2].parse::<usize>().expect("invalid byte offset");
    let page_count = args[3].parse::<usize>().expect("invalid page count");
    doc.layout(1264, 1680, 17.36567, 300);
    doc.set_margin_width(1, true);
    doc.set_line_height(1.1755);
    let mut location = doc.resolve_location(Location::Exact(offset)).expect("location failed");
    let variant = if cfg!(feature = "uncached-glyphs") { "uncached" } else { "cached" };
    println!("variant\tpage\tlocation\traster_ms\tchecksum");
    for page in 0..page_count {
        let started = Instant::now();
        let (pixmap, _) = doc.pixmap(Location::Exact(location), 1.0, 1).expect("page render failed");
        println!("{variant}\t{page}\t{location}\t{:.3}\t{:016x}",
            started.elapsed().as_secs_f64() * 1000.0, checksum(&pixmap.data));
        let Some(next) = doc.resolve_location(Location::Next(location)) else { break };
        location = next;
    }
}
