//! reader-hub's firmware bridge: `GET /api/v1/firmware/latest?board=kobo`, then
//! `GET /api/v1/firmware/{sha256}`.

use crate::reader_hub::domain::ports::{Downloaded, Firmware};
use crate::reader_hub::domain::update::{Offer, UpdateError};
use reqwest::blocking::{Client, Response};
use reqwest::header::{CONTENT_RANGE, RANGE};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::Path;
use std::time::Duration;

const BOARD: &str = "kobo";

/// A download cut mid-body is resumed this many times before giving up.
const ATTEMPTS: u32 = 3;

#[derive(Deserialize)]
struct OfferReply {
    version: String,
    board: String,
    size: u64,
    sha256: String,
}

pub struct HttpFirmware {
    /// None if it could not be built: every call is then Unreachable.
    client: Option<Client>,
    url: String,
    token: String,
    /// Between two attempts of a download: a Wi-Fi hiccup would otherwise use them all at once.
    retry_pause: Duration,
}

impl HttpFirmware {
    pub fn new(url: &str, token: &str) -> Self {
        Self::with_timeout(url, token, Duration::from_secs(30), Duration::from_secs(3))
    }

    /// `timeout` bounds the wait for the reply's head, then each read of its body: a 25 MB
    /// package takes longer than that as a whole.
    pub(crate) fn with_timeout(url: &str, token: &str, timeout: Duration, retry_pause: Duration) -> Self {
        // No idle connections kept, as for the sync: the radio goes off in between.
        let client = Client::builder()
            .user_agent(crate::reader_hub::user_agent())
            .timeout(timeout)
            .pool_max_idle_per_host(0)
            .build()
            .inspect_err(|e| eprintln!("reader-hub: can't build the firmware HTTP client: {e}"))
            .ok();
        HttpFirmware {
            client,
            url: url.trim_end_matches('/').to_string(),
            token: token.to_string(),
            retry_pause,
        }
    }

    fn get(&self, path: &str) -> Result<reqwest::blocking::RequestBuilder, UpdateError> {
        let client = self.client.as_ref().ok_or(UpdateError::Unreachable)?;
        Ok(client.get(format!("{}{path}", self.url)).bearer_auth(&self.token))
    }
}

fn sent(r: reqwest::Result<Response>) -> Result<Response, UpdateError> {
    r.map_err(|e| if e.is_connect() { UpdateError::NoNetwork } else { UpdateError::Unreachable })
}

/// The error of a status other than the one expected.
fn status_error(status: u16) -> UpdateError {
    match status {
        401 | 403 => UpdateError::Unauthorized,
        503 => UpdateError::Preparing,
        502 => UpdateError::Upstream,
        500 => UpdateError::ServerError,
        _ => UpdateError::Unreachable,
    }
}

/// How one request of a download ended.
enum Attempt {
    Done,
    /// Cut short: worth resuming.
    Cut(UpdateError),
}

/// A download in progress: the file, and the hash and size of what it holds.
struct Partial<'a> {
    file: File,
    hasher: Sha256,
    written: u64,
    progress: &'a mut dyn FnMut(u64),
}

impl Partial<'_> {
    fn restart(&mut self) -> Result<(), UpdateError> {
        self.file.set_len(0).and_then(|_| self.file.rewind()).map_err(|_| UpdateError::Local)?;
        self.hasher = Sha256::new();
        self.written = 0;
        Ok(())
    }

    /// Appends the body, up to `limit` bytes in all.
    fn append(&mut self, r: &mut Response, limit: u64) -> Result<Attempt, UpdateError> {
        let mut buf = vec![0; 64 * 1024];
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) => return Ok(Attempt::Done),
                Ok(n) => n,
                Err(_) => return Ok(Attempt::Cut(UpdateError::Unreachable)),
            };
            if self.written + n as u64 > limit {
                return Err(UpdateError::Corrupt);
            }
            self.file.write_all(&buf[..n]).map_err(|_| UpdateError::Local)?;
            self.hasher.update(&buf[..n]);
            self.written += n as u64;
            (self.progress)(self.written);
        }
    }
}

