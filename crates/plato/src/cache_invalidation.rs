//! One-shot layout cache invalidation for releases that change pagination.
use plato_core::anyhow::{Context, Error};
use plato_core::library::LAYOUT_CACHE_DIRNAME;
use plato_core::settings::LibrarySettings;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const MARKER: &str = "INVALIDATE_LAYOUT_CACHE";

pub fn check(
    executable: Option<&Path>,
    storage_root: &Path,
    libraries: &[LibrarySettings],
) -> Result<(), Error> {
    let mut markers = Vec::new();
    for dir in [executable.and_then(Path::parent), Some(storage_root)]
        .into_iter()
        .flatten()
    {
        let path = dir.join(MARKER);
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            markers.push(path);
        }
    }
    if markers.is_empty() {
        return Ok(());
    }

    // Missing caches (including absent removable storage) need no cleanup.
    // Leave the request in place if removal fails so the next launch retries.
    for library in libraries {
        let cache = library.path.join(LAYOUT_CACHE_DIRNAME);
        match fs::remove_dir_all(&cache) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            result => result.with_context(|| format!("clearing {}", cache.display()))?,
        }
    }
    for marker in markers {
        match fs::remove_file(&marker) {
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            result => result.with_context(|| format!("removing {}", marker.display()))?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn either_or_both_markers_clear_only_layouts_once() {
        let root = std::env::temp_dir().join(format!("plato-markers-{}", std::process::id()));
        let exe = root.join("extensions/plato-voyage/bin/plato");
        let bin = exe.parent().unwrap();
        fs::create_dir_all(bin).unwrap();
        let libraries = ["books", "articles", "absent"].map(|name| LibrarySettings {
            path: root.join(name),
            ..Default::default()
        });
        let check_markers = || check(Some(&exe), &root, &libraries).unwrap();
        let package_marker = bin.parent().unwrap().join(MARKER);
        fs::write(&package_marker, "").unwrap();

        for markers in [vec![bin], vec![root.as_path()], vec![bin, root.as_path()]] {
            for lib in &libraries[..2] {
                let dir = lib.path.join(LAYOUT_CACHE_DIRNAME).join("book");
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join("layout.counts"), "old").unwrap();
                fs::write(lib.path.join("book.epub"), "keep").unwrap();
                fs::create_dir_all(lib.path.join(".reading-states")).unwrap();
            }
            check_markers();
            assert!(libraries[0].path.join(LAYOUT_CACHE_DIRNAME).is_dir());
            for dir in &markers {
                fs::write(dir.join(MARKER), "").unwrap();
            }
            check_markers();
            for lib in &libraries[..2] {
                assert!(!lib.path.join(LAYOUT_CACHE_DIRNAME).exists());
                assert!(lib.path.join(".reading-states").is_dir());
                assert_eq!(fs::read(lib.path.join("book.epub")).unwrap(), b"keep");
            }
            assert!(markers.iter().all(|dir| !dir.join(MARKER).exists()));
            assert!(package_marker.is_file());
            assert!(!libraries[2].path.exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_cleanup_keeps_request_and_retry_handles_missing_cache() {
        let root = std::env::temp_dir().join(format!("plato-retry-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let libs = [LibrarySettings {
            path: root.clone(),
            ..Default::default()
        }];
        let marker = root.join(MARKER);
        let cache = root.join(LAYOUT_CACHE_DIRNAME);
        fs::write(&marker, "").unwrap();
        fs::write(&cache, "unexpected regular file").unwrap();
        assert!(check(None, &root, &libs).is_err());
        assert!(marker.is_file() && cache.is_file());
        fs::remove_file(cache).unwrap();
        check(None, &root, &libs).unwrap();
        assert!(!marker.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
