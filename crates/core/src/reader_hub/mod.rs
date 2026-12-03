//! Client side of the reader-hub sync protocol.

pub mod adapters;
pub mod domain;
pub mod qr;
pub mod ui;
pub mod worker;

/// reader-kobo's release version (`AAAA.M.N`), set by the release CI through
/// `READER_KOBO_VERSION`; `dev` for any other build.
pub const VERSION: &str = match option_env!("READER_KOBO_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// `reader-kobo/<version> (Kobo <model number>)`, logged by reader-hub. `MODEL_NUMBER` is
/// exported by `plato.sh` from `.kobo/version`; anything but digits becomes `?`, since an invalid
/// header value would fail the whole HTTP client, syncs included.
pub fn user_agent() -> String {
    let model = std::env::var("MODEL_NUMBER")
        .ok()
        .filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or_else(|| "?".to_string());
    format!("reader-kobo/{VERSION} (Kobo {model})")
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::adapters::wire::parse_reply;
    use super::domain::types::Reply;
    use std::fs;
    use std::ops::Deref;
    use std::path::{Path, PathBuf};

    /// A one-spine EPUB, as reader-hub renders a Readeck article.
    pub(crate) const ARTICLE: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/reader_hub/article.epub");

    pub(crate) const MANIFEST: &str = include_str!("../../tests/fixtures/reader_hub/manifest.json");

    /// The manifest fixture: documents d1 (v1) and d2 (v2), two libraries (the second in group "g").
    pub(crate) fn manifest() -> Reply {
        parse_reply(MANIFEST.as_bytes()).unwrap()
    }

    /// Removes the keys added with collection groups from a manifest (or `Reply`) JSON, as an
    /// older server, or the state file of an older client, has it.
    pub(crate) fn without_group_keys(v: &mut serde_json::Value) {
        v.as_object_mut().unwrap().remove("groups");
        for l in v["libraries"].as_array_mut().unwrap() {
            l.as_object_mut().unwrap().remove("group");
        }
        for d in v["documents"].as_array_mut().unwrap() {
            let d = d.as_object_mut().unwrap();
            d.remove("series");
            d.remove("series_index");
        }
    }

    /// One HTTP request, head and body; `None` once the client closed the connection.
    pub(crate) fn read_request(reader: &mut impl std::io::BufRead) -> Option<String> {
        let (mut head, mut len) = (String::new(), 0);
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 {
                return None;
            }
            if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                len = v.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        reader.read_exact(&mut body).unwrap();
        head.push_str(&String::from_utf8(body).unwrap());
        Some(head)
    }

    /// Serves `response` to one request on a local port; yields the request received.
    pub(crate) fn serve(response: Vec<u8>) -> (String, std::sync::mpsc::Receiver<String>) {
        serve_each(vec![response])
    }

    /// Serves each response to one connection, in order, closing it after; yields the requests.
    pub(crate) fn serve_each(responses: Vec<Vec<u8>>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream);
                let head = read_request(&mut reader).unwrap();
                let _ = reader.get_mut().write_all(&response);
                tx.send(head).unwrap();
            }
        });
        (url, rx)
    }

    pub(crate) fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    /// An empty directory, removed when dropped.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new(name: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!("reader-hub-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for TempDir {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::Settings;

    #[test]
    fn settings_without_section_are_unchanged() {
        let s: Settings = toml::from_str("").unwrap();
        assert!(s.reader_hub.is_none());
        assert!(!toml::to_string(&s).unwrap().contains("reader-hub"));

        let s: Settings =
            toml::from_str("[reader-hub]\nurl = \"https://h\"\ntoken = \"t\"\n").unwrap();
        let rh = s.reader_hub.unwrap();
        assert_eq!(rh.url, "https://h");
        assert_eq!(rh.library_path.to_str(), Some("/mnt/onboard/.reader-hub"));
    }

    #[test]
    fn declared_library_is_not_saved() {
        let mut s: Settings = toml::from_str(
            "[[libraries]]\nname = \"Mine\"\npath = \"/books\"\n[reader-hub]\nurl = \"https://h\"\n",
        )
        .unwrap();
        super::ui::declare_library(&mut s);
        super::ui::declare_library(&mut s);
        assert_eq!(s.libraries.len(), 2);
        let saved = toml::to_string(&s).unwrap();
        assert!(saved.contains("Mine") && !saved.contains("Reader hub"), "{saved}");

        s.libraries.remove(0);
        let saved = toml::to_string(&s).unwrap();
        assert!(!saved.contains("[[libraries]]"), "{saved}");
        // Reader hub alone: an empty list is saved, so that Plato's default libraries
        // (On Board, Removable…) don't come back on the next start.
        let mut again: Settings = toml::from_str(&saved).unwrap();
        assert!(again.libraries.is_empty(), "{saved}");
        super::ui::declare_library(&mut again);
        assert_eq!(again.libraries.len(), 1);
    }
}
