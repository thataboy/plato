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

/// A screenshot request: the path to write and where to send the outcome.
pub type ShotRequest = (String, Sender<Result<(), String>>);

pub fn start(path: &str, ty: Sender<DeviceEvent>) -> Receiver<ShotRequest> {
    let (shot_tx, shot_rx) = mpsc::channel();
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path).expect("can't bind the control socket");
    println!("Control socket listening on {}.", path);
    let start = Instant::now();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let ty = ty.clone();
            let shot_tx = shot_tx.clone();
            thread::spawn(move || serve(stream, ty, shot_tx, start));
        }
    });
    shot_rx
}

fn serve(stream: UnixStream, ty: Sender<DeviceEvent>, shot_tx: Sender<ShotRequest>, start: Instant) {
    let mut out = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let reply = match run(&line, &ty, &shot_tx, start) {
            Ok(detail) if detail.is_empty() => "ok".to_string(),
            Ok(detail) => format!("ok {}", detail),
            Err(e) => format!("err {}", e),
        };
        if writeln!(out, "{}", reply).is_err() {
            return;
        }
    }
}

fn run(line: &str, ty: &Sender<DeviceEvent>, shot_tx: &Sender<ShotRequest>, start: Instant) -> Result<String, String> {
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
        Some("shot") => {
            let path = words.get(1).ok_or("missing path")?.to_string();
            let (tx, rx) = mpsc::channel();
            shot_tx.send((path.clone(), tx)).map_err(|e| e.to_string())?;
            rx.recv_timeout(Duration::from_secs(5)).map_err(|e| e.to_string())??;
            Ok(path)
        },
        other => Err(format!("unknown command {:?}", other)),
    }
}
