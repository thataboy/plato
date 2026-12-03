//! Updates of reader-kobo itself: which offer to show, and which files of the installed
//! directory belong to the user.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// An `AAAA.M.N` version, compared as three integers like the X4's `isNewerVersion`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let mut parts = s.split('.').map(|p| {
            (!p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok()).flatten()
        });
        let v = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Version(v))
    }

    /// The running build's version: one that doesn't parse (`dev`) is 0.0.0, so that a local
    /// build is offered the latest release.
    pub fn installed(s: &str) -> Version {
        Version::parse(s).unwrap_or(Version([0, 0, 0]))
    }
}

/// What reader-hub offers: the latest release for this board.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    version: String,
    size: u64,
    sha256: String,
}

impl Offer {
    /// None unless the version parses, the size is positive and the SHA-256 is 64 lowercase hex
    /// digits: the SHA-256 goes into the download URL.
    pub fn new(version: &str, size: u64, sha256: &str) -> Option<Offer> {
        let hex = sha256.len() == 64 && sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (Version::parse(version).is_some() && size > 0 && hex).then(|| Offer {
            version: version.to_string(),
            size,
            sha256: sha256.to_string(),
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// Whether to propose `offer` to a device running `installed`: strictly newer, and not the
/// version a rollback refused (a newer one is proposed again).
pub fn worth_offering(offer: &Offer, installed: &str, refused: Option<&str>) -> bool {
    let v = Version::installed(offer.version());
    v > Version::installed(installed) && refused.and_then(Version::parse) != Some(v)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateError {
    /// The connection could not be made at all.
    NoNetwork,
    /// Timeout, cut body, unexpected status or reply: reader-hub didn't answer properly.
    Unreachable,
    Unauthorized,
    /// 503: reader-hub is downloading the package from GitHub.
    Preparing,
    /// 502: reader-hub could not reach GitHub.
    Upstream,
    /// 500: reader-hub failed on its side (writing its cache, for one).
    ServerError,
    /// The download doesn't match the offer's size or SHA-256, or the package doesn't match
    /// its MANIFEST.
    Corrupt,
    /// The package couldn't be written or unpacked on the device.
    Local,
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            UpdateError::NoNetwork => "pas de réseau",
            UpdateError::Unreachable => "serveur injoignable",
            UpdateError::Unauthorized => "jeton refusé",
            UpdateError::Preparing => "reader-hub prépare la mise à jour, réessaie dans une minute",
            UpdateError::Upstream => "reader-hub n'a pas pu joindre GitHub, réessaie plus tard",
            UpdateError::ServerError => "erreur de reader-hub, réessaie plus tard",
            UpdateError::Corrupt => "fichier corrompu",
            UpdateError::Local => "impossible de préparer les fichiers sur la liseuse",
        })
    }
}

/// A package's `MANIFEST`: every file it ships, by path relative to its root, with its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest(BTreeMap<String, String>);

/// Never copied from the installed directory: rewritten by each version, or copied later by the
/// supervisor because Plato still writes them as it quits.
const NOT_COPIED: [&str; 5] = ["MANIFEST", ".update", "Settings.toml", "info.log", "archive.log"];

impl Manifest {
    /// `sha256sum` output: `<64 hex>  <path>` per line. None if any line is malformed or a path
    /// leaves the package's root.
    pub fn parse(text: &str) -> Option<Manifest> {
        let mut files = BTreeMap::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let (hash, path) = line.split_once("  ")?;
            let hex = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
            let safe = !path.is_empty()
                && !path.starts_with('/')
                && path.split('/').all(|c| !c.is_empty() && c != "." && c != "..");
            if !hex || !safe || files.insert(path.to_string(), hash.to_ascii_lowercase()).is_some() {
                return None;
            }
        }
        Some(Manifest(files))
    }

    pub fn files(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(p, h)| (p.as_str(), h.as_str()))
    }

    pub fn contains(&self, path: &str) -> bool {
        self.0.contains_key(path)
    }
}

