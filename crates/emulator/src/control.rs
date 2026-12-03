//! Remote control for the emulator, so that a script (or an agent) can drive it headless.
//!
//! Enabled when `PLATO_CONTROL_SOCKET` names a Unix socket path. One command per connection
//! line, one reply line (`ok`, `ok <detail>` or `err <message>`):
//!
//! - `tap X Y`
//! - `hold X Y [MS]` (long press, default 1500 ms)
//! - `swipe X1 Y1 X2 Y2 [MS]` (default 300 ms)
//! - `button forward|backward|power|light|home [MS]` (press then release)
//! - `shot PATH` (saves the framebuffer as PNG)
//! - `state` (one JSON line, read-only: `view` is `home`, `reader` or `other`; `status` is the
//!   reader-hub status line or null; home adds `titles` (current directory) and `dirs` (the
//!   library's top directories); reader adds `path`, `page` and `pages`)
//!
//! Coordinates are framebuffer pixels.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};
use plato_core::input::{DeviceEvent, FingerStatus, ButtonCode, ButtonStatus};
use plato_core::geom::Point;
use plato_core::pt;
use plato_core::context::Context;
use plato_core::view::View;
use plato_core::view::home::Home;
use plato_core::view::reader::Reader;
use serde_json::json;

/// What only the main loop can answer.
pub enum Query {
    Shot(String),
    State,
}

/// A query and where to send its reply detail.
pub type Request = (Query, Sender<Result<String, String>>);

/// Answers a query on the main loop.
pub fn answer(query: Query, view: &dyn View, context: &mut Context) -> Result<String, String> {
    match query {
        Query::Shot(path) => context.fb.save(&path).map(|_| path).map_err(|e| e.to_string()),
        Query::State => Ok(state(view, context).to_string()),
    }
}

fn state(view: &dyn View, context: &Context) -> serde_json::Value {
    let status = plato_core::reader_hub::ui::status_text(context);
    if let Some(home) = view.downcast_ref::<Home>() {
        let titles: Vec<_> = home.visible_books().iter().map(|i| &i.title).collect();
        let (_, dirs) = context.library.list(&context.library.home, None, true);
        let dirs: Vec<_> = dirs.iter().filter_map(|d| d.file_name()).map(|d| d.to_string_lossy()).collect();
        json!({"view": "home", "status": status, "titles": titles, "dirs": dirs})
    } else if let Some(reader) = view.downcast_ref::<Reader>() {
        let (path, page, pages) = reader.location();
        json!({"view": "reader", "status": status, "path": path, "page": page, "pages": pages})
    } else {
        json!({"view": "other", "status": status})
    }
}

pub fn start(path: &str, ty: Sender<DeviceEvent>) -> Receiver<Request> {
    let (queries, shot_rx) = mpsc::channel();
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).expect("can't bind the control socket");
    println!("Control socket listening on {}.", path);
    let start = Instant::now();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let ty = ty.clone();
            let queries = queries.clone();
            thread::spawn(move || serve(stream, ty, queries, start));
        }
    });
    shot_rx
}

fn serve(stream: UnixStream, ty: Sender<DeviceEvent>, queries: Sender<Request>, start: Instant) {
    let mut out = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let reply = match run(&line, &ty, &queries, start) {
            Ok(detail) if detail.is_empty() => "ok".to_string(),
            Ok(detail) => format!("ok {}", detail),
            Err(e) => format!("err {}", e),
        };
        if writeln!(out, "{}", reply).is_err() {
            return;
        }
    }
}

fn run(line: &str, ty: &Sender<DeviceEvent>, queries: &Sender<Request>, start: Instant) -> Result<String, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let num = |i: usize| -> Result<i32, String> {
        words.get(i).ok_or(format!("missing argument {}", i))?
             .parse::<i32>().map_err(|e| e.to_string())
    };
    let opt_ms = |i: usize, default: u64| -> Result<u64, String> {
        words.get(i).map_or(Ok(default), |w| w.parse::<u64>().map_err(|e| e.to_string()))
    };
    let now = || start.elapsed().as_secs_f64();
    let finger = |status, position: Point| {
        ty.send(DeviceEvent::Finger { id: 0, status, position, time: now() }).ok();
    };
    match words.first().copied() {
        Some("tap") => {
            let p = pt!(num(1)?, num(2)?);
            finger(FingerStatus::Down, p);
            thread::sleep(Duration::from_millis(60));
            finger(FingerStatus::Up, p);
            Ok(String::new())
        },
        Some("hold") => {
            let p = pt!(num(1)?, num(2)?);
            finger(FingerStatus::Down, p);
            thread::sleep(Duration::from_millis(opt_ms(3, 1500)?));
            finger(FingerStatus::Up, p);
            Ok(String::new())
        },
        Some("swipe") => {
            let (a, b) = (pt!(num(1)?, num(2)?), pt!(num(3)?, num(4)?));
            let steps = 10;
            let pause = Duration::from_millis(opt_ms(5, 300)? / steps as u64);
            finger(FingerStatus::Down, a);
            for i in 1..=steps {
                thread::sleep(pause);
                let p = pt!(a.x + (b.x - a.x) * i / steps, a.y + (b.y - a.y) * i / steps);
                finger(if i == steps { FingerStatus::Up } else { FingerStatus::Motion }, p);
            }
            Ok(String::new())
        },
        Some("button") => {
            let code = match words.get(1).copied() {
                Some("forward") => ButtonCode::Forward,
                Some("backward") => ButtonCode::Backward,
                Some("power") => ButtonCode::Power,
                Some("light") => ButtonCode::Light,
                Some("home") => ButtonCode::Home,
                other => return Err(format!("unknown button {:?}", other)),
            };
            ty.send(DeviceEvent::Button { time: now(), code, status: ButtonStatus::Pressed }).ok();
            thread::sleep(Duration::from_millis(opt_ms(2, 80)?));
            ty.send(DeviceEvent::Button { time: now(), code, status: ButtonStatus::Released }).ok();
            Ok(String::new())
        },
        Some("rotate") => {
            let n = num(1)?;
            if !(0..4).contains(&n) {
                return Err(format!("rotation {} not in 0..4", n));
            }
            ty.send(DeviceEvent::RotateScreen(n as i8)).ok();
            Ok(String::new())
        },
        Some("shot") => {
            let path = words.get(1).ok_or("missing path")?.to_string();
            ask(queries, Query::Shot(path))
        },
        Some("state") => ask(queries, Query::State),
        other => Err(format!("unknown command {:?}", other)),
    }
}

fn ask(queries: &Sender<Request>, query: Query) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    queries.send((query, tx)).map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())?
}
