//! Diagnostic only: run from Plato's resource directory; arguments are a JSON
//! case manifest and scratch directory on the same filesystem as the EPUBs.
use std::{fs::{self, File}, io::Read, path::Path, time::Instant};
use plato_core::{document::{open, Location}, serde::Deserialize};
use zip::ZipArchive;

#[derive(Deserialize)]
struct Case { name: String, book: String, member: String }
fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len()/2]
}
fn timed_read(mut reader: impl Read) -> (Vec<u8>, f64) {
    let start = Instant::now();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    (bytes, start.elapsed().as_secs_f64()*1000.0)
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cases: Vec<Case> = serde_json::from_slice(&fs::read(&args[1]).unwrap()).unwrap();
    let scratch = Path::new(&args[2]);
    fs::create_dir_all(scratch).unwrap();
    println!("EPUB_BENCH_BEGIN arch={} profile=release repeats=15 layout_repeats=3", std::env::consts::ARCH);
    for (index, case) in cases.iter().enumerate() {
        println!("CASE_BEGIN {}", case.name);
        let start = Instant::now();
        let mut zip = ZipArchive::new(File::open(&case.book).unwrap()).unwrap();
        let open_ms = start.elapsed().as_secs_f64()*1000.0;
        let file_index = zip.index_for_name(&case.member).unwrap();
        let compressed = zip.by_index(file_index).unwrap().compressed_size();
        let start = Instant::now();
        let (expanded, _) = timed_read(zip.by_name(&case.member).unwrap());
        let first_ms = start.elapsed().as_secs_f64()*1000.0;
        let extracted = scratch.join(format!("case-{index}.html"));
        let start = Instant::now();
        fs::write(&extracted, &expanded).unwrap();
        let write_ms = start.elapsed().as_secs_f64()*1000.0;
        let mut zip_ms = Vec::new(); let mut plain_ms = Vec::new(); let mut raw_ms = Vec::new();
        for repeat in 0..15 {
            // Alternate order to reduce fixed-order cache bias. Neither is a
            // verified cold-storage measurement; do not drop system caches.
            if repeat % 2 == 0 {
                let start=Instant::now();
                assert_eq!(timed_read(File::open(&extracted).unwrap()).0, expanded);
                plain_ms.push(start.elapsed().as_secs_f64()*1000.0);
            }
            let start=Instant::now();
            assert_eq!(timed_read(zip.by_name(&case.member).unwrap()).0, expanded);
            zip_ms.push(start.elapsed().as_secs_f64()*1000.0);
            if repeat % 2 != 0 {
                let start=Instant::now();
                assert_eq!(timed_read(File::open(&extracted).unwrap()).0, expanded);
                plain_ms.push(start.elapsed().as_secs_f64()*1000.0);
            }
            let start=Instant::now();
            assert_eq!(timed_read(zip.by_index_raw(file_index).unwrap()).0.len() as u64, compressed);
            raw_ms.push(start.elapsed().as_secs_f64()*1000.0);
        }
        println!("IO compressed={} expanded={} zip_open_ms={open_ms:.3} first_zip_ms={first_ms:.3} extracted_write_ms={write_ms:.3} warm_zip_ms={:.3} warm_plain_ms={:.3} warm_raw_compressed_ms={:.3}",compressed,expanded.len(),median(zip_ms),median(plain_ms),median(raw_ms));
        let mut doc = open(&case.book).unwrap();
        doc.set_margin_width(1, true);
        doc.set_line_height(1.1755);
        for repeat in 0..3 {
            // Same open document/ZIP, but discard page layouts to model reflow.
            doc.layout(1264, 1680, 17.36567, 300);
            eprintln!("LAYOUT_BEGIN {} repeat={repeat}",case.name);
            let start=Instant::now();
            doc.resolve_location(Location::Uri(case.member.clone())).unwrap();
            let ms=start.elapsed().as_secs_f64()*1000.0;
            eprintln!("LAYOUT_END {} repeat={repeat} total_ms={ms:.3}",case.name);
        }
        fs::remove_file(extracted).unwrap();
        println!("CASE_END {}",case.name);
    }
    println!("EPUB_BENCH_DONE");
}
