//! An update's files on the device, next to the installed directory: the download in
//! `reader-kobo.update/`, the unpacked package in `reader-kobo.new/`.

use crate::reader_hub::domain::update::{user_files, Manifest, UpdateError};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

/// The supervisor of every installed version relies on these names: they can't change.
const INSTALLED_DIR: &str = "reader-kobo";
const UPDATE_DIR: &str = "reader-kobo.update";
const NEW_DIR: &str = "reader-kobo.new";
const MANIFEST: &str = "MANIFEST";
/// In the installed directory: the version a rollback refused.
const REFUSED: &str = ".update-refused";
/// In the new directory: written by the installation, read by the supervisor.
const UPDATE: &str = ".update";
/// Plato's binary, checked to be an ARM executable before anything switches to it.
const BINARY: &str = "plato";

#[derive(Debug, Clone, PartialEq)]
pub struct Dirs {
    /// The running version's directory, `.adds/reader-kobo/` on the device.
    pub installed: PathBuf,
    /// Holds the download.
    pub update: PathBuf,
    /// The next version, unpacked and checked.
    pub new: PathBuf,
}

impl Dirs {
    pub fn beside(installed: PathBuf) -> Dirs {
        let parent = installed.parent().map(Path::to_path_buf).unwrap_or_default();
        Dirs { update: parent.join(UPDATE_DIR), new: parent.join(NEW_DIR), installed }
    }

    /// The version a rollback refused, if any.
    pub fn refused(&self) -> Option<String> {
        let text = fs::read_to_string(self.installed.join(REFUSED)).ok()?;
        Some(text.trim().to_string()).filter(|v| !v.is_empty())
    }

    pub fn package(&self) -> PathBuf {
        self.update.join("package.zip")
    }

    /// Removes what an earlier attempt left, and creates the download's directory. Refuses
    /// unless the installed directory is an installation (named `reader-kobo`, with `plato.sh`,
    /// without `Cargo.toml`): the emulator runs from a clone, which may well be named
    /// `reader-kobo`, and whose siblings and files are not an installation's.
    pub fn prepare(&self) -> io::Result<()> {
        let installed = self.installed.file_name() == Some(INSTALLED_DIR.as_ref())
            && self.installed.join("plato.sh").is_file()
            && !self.installed.join("Cargo.toml").exists();
        if !installed {
            return Err(io::Error::other(format!(
                "{} is not an installed {INSTALLED_DIR} (READER_KOBO_DIR sets it)",
                self.installed.display()
            )));
        }
        for dir in [&self.update, &self.new] {
            match fs::remove_dir_all(dir) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        sync();
        fs::create_dir_all(&self.update)
    }
}

/// Flushes the write cache: on vfat, a power cut otherwise loses what was written.
pub fn sync() {
    // SAFETY: sync(2) takes nothing and can't fail.
    unsafe { libc::sync() }
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 32-bit little-endian ELF for ARM (`e_machine` 40).
fn is_arm_elf(path: &Path) -> bool {
    let mut head = [0u8; 20];
    File::open(path).and_then(|mut f| io::Read::read_exact(&mut f, &mut head)).is_ok()
        && head[..4] == *b"\x7fELF"
        && head[4] == 1
        && head[5] == 1
        && u16::from_le_bytes([head[18], head[19]]) == 40
}

/// The files under `dir`, by path relative to it with `/` separators.
fn files_under(dir: &Path) -> io::Result<BTreeSet<String>> {
    let mut files = BTreeSet::new();
    for entry in walkdir::WalkDir::new(dir).min_depth(1) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = entry.path().strip_prefix(dir).expect("under dir");
        match rel.to_str() {
            Some(p) => files.insert(p.replace(std::path::MAIN_SEPARATOR, "/")),
            None => {
                eprintln!("reader-hub: update: skipping {}: not UTF-8", rel.display());
                continue;
            }
        };
    }
    Ok(files)
}

fn read_manifest(dir: &Path) -> Option<Manifest> {
    Manifest::parse(&fs::read_to_string(dir.join(MANIFEST)).ok()?)
}

/// Unpacks `zip` into `dest`, then checks every file against the package's `MANIFEST`: the same
/// files, the same SHA-256, and an ARM `plato`.
pub fn unpack(zip: &Path, dest: &Path) -> Result<Manifest, UpdateError> {
    let local = |e: io::Error| {
        eprintln!("reader-hub: update: unpacking: {e}");
        UpdateError::Local
    };
    let corrupt = |why: String| {
        eprintln!("reader-hub: update: package refused: {why}");
        UpdateError::Corrupt
    };
    let mut archive = zip::ZipArchive::new(File::open(zip).map_err(local)?)
        .map_err(|e| corrupt(format!("not a zip: {e}")))?;
    fs::create_dir_all(dest).map_err(local)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| corrupt(format!("entry {i}: {e}")))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err(corrupt(format!("unsafe path {:?}", entry.name())));
        };
        if entry.is_symlink() {
            return Err(corrupt(format!("symbolic link {}", rel.display())));
        }
        let path = dest.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&path).map_err(local)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(local)?;
        }
        let mut out = File::create(&path).map_err(local)?;
        io::copy(&mut entry, &mut out).map_err(|e| corrupt(format!("{}: {e}", rel.display())))?;
    }

    let manifest = read_manifest(dest).ok_or_else(|| corrupt("MANIFEST missing or malformed".into()))?;
    if let Some(own) = [UPDATE, REFUSED].into_iter().find(|f| manifest.contains(f)) {
        return Err(corrupt(format!("ships {own}, which only the device writes")));
    }
    let mut unpacked = files_under(dest).map_err(local)?;
    unpacked.remove(MANIFEST);
    let listed: BTreeSet<String> = manifest.files().map(|(p, _)| p.to_string()).collect();
    if unpacked != listed {
        let extra: Vec<_> = unpacked.difference(&listed).collect();
        let missing: Vec<_> = listed.difference(&unpacked).collect();
        return Err(corrupt(format!("files not in MANIFEST {extra:?}, missing {missing:?}")));
    }
    for (rel, sha) in manifest.files() {
        if sha256_of(&dest.join(rel)).map_err(local)? != sha {
            return Err(corrupt(format!("{rel}: SHA-256 differs from MANIFEST")));
        }
    }
    if !is_arm_elf(&dest.join(BINARY)) {
        return Err(corrupt(format!("{BINARY} is not an ARM executable")));
    }
    Ok(manifest)
}