/// The files of the installed directory to carry over to the new one: those its own package
/// didn't ship (`old`, absent if installed by hand) and the new one doesn't ship either.
pub fn user_files<'a>(
    installed: impl IntoIterator<Item = &'a str>,
    old: Option<&Manifest>,
    new: &Manifest,
) -> BTreeSet<String> {
    installed
        .into_iter()
        .filter(|p| !NOT_COPIED.contains(p))
        .filter(|p| !old.is_some_and(|m| m.contains(p)) && !new.contains(p))
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn versions_compare_as_three_integers() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("2026.12.10") > v("2026.12.9"));
        assert!(v("2027.1.0") > v("2026.12.31"));
        assert_eq!(v("2026.12.1"), v("2026.12.1"));
        for bad in ["dev", "", "2026.12", "2026.12.1.1", "2026.x.1", "2026..1", "-1.2.3", "2026.12.1 "] {
            assert_eq!(Version::parse(bad), None, "{bad:?}");
        }
        assert_eq!(Version::installed("dev"), Version([0, 0, 0]));
    }

    #[test]
    fn offer_is_read_strictly() {
        assert!(Offer::new("2026.12.1", 1, SHA).is_some());
        assert_eq!(Offer::new("dev", 1, SHA), None);
        assert_eq!(Offer::new("2026.12.1", 0, SHA), None);
        assert_eq!(Offer::new("2026.12.1", 1, &SHA[1..]), None);
        assert_eq!(Offer::new("2026.12.1", 1, &SHA.to_ascii_uppercase()), None);
        assert_eq!(Offer::new("2026.12.1", 1, &format!("{}/", &SHA[1..])), None);
    }

    #[test]
    fn only_newer_unrefused_versions_are_offered() {
        let offer = Offer::new("2026.12.2", 1, SHA).unwrap();
        assert!(worth_offering(&offer, "dev", None));
        assert!(worth_offering(&offer, "2026.12.1", None));
        assert!(!worth_offering(&offer, "2026.12.2", None));
        assert!(!worth_offering(&offer, "2026.12.3", None));
        assert!(!worth_offering(&offer, "2026.12.1", Some("2026.12.2")));
        assert!(worth_offering(&offer, "2026.12.1", Some("2026.12.1")));
        assert!(worth_offering(&offer, "2026.12.1", Some("garbage")));
    }

    #[test]
    fn manifest_parses_sha256sum_output() {
        let m = Manifest::parse(&format!("{SHA}  plato\n{SHA}  css/epub.css\n")).unwrap();
        assert_eq!(m.files().map(|(p, _)| p).collect::<Vec<_>>(), ["css/epub.css", "plato"]);
        for bad in [
            format!("{SHA} plato"),
            format!("{}  plato", &SHA[1..]),
            format!("{SHA}  /etc/passwd"),
            format!("{SHA}  ../plato"),
            format!("{SHA}  a//b"),
            format!("{SHA}  plato\n{SHA}  plato"),
        ] {
            assert_eq!(Manifest::parse(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn user_files_are_those_no_package_ships() {
        let m = |paths: &[&str]| {
            Manifest::parse(&paths.iter().map(|p| format!("{SHA}  {p}\n")).collect::<String>()).unwrap()
        };
        let installed = [
            "plato", "css/epub.css", "css/epub-user.css", "css/reader-user.css", "dropped.sh",
            "dictionaries/fr.dict", "Settings.toml", "info.log", "archive.log", "MANIFEST",
            ".update", ".update-refused", "plato.prev",
        ];
        let old = m(&["plato", "css/epub.css", "css/epub-user.css", "dropped.sh"]);
        let new = m(&["plato", "css/epub.css", "css/epub-user.css", "new.sh"]);
        let expected = ["css/reader-user.css", "dictionaries/fr.dict", ".update-refused", "plato.prev"];
        let expected: BTreeSet<String> = expected.iter().map(|s| s.to_string()).collect();
        assert_eq!(user_files(installed, Some(&old), &new), expected);
        // Installed by hand: a file the new package no longer ships stays behind as the user's.
        let mut by_hand = expected.clone();
        by_hand.insert("dropped.sh".into());
        assert_eq!(user_files(installed, None, &new), by_hand);
        // A file the user had where the new package now ships one: the package's wins.
        let new = m(&["plato", "css/epub.css", "css/epub-user.css", "css/reader-user.css"]);
        assert!(!user_files(installed, Some(&old), &new).contains("css/reader-user.css"));
    }
}
