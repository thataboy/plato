//! Bounded cache of scaled, tone-adjusted library thumbnails.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;
use crate::document::{Document, Location};
use crate::document::pdf::PdfOpener;
use crate::framebuffer::Pixmap;

const MAX_CACHE_MB: usize = 32;
const DEFAULT_CACHE_BYTES: usize = 12 * 1024 * 1024;
const CACHE_ENTRIES: usize = 128;

#[derive(PartialEq, Eq)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    width: i32,
    height: i32,
    samples: usize,
    gamma: u32,
    inverted: bool,
}

#[derive(Default)]
struct Cache {
    entries: VecDeque<(Key, Rc<Pixmap>)>,
    bytes: usize,
}

impl Cache {
    fn get(&mut self, key: &Key) -> Option<Rc<Pixmap>> {
        let index = self.entries.iter().position(|(entry, _)| entry == key)?;
        let entry = self.entries.remove(index)?;
        let pixmap = Rc::clone(&entry.1);
        self.entries.push_back(entry);
        Some(pixmap)
    }

    fn trim(&mut self, budget: usize) {
        while self.bytes > budget || self.entries.len() > CACHE_ENTRIES {
            if let Some((_, old)) = self.entries.pop_front() {
                self.bytes -= old.data().len();
            } else { break; }
        }
    }

    fn insert(&mut self, key: Key, pixmap: Rc<Pixmap>, budget: usize) {
        let bytes = pixmap.data().len();
        if bytes > budget { return; }
        while self.bytes + bytes > budget || self.entries.len() >= CACHE_ENTRIES {
            if let Some((_, old)) = self.entries.pop_front() {
                self.bytes -= old.data().len();
            } else { break; }
        }
        self.bytes += bytes;
        self.entries.push_back((key, pixmap));
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

fn adjust_tones(pixmap: &mut Pixmap, gamma: f32, inverted: bool) {
    if gamma == 1.0 && !inverted { return; }
    let tones: [u8; 256] = std::array::from_fn(|value| {
        let tone = if gamma == 1.0 { value as u8 } else {
            (255.0 * (value as f32 / 255.0).powf(gamma)).round() as u8
        };
        if inverted { !tone } else { tone }
    });
    for sample in pixmap.data_mut() {
        *sample = tones[*sample as usize];
    }
}

pub(super) fn load(path: &Path, width: i32, height: i32, samples: usize,
                   gamma: f32, inverted: bool, cache_mb: usize) -> Option<Rc<Pixmap>> {
    let budget = cache_mb.min(MAX_CACHE_MB) * 1024 * 1024;
    CACHE.with(|cache| cache.borrow_mut().trim(budget));
    if width <= 0 || height <= 0 { return None; }
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() { return None; }
    let gamma = if gamma.is_finite() && gamma > 0.0 { gamma } else { 1.0 };
    let key = Key {
        path: path.to_path_buf(), modified: metadata.modified().ok(), len: metadata.len(),
        width, height, samples, gamma: gamma.to_bits(), inverted,
    };
    if budget != 0 {
        if let Some(pixmap) = CACHE.with(|cache| cache.borrow_mut().get(&key)) {
            return Some(pixmap);
        }
    }
    let opener = PdfOpener::new()?;
    let mut doc = opener.open(path)?;
    let dims = doc.dims(0)?;
    let scale = (width as f32 / dims.0).min(height as f32 / dims.1);
    let (mut pixmap, _) = doc.pixmap(Location::Exact(0), scale, samples)?;
    adjust_tones(&mut pixmap, gamma, inverted);
    let pixmap = Rc::new(pixmap);
    if budget != 0 {
        CACHE.with(|cache| cache.borrow_mut().insert(key, Rc::clone(&pixmap), budget));
    }
    Some(pixmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(index: u64) -> Key {
        Key { path: PathBuf::from("cover.png"), modified: None, len: index,
              width: 1, height: 1, samples: 1, gamma: 1.0f32.to_bits(), inverted: false }
    }

    #[test]
    fn cache_promotes_hits_and_evicts_to_byte_budget() {
        let mut cache = Cache::default();
        let image = Rc::new(Pixmap::new(DEFAULT_CACHE_BYTES as u32 / 2, 1, 1));
        cache.insert(key(1), Rc::clone(&image), DEFAULT_CACHE_BYTES);
        cache.insert(key(2), Rc::clone(&image), DEFAULT_CACHE_BYTES);
        assert!(Rc::ptr_eq(&cache.get(&key(1)).unwrap(), &image));
        cache.insert(key(3), image, DEFAULT_CACHE_BYTES);
        assert!(cache.get(&key(2)).is_none());
        assert!(cache.get(&key(1)).is_some());
        assert!(cache.get(&key(3)).is_some());
        assert_eq!(cache.bytes, DEFAULT_CACHE_BYTES);
        let mut dark = key(1);
        dark.inverted = true;
        assert!(cache.get(&dark).is_none());
        cache.trim(0);
        assert!(cache.entries.is_empty());
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn loads_reuses_and_invalidates_changed_thumbnails() {
        use crate::framebuffer::Framebuffer;
        let path = std::env::temp_dir().join(format!("plato-preview-{}.png", std::process::id()));
        let mut source = Pixmap::new(16, 24, 1);
        source.data.fill(64);
        source.save(path.to_str().unwrap()).unwrap();
        let first = load(&path, 16, 24, 1, 1.0, false, 12).unwrap();
        let again = load(&path, 16, 24, 1, 1.0, false, 12).unwrap();
        assert!(Rc::ptr_eq(&first, &again));
        let dark = load(&path, 16, 24, 1, 1.0, true, 12).unwrap();
        for (light, dark) in first.data.iter().zip(&dark.data) {
            assert_eq!(*dark, !*light);
        }
        let smaller = load(&path, 8, 12, 1, 1.0, false, 12).unwrap();
        assert_eq!((smaller.width, smaller.height), (8, 12));
        // Change both file size and content so this works on coarse mtime filesystems.
        let mut replacement = Pixmap::new(32, 48, 1);
        replacement.data = (0..32 * 48).map(|i| (i % 251) as u8).collect();
        replacement.save(path.to_str().unwrap()).unwrap();
        let changed = load(&path, 16, 24, 1, 1.0, false, 12).unwrap();
        assert!(!Rc::ptr_eq(&first, &changed));
        assert_ne!(first.data, changed.data);
        std::fs::remove_file(&path).unwrap();
        assert!(load(&path, 16, 24, 1, 1.0, false, 12).is_none());
    }

    #[test]
    fn dark_tones_preserve_gamma_then_inversion_order() {
        let mut light = Pixmap::new(256, 1, 1);
        light.data = (0..=255).collect();
        let mut dark = light.clone();
        adjust_tones(&mut light, 1.8, false);
        adjust_tones(&mut dark, 1.8, true);
        for (light, dark) in light.data.iter().zip(&dark.data) {
            assert_eq!(*dark, !*light);
        }
    }
}