impl HttpFirmware {
    /// One request: from the start, or from `partial.written` with `Range`. A server that
    /// ignores the range sends it all again.
    fn attempt(&self, offer: &Offer, partial: &mut Partial) -> Result<Attempt, UpdateError> {
        let mut req = self.get(&format!("/api/v1/firmware/{}", offer.sha256()))?;
        let from = partial.written;
        if from > 0 {
            req = req.header(RANGE, format!("bytes={from}-"));
        }
        let mut r = match sent(req.send()) {
            Ok(r) => r,
            Err(e @ (UpdateError::NoNetwork | UpdateError::Unreachable)) if from > 0 => return Ok(Attempt::Cut(e)),
            Err(e) => return Err(e),
        };
        match r.status().as_u16() {
            200 => partial.restart()?,
            206 => {
                let start = r.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok());
                if start.and_then(|v| v.strip_prefix(&format!("bytes {from}-"))).is_none() {
                    eprintln!("reader-hub: update: unexpected range {start:?} from {from}, restarting");
                    partial.restart()?;
                    return Ok(Attempt::Cut(UpdateError::Unreachable));
                }
            }
            s => return Err(status_error(s)),
        }
        partial.append(&mut r, offer.size())
    }
}

impl Firmware for HttpFirmware {
    fn latest(&self) -> Result<Option<Offer>, UpdateError> {
        let r = sent(self.get(&format!("/api/v1/firmware/latest?board={BOARD}"))?.send())?;
        match r.status().as_u16() {
            200 => {}
            404 => return Ok(None),
            s => return Err(status_error(s)),
        }
        let body = r.bytes().map_err(|_| UpdateError::Unreachable)?;
        let offer = serde_json::from_slice::<OfferReply>(&body)
            .ok()
            .filter(|o| o.board == BOARD)
            .and_then(|o| Offer::new(&o.version, o.size, &o.sha256));
        if offer.is_none() {
            eprintln!("reader-hub: update: unexpected offer {:?}", String::from_utf8_lossy(&body));
        }
        offer.map(Some).ok_or(UpdateError::Unreachable)
    }