/// Copies the user's files of `installed` (see `user_files`) into `new`; their count.
pub fn carry_user_files(installed: &Path, new: &Path, new_manifest: &Manifest) -> io::Result<usize> {
    let old = read_manifest(installed);
    if old.is_none() {
        eprintln!("reader-hub: update: no readable MANIFEST in {}, installed by hand", installed.display());
    }
    let files = files_under(installed)?;
    let carried = user_files(files.iter().map(String::as_str), old.as_ref(), new_manifest);
    for rel in &carried {
        let to = new.join(rel);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(installed.join(rel), to)?;
    }
    Ok(carried.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::reader_hub::test_support::TempDir;
    use std::io::Write;

    /// The start of an ARM ELF executable: enough for `is_arm_elf`.
    pub(crate) const ARM_ELF: &[u8] = b"\x7fELF\x01\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x28\0";

    fn sha(bytes: &[u8]) -> String {
        Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// A package as `dist.sh` makes it: `files` plus their MANIFEST, or `manifest` if given.
    pub(crate) fn package(path: &Path, files: &[(&str, &[u8])], manifest: Option<&str>) {
        let listed: String = files.iter().map(|(p, b)| format!("{}  {p}\n", sha(b))).collect();
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (p, b) in files {
            zip.start_file(*p, opts).unwrap();
            zip.write_all(b).unwrap();
        }
        zip.start_file(MANIFEST, opts).unwrap();
        zip.write_all(manifest.unwrap_or(&listed).as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    pub(crate) fn good_files() -> Vec<(&'static str, &'static [u8])> {
        vec![("plato", ARM_ELF), ("css/epub.css", b"p {}"), ("plato.sh", b"#! /bin/sh")]
    }

    #[test]
    fn unpacks_a_good_package() {
        let dir = TempDir::new("pkg-good");
        package(&dir.join("p.zip"), &good_files(), None);
        let m = unpack(&dir.join("p.zip"), &dir.join("new")).unwrap();
        assert!(m.contains("css/epub.css"));
        assert_eq!(fs::read(dir.join("new/css/epub.css")).unwrap(), b"p {}");
    }

    #[test]
    fn refuses_a_package_that_differs_from_its_manifest() {
        let dir = TempDir::new("pkg-bad");
        let zip = dir.join("p.zip");
        let manifest_of = |files: &[(&str, &[u8])]| -> String {
            files.iter().map(|(p, b)| format!("{}  {p}\n", sha(b))).collect()
        };

        let mut tampered = good_files();
        let listed = manifest_of(&tampered);
        tampered[1].1 = b"p { color: red }";
        package(&zip, &tampered, Some(&listed));
        assert_eq!(unpack(&zip, &dir.join("a")), Err(UpdateError::Corrupt));

        let mut extra = good_files();
        let listed = manifest_of(&extra);
        extra.push(("extra.sh", b""));
        package(&zip, &extra, Some(&listed));
        assert_eq!(unpack(&zip, &dir.join("b")), Err(UpdateError::Corrupt));

        let mut x86 = good_files();
        x86[0].1 = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x02\0\x3e\0";
        package(&zip, &x86, None);
        assert_eq!(unpack(&zip, &dir.join("c")), Err(UpdateError::Corrupt));

        let mut own = good_files();
        own.push((".update", b"2099.1.1 pending"));
        package(&zip, &own, None);
        assert_eq!(unpack(&zip, &dir.join("f")), Err(UpdateError::Corrupt));

        package(&zip, &good_files(), Some("garbage"));
        assert_eq!(unpack(&zip, &dir.join("d")), Err(UpdateError::Corrupt));

        fs::write(&zip, "not a zip").unwrap();
        assert_eq!(unpack(&zip, &dir.join("e")), Err(UpdateError::Corrupt));
    }

    #[test]
    fn carries_the_users_files_over() {
        let dir = TempDir::new("pkg-carry");
        let installed = dir.join("reader-kobo");
        let write = |rel: &str, text: &str| {
            let p = installed.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        };
        write("plato", "old binary");
        write("css/epub.css", "old");
        write("css/reader-user.css", "mine");
        write("dictionaries/fr/fr.dict", "dict");
        write("Settings.toml", "settings");
        write("info.log", "log");
        write(MANIFEST, &format!("{}  plato\n{}  css/epub.css\n", sha(b"old binary"), sha(b"old")));
        package(&dir.join("p.zip"), &good_files(), None);
        let new = dir.join("reader-kobo.new");
        let m = unpack(&dir.join("p.zip"), &new).unwrap();
        assert_eq!(carry_user_files(&installed, &new, &m).unwrap(), 2);
        assert_eq!(fs::read_to_string(new.join("css/reader-user.css")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(new.join("dictionaries/fr/fr.dict")).unwrap(), "dict");
        assert_eq!(fs::read(new.join("css/epub.css")).unwrap(), b"p {}");
        assert!(!new.join("Settings.toml").exists() && !new.join("info.log").exists());
    }

    #[test]
    fn prepare_refuses_a_directory_that_is_not_an_installation() {
        let dir = TempDir::new("pkg-not-installed");
        let clone = dir.join("reader-kobo");
        fs::create_dir_all(clone.join("contrib")).unwrap();
        fs::write(clone.join("contrib/plato.sh"), "").unwrap();
        fs::write(clone.join("Cargo.toml"), "").unwrap();
        assert!(Dirs::beside(clone.clone()).prepare().is_err());
        fs::write(clone.join("plato.sh"), "").unwrap();
        assert!(Dirs::beside(clone.clone()).prepare().is_err());
        fs::create_dir_all(dir.join("other")).unwrap();
        fs::write(dir.join("other/plato.sh"), "").unwrap();
        assert!(Dirs::beside(dir.join("other")).prepare().is_err());
        assert!(!dir.join("reader-kobo.update").exists());
        fs::remove_file(clone.join("Cargo.toml")).unwrap();
        assert!(Dirs::beside(clone).prepare().is_ok());
    }

    #[test]
    fn prepare_clears_earlier_attempts_only() {
        let dir = TempDir::new("pkg-prepare");
        let dirs = Dirs::beside(dir.join("reader-kobo"));
        assert_eq!(dirs.new, dir.join("reader-kobo.new"));
        for d in ["reader-kobo", "reader-kobo.new", "reader-kobo.update", "reader-kobo.prev", "reader-kobo.bad"] {
            fs::create_dir_all(dir.join(d)).unwrap();
            fs::write(dir.join(d).join("f"), "").unwrap();
        }
        fs::write(dir.join("reader-kobo/plato.sh"), "").unwrap();
        dirs.prepare().unwrap();
        assert!(!dirs.new.exists());
        assert!(dirs.update.exists() && !dirs.update.join("f").exists());
        for kept in ["reader-kobo", "reader-kobo.prev", "reader-kobo.bad"] {
            assert!(dir.join(kept).join("f").exists(), "{kept}");
        }
    }
}
