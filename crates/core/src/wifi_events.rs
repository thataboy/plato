//! The Wi-Fi event handling shared by the device and the emulator, around the pure `wifi`
//! manager. Each binary keeps its hardware part: carrying out the actions and reading its radio.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::{self, Thread};
use std::time::{Duration, Instant};
use chrono::Local;
use crate::context::Context;
use crate::reader_hub::{ui as reader_hub, worker::Notice};
use crate::view::{EntryId, Event};
use crate::wifi::{Action, Radio, Use, WifiManager};

const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// Follows the manager's radio: reports its changes, and has `WifiPoll` sent every 3 s while it
/// is not off. Off, there is no state to read and nothing to switch off, so the loop sleeps.
pub struct RadioWatch {
    radio: Radio,
    polling: Arc<AtomicBool>,
    poller: Thread,
}

impl RadioWatch {
    pub fn new(radio: Radio, hub: Sender<Event>) -> Self {
        let polling = Arc::new(AtomicBool::new(radio != Radio::Off));
        let on = polling.clone();
        let poller = thread::spawn(move || loop {
            if !on.load(Ordering::SeqCst) {
                thread::park();
            } else if hub.send(Event::WifiPoll).is_ok() {
                thread::sleep(POLL_INTERVAL);
            } else {
                break;
            }
        }).thread().clone();
        RadioWatch { radio, polling, poller }
    }

    /// Whether `radio`, the manager's, changed since the last call.
    pub fn changed(&mut self, radio: Radio) -> bool {
        if radio == self.radio {
            return false;
        }
        self.radio = radio;
        self.polling.store(radio != Radio::Off, Ordering::SeqCst);
        self.poller.unpark();
        true
    }
}

/// Handles `RequestNetwork`, `WifiPoll`, `SetWifiMode` and the sync's `WantWifi`: returns the
/// action to carry out and the reason to log with it. On `WifiPoll`, `read_radio` reads the
/// machine's radio, `None` when it can't be read now.
pub fn handle(evt: &Event, context: &mut Context, hub: &Sender<Event>,
              read_radio: impl FnOnce() -> Option<Radio>) -> (Option<Action>, &'static str) {
    let now = Instant::now();
    catch_up_off(&mut context.wifi, now);
    match *evt {
        Event::RequestNetwork(use_) => {
            let reason = if use_ == Use::Explicit { "gesture" } else { "fetcher" };
            // A one-off use: the idle delay covers the rest.
            match context.wifi.request(use_, now) {
                Ok(action) => {
                    context.wifi.release(now);
                    (action, reason)
                },
                Err(_) => {
                    eprintln!("wifi: {use_:?} use denied");
                    (None, reason)
                },
            }
        },
        Event::WifiPoll => {
            if context.wifi.radio() != Radio::Off {
                if let Some(radio) = read_radio() {
                    if context.wifi.observe(radio, now) {
                        hub.send(Event::Device(crate::input::DeviceEvent::NetUp)).ok();
                    } else if !matches!(context.wifi.radio(), Radio::Connected(_)) {
                        context.online = false;
                    }
                }
            }
            (context.wifi.tick(now), "idle")
        },
        Event::Select(EntryId::SetWifiMode(mode)) => {
            context.settings.wifi = mode;
            let action = context.wifi.set_mode(mode, now);
            reader_hub::mode_changed(context);
            (action, "setting")
        },
        Event::ReaderHub(Notice::WantWifi { on, manual }) => {
            let action = reader_hub::want_wifi(context, on, manual);
            (action, if manual { "manual sync" } else { "auto sync" })
        },
        _ => (None, ""),
    }
}

/// There is no `WifiPoll` while the radio is off: runs the `tick` it would have run, before
/// anything switches the radio on. Off, it switches nothing, but forgets a switch-off asked
/// while uses were in flight (`set_mode(Off)`) once they are released, which would otherwise cut
/// the next radio switched on at its first poll.
fn catch_up_off(wifi: &mut WifiManager, now: Instant) {
    if wifi.radio() == Radio::Off {
        wifi.tick(now);
    }
}

/// Records the connection `NetUp` reports, keeping a signal level the poll already read.
pub fn net_up(context: &mut Context) {
    if !matches!(context.wifi.radio(), Radio::Connected(_)) {
        context.wifi.observe(Radio::Connected(None), Instant::now());
    }
}

/// To call before carrying out `action`: logs it with its `reason`, and a switch-off ends the
/// connection.
pub fn announce(action: Action, reason: &str, context: &mut Context) {
    eprintln!("wifi: {} {action:?}: {reason}", Local::now().format("%Y-%m-%d %H:%M:%S"));
    if action == Action::SwitchOff {
        context.online = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use crate::wifi::WifiMode;

    #[test]
    fn a_switch_off_asked_during_a_use_does_not_cut_the_next_radio() {
        let t0 = Instant::now();
        let (mut wifi, _) = WifiManager::new(WifiMode::OnDemand, Duration::from_secs(180), Radio::Off, t0);
        assert_eq!(wifi.request(Use::Automatic, t0), Ok(Some(Action::SwitchOn)));
        // The switch-on failed: the radio is read off, so no more polls.
        wifi.observe(Radio::Off, t0);
        assert_eq!(wifi.set_mode(WifiMode::Off, t0), None);
        wifi.release(t0);
        catch_up_off(&mut wifi, t0);
        assert_eq!(wifi.request(Use::Explicit, t0), Ok(Some(Action::SwitchOn)));
        wifi.release(t0);
        assert_eq!(wifi.tick(t0), None);
    }

    #[test]
    fn polls_only_while_the_radio_is_not_off() {
        let short = Duration::from_millis(100);
        let (tx, rx) = mpsc::channel();
        let mut watch = RadioWatch::new(Radio::Off, tx);
        assert!(rx.recv_timeout(short).is_err());
        assert!(!watch.changed(Radio::Off));
        assert!(watch.changed(Radio::On));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(1)), Ok(Event::WifiPoll)));
        assert!(watch.changed(Radio::Off));
        // The poll in flight sleeps out its interval, then the loop stops.
        assert!(rx.recv_timeout(POLL_INTERVAL + short).is_err());
    }
}