    fn download(&self, offer: &Offer, dest: &Path, progress: &mut dyn FnMut(u64)) -> Result<Downloaded, UpdateError> {
        let file = File::create(dest).map_err(|_| UpdateError::Local)?;
        let mut partial = Partial { file, hasher: Sha256::new(), written: 0, progress };
        let mut attempt = 1;
        loop {
            match self.attempt(offer, &mut partial)? {
                Attempt::Done => break,
                // Cut after the last byte: a range from there would only get a 416.
                Attempt::Cut(_) if partial.written == offer.size() => break,
                Attempt::Cut(e) if attempt == ATTEMPTS => return Err(e),
                Attempt::Cut(e) => {
                    eprintln!("reader-hub: update: download cut at {} bytes ({e:?}), resuming", partial.written);
                    attempt += 1;
                    std::thread::sleep(self.retry_pause);
                }
            }
        }
        partial.file.sync_all().map_err(|_| UpdateError::Local)?;
        let sha256 = partial.hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        Ok(Downloaded { size: partial.written, sha256 })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader_hub::test_support::{http, serve, serve_each, TempDir};

    fn firmware(url: &str) -> HttpFirmware {
        HttpFirmware::with_timeout(url, "t", Duration::from_secs(30), Duration::ZERO)
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    /// SHA-256 of "0123456789".
    const DIGITS_SHA: &str = "84d89877f0d4041efb6bf91a16f0248f2fd573e6af05c19f96bedb9f882f7882";

    fn offer_json(board: &str) -> String {
        format!(r#"{{"version":"2026.12.2","board":"{board}","size":10,"sha256":"{SHA}"}}"#)
    }

    #[test]
    fn latest_reads_the_offer_strictly() {
        let (url, req) = serve(http("200 OK", &offer_json("kobo")));
        let offer = HttpFirmware::new(&url, "tok").latest().unwrap().unwrap();
        assert_eq!(offer, Offer::new("2026.12.2", 10, SHA).unwrap());
        let req = req.recv().unwrap().to_ascii_lowercase();
        assert!(req.starts_with("get /api/v1/firmware/latest?board=kobo http/1.1\r\n"), "{req}");
        assert!(req.contains("authorization: bearer tok\r\n"), "{req}");
        assert!(req.contains("user-agent: reader-kobo/"), "{req}");

        for bad in [
            offer_json("x4pro"),
            offer_json("kobo").replace("2026.12.2", "dev"),
            offer_json("kobo").replace(r#""size":10"#, r#""size":0"#),
            offer_json("kobo").replace(SHA, "../sync"),
            r#"{"version":"2026.12.2"}"#.to_string(),
            "not json".to_string(),
        ] {
            let (url, _req) = serve(http("200 OK", &bad));
            assert_eq!(HttpFirmware::new(&url, "t").latest(), Err(UpdateError::Unreachable), "{bad}");
        }
    }

    #[test]
    fn latest_translates_statuses() {
        let (url, _req) = serve(http("404 Not Found", ""));
        assert_eq!(HttpFirmware::new(&url, "t").latest(), Ok(None));
        for (status, err) in [
            ("401 Unauthorized", UpdateError::Unauthorized),
            ("403 Forbidden", UpdateError::Unauthorized),
            ("503 Service Unavailable", UpdateError::Preparing),
            ("502 Bad Gateway", UpdateError::Upstream),
            ("500 Internal Server Error", UpdateError::ServerError),
            ("400 Bad Request", UpdateError::Unreachable),
        ] {
            let (url, _req) = serve(http(status, ""));
            assert_eq!(HttpFirmware::new(&url, "t").latest(), Err(err), "{status}");
        }
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        assert_eq!(HttpFirmware::new(&url, "t").latest(), Err(UpdateError::NoNetwork));
    }

    fn digits_offer() -> Offer {
        Offer::new("2026.12.2", 10, DIGITS_SHA).unwrap()
    }

    #[test]
    fn download_hashes_as_it_writes() {
        let dir = TempDir::new("fw-download");
        let dest = dir.join("package.zip");
        let (url, req) = serve(http("200 OK", "0123456789"));
        let mut seen = vec![];
        let got = HttpFirmware::new(&url, "tok").download(&digits_offer(), &dest, &mut |n| seen.push(n)).unwrap();
        assert_eq!(got, Downloaded { size: 10, sha256: DIGITS_SHA.into() });
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "0123456789");
        assert_eq!(seen.last(), Some(&10));
        let req = req.recv().unwrap();
        assert!(req.starts_with(&format!("GET /api/v1/firmware/{DIGITS_SHA} HTTP/1.1\r\n")), "{req}");
    }

    fn cut(body: &str, length: usize) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}").into_bytes()
    }

    #[test]
    fn download_resumes_with_range() {
        let dir = TempDir::new("fw-resume");
        let dest = dir.join("package.zip");
        let rest = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 4-9/10\r\nContent-Length: 6\r\n\
                    Connection: close\r\n\r\n456789";
        let (url, req) = serve_each(vec![cut("0123", 10), rest.as_bytes().to_vec()]);
        let got = firmware(&url).download(&digits_offer(), &dest, &mut |_| {}).unwrap();
        assert_eq!(got.sha256, DIGITS_SHA);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "0123456789");
        assert!(!req.recv().unwrap().to_ascii_lowercase().contains("range:"));
        assert!(req.recv().unwrap().to_ascii_lowercase().contains("range: bytes=4-\r\n"));
    }

    #[test]
    fn download_restarts_when_the_range_is_ignored() {
        let dir = TempDir::new("fw-restart");
        let dest = dir.join("package.zip");
        let (url, req) = serve_each(vec![cut("0123", 10), http("200 OK", "0123456789")]);
        let got = firmware(&url).download(&digits_offer(), &dest, &mut |_| {}).unwrap();
        assert_eq!(got, Downloaded { size: 10, sha256: DIGITS_SHA.into() });
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "0123456789");
        req.recv().unwrap();
        assert!(req.recv().unwrap().to_ascii_lowercase().contains("range: bytes=4-\r\n"));
    }

    #[test]
    fn a_download_cut_after_its_last_byte_is_complete() {
        let dir = TempDir::new("fw-cut-at-end");
        let dest = dir.join("package.zip");
        let (url, _req) = serve(cut("0123456789", 11));
        let got = firmware(&url).download(&digits_offer(), &dest, &mut |_| {}).unwrap();
        assert_eq!(got, Downloaded { size: 10, sha256: DIGITS_SHA.into() });
    }

    #[test]
    fn download_gives_up_after_its_attempts() {
        let dir = TempDir::new("fw-give-up");
        let dest = dir.join("package.zip");
        let cuts = (0..ATTEMPTS).map(|_| cut("0", 10)).collect();
        let (url, _req) = serve_each(cuts);
        let got = firmware(&url).download(&digits_offer(), &dest, &mut |_| {});
        assert_eq!(got, Err(UpdateError::Unreachable));
    }

    #[test]
    fn download_refuses_more_than_offered() {
        let dir = TempDir::new("fw-too-big");
        let dest = dir.join("package.zip");
        let (url, _req) = serve(http("200 OK", "0123456789abc"));
        let got = HttpFirmware::new(&url, "t").download(&digits_offer(), &dest, &mut |_| {});
        assert_eq!(got, Err(UpdateError::Corrupt));
    }

    #[test]
    fn download_translates_statuses() {
        let dir = TempDir::new("fw-status");
        let dest = dir.join("package.zip");
        let (url, _req) = serve(http("401 Unauthorized", ""));
        let got = HttpFirmware::new(&url, "t").download(&digits_offer(), &dest, &mut |_| {});
        assert_eq!(got, Err(UpdateError::Unauthorized));
    }

    /// Serves `chunks` of the body, `every` apart, on each connection.
    fn trickle(head: &'static str, chunks: Vec<&'static str>, every: Duration) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                crate::reader_hub::test_support::read_request(&mut reader);
                stream.write_all(head.as_bytes()).unwrap();
                for c in &chunks {
                    std::thread::sleep(every);
                    if stream.write_all(c.as_bytes()).is_err() {
                        break;
                    }
                }
            }
        });
        url
    }

    #[test]
    fn a_slow_download_outlasts_the_timeout_while_bytes_come() {
        let dir = TempDir::new("fw-slow");
        let dest = dir.join("package.zip");
        let head = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nConnection: close\r\n\r\n";
        let url = trickle(head, vec!["01", "23", "45", "67", "89"], Duration::from_millis(100));
        // 500 ms in all, never 200 ms without a byte.
        let fw = HttpFirmware::with_timeout(&url, "t", Duration::from_millis(200), Duration::ZERO);
        let got = fw.download(&digits_offer(), &dest, &mut |_| {}).unwrap();
        assert_eq!(got.sha256, DIGITS_SHA);
    }

    #[test]
    fn a_stalled_body_times_out() {
        let dir = TempDir::new("fw-stall");
        let dest = dir.join("package.zip");
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                crate::reader_hub::test_support::read_request(&mut reader);
                stream.write_all(&cut("0", 10)).unwrap();
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        let fw = HttpFirmware::with_timeout(&url, "t", Duration::from_millis(200), Duration::ZERO);
        assert_eq!(fw.download(&digits_offer(), &dest, &mut |_| {}), Err(UpdateError::Unreachable));
    }
}
