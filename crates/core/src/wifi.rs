use std::time::{Duration, Instant};
use serde::{Serialize, Deserialize};
use crate::settings::Settings;

/// Where the user wants the Wi-Fi radio: always on, switched on when something needs it, or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WifiMode {
    Always,
    #[default]
    OnDemand,
    Off,
}


/// The radio's actual state, as read on the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radio {
    Off,
    On,
    /// Signal level in `1..=3`, `None` when unknown.
    Connected(Option<u8>),
}

/// Who needs the network: a user gesture, or something the reader does by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    Explicit,
    Automatic,
}

/// What the caller must do to the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SwitchOn,
    SwitchOff,
    Scan,
}

/// An automatic use that may not switch the radio on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Denied;

/// Decides when the radio goes on and off. Pure: the caller reads the clock and the machine,
/// and carries out the returned actions.
#[derive(Debug)]
pub struct WifiManager {
    mode: WifiMode,
    idle_off: Duration,
    radio: Radio,
    uses: usize,
    last_use: Instant,
    /// Bumped by `suspend`, which forgets the uses.
    epoch: u32,
    /// Between `suspend` and `resume`: nothing switches the radio on.
    suspended: bool,
    /// Set by switching to `Off` while uses are in flight: the radio goes off once they are released.
    off_when_free: bool,
}

impl WifiManager {
    /// A radio already on is adopted as switched on on demand.
    pub fn new(mode: WifiMode, idle_off: Duration, radio: Radio, now: Instant) -> (Self, Option<Action>) {
        let mut manager = WifiManager { mode, idle_off, radio, uses: 0, last_use: now, epoch: 0, suspended: false, off_when_free: false };
        let action = manager.switch_on_if_always();
        (manager, action)
    }

    /// `new` with the mode and idle delay read from the settings.
    pub fn from_settings(settings: &Settings, radio: Radio, now: Instant) -> (Self, Option<Action>) {
        // An infinite or huge delay never switches off; a negative or NaN one at once.
        let idle_off = Duration::try_from_secs_f32(settings.wifi_idle_off.max(0.0) * 60.0).unwrap_or(Duration::MAX);
        Self::new(settings.wifi, idle_off, radio, now)
    }

    pub fn mode(&self) -> WifiMode {
        self.mode
    }

    pub fn radio(&self) -> Radio {
        self.radio
    }

    pub fn may_switch_on(&self, use_: Use) -> bool {
        use_ == Use::Explicit || self.mode != WifiMode::Off
    }

    /// Starts a use of the network, to be ended by `release`.
    pub fn request(&mut self, use_: Use, now: Instant) -> Result<Option<Action>, Denied> {
        if self.suspended {
            return Err(Denied);
        }
        let action = match self.radio {
            Radio::Connected(_) => None,
            Radio::On if use_ == Use::Explicit => Some(Action::Scan),
            Radio::On => None,
            Radio::Off if self.may_switch_on(use_) => {
                self.radio = Radio::On;
                Some(Action::SwitchOn)
            },
            Radio::Off => return Err(Denied),
        };
        self.uses += 1;
        self.last_use = now;
        Ok(action)
    }

    pub fn release(&mut self, now: Instant) {
        self.uses = self.uses.saturating_sub(1);
        self.last_use = now;
    }

    /// Records the state read on the machine. Returns true when the radio just got connected.
    pub fn observe(&mut self, radio: Radio, now: Instant) -> bool {
        let previous = self.radio;
        self.radio = radio;
        if radio == Radio::Off {
            self.off_when_free = false;
        }
        if previous == Radio::Off && radio != Radio::Off {
            self.last_use = now;
        }
        matches!(radio, Radio::Connected(_)) && !matches!(previous, Radio::Connected(_))
    }

    pub fn tick(&mut self, now: Instant) -> Option<Action> {
        let idle = self.mode != WifiMode::Always && now.duration_since(self.last_use) >= self.idle_off;
        if self.uses > 0 || !(idle || self.off_when_free) {
            return None;
        }
        self.switch_off()
    }

    /// Switching to `Off` cuts the radio at once, or when the uses in flight are released.
    /// Leaving `Always` for `OnDemand`, the radio follows the idle rule from `now`.
    pub fn set_mode(&mut self, mode: WifiMode, now: Instant) -> Option<Action> {
        self.mode = mode;
        self.last_use = now;
        self.off_when_free = mode == WifiMode::Off;
        self.tick(now).or_else(|| self.switch_on_if_always())
    }

    pub fn suspend(&mut self) -> Option<Action> {
        self.uses = 0;
        self.epoch = self.epoch.wrapping_add(1);
        self.suspended = true;
        self.switch_off()
    }

    fn switch_off(&mut self) -> Option<Action> {
        self.off_when_free = false;
        if self.radio == Radio::Off {
            return None;
        }
        self.radio = Radio::Off;
        Some(Action::SwitchOff)
    }

    pub fn resume(&mut self, now: Instant) -> Option<Action> {
        self.suspended = false;
        self.last_use = now;
        self.switch_on_if_always()
    }

    fn switch_on_if_always(&mut self) -> Option<Action> {
        if self.suspended || self.mode != WifiMode::Always || self.radio != Radio::Off {
            return None;
        }
        self.radio = Radio::On;
        Some(Action::SwitchOn)
    }
}

/// A use of the network held across events, released only if no `suspend` forgot it since.
#[derive(Debug, Default)]
pub struct Lease(Option<u32>);

impl Lease {
    /// Starts a use, unless this lease already holds one.
    pub fn take(&mut self, wifi: &mut WifiManager, use_: Use, now: Instant) -> Result<Option<Action>, Denied> {
        if self.0 == Some(wifi.epoch) {
            return Ok(None);
        }
        let action = wifi.request(use_, now)?;
        self.0 = Some(wifi.epoch);
        Ok(action)
    }

    pub fn release(&mut self, wifi: &mut WifiManager, now: Instant) {
        if self.0.take() == Some(wifi.epoch) {
            wifi.release(now);
        }
    }
}

/// Signal level `1..=3` from the "link quality" column of `/proc/net/wireless`
/// (the driver's scale tops out at 70): 1 up to 23, 2 up to 46, 3 above. Drivers that leave
/// the quality at 0 (MediaTek `wlan_drv_gen4m`) get it from the level column in dBm, on the
/// usual wireless-extensions scale (dBm + 110, capped at 70). `None` when the interface or the
/// value is missing.
pub fn signal_level(proc_net_wireless: &str, interface: &str) -> Option<u8> {
    let rest = proc_net_wireless.lines().find_map(|l| l.trim_start().strip_prefix(interface)?.strip_prefix(':'))?;
    let mut columns = rest.split_whitespace().skip(1).map(|c| c.trim_end_matches('.').parse::<f32>());
    let mut quality = columns.next()?.ok()?;
    if quality == 0.0 {
        if let Some(dbm) = columns.next().and_then(Result::ok).and_then(level_dbm) {
            quality = (dbm + 110.0).clamp(0.0, 70.0);
        }
    }
    Some(match quality {
        q if q <= 23.0 => 1,
        q if q <= 46.0 => 2,
        _ => 3,
    })
}

/// The level column in dBm: some drivers print it as an unsigned byte (209 for -47 dBm).
/// `None` for anything else that isn't a negative dBm, such as 0 for "no value".
fn level_dbm(level: f32) -> Option<f32> {
    match level {
        l if l < 0.0 => Some(l),
        l if l > 63.0 && l < 256.0 => Some(l - 256.0),
        _ => None,
    }
}

/// Whether `/proc/net/route` holds a default route (destination `00000000`) through `interface`.
pub fn has_default_route(proc_net_route: &str, interface: &str) -> bool {
    proc_net_route.lines().any(|l| {
        let mut f = l.split_whitespace();
        f.next() == Some(interface) && f.next() == Some("00000000")
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Duration = Duration::from_secs(180);

    fn manager(mode: WifiMode, radio: Radio, t0: Instant) -> WifiManager {
        WifiManager::new(mode, IDLE, radio, t0).0
    }

    #[test]
    fn explicit_always_allowed() {
        let t0 = Instant::now();
        for mode in [WifiMode::Always, WifiMode::OnDemand, WifiMode::Off] {
            let mut m = manager(mode, Radio::Off, t0);
            m.observe(Radio::Off, t0);
            assert!(m.may_switch_on(Use::Explicit));
            assert_eq!(m.request(Use::Explicit, t0), Ok(Some(Action::SwitchOn)));
        }
    }

    #[test]
    fn automatic_denied_when_off() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Off, Radio::Off, t0);
        assert!(!m.may_switch_on(Use::Automatic));
        assert_eq!(m.request(Use::Automatic, t0), Err(Denied));
    }

    #[test]
    fn automatic_allowed_on_demand() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        assert!(m.may_switch_on(Use::Automatic));
        assert_eq!(m.request(Use::Automatic, t0), Ok(Some(Action::SwitchOn)));
    }

    #[test]
    fn connected_radio_is_used_in_any_mode() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Off, Radio::Connected(Some(2)), t0);
        assert_eq!(m.request(Use::Automatic, t0), Ok(None));
    }

    #[test]
    fn explicit_on_unconnected_radio_scans() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::On, t0);
        assert_eq!(m.request(Use::Explicit, t0), Ok(Some(Action::Scan)));
    }

    #[test]
    fn idle_off_after_delay() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        assert_eq!(m.request(Use::Automatic, t0), Ok(Some(Action::SwitchOn)));
        m.observe(Radio::Connected(None), t0);
        m.release(t0);
        assert_eq!(m.tick(t0 + Duration::from_secs(179)), None);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn use_in_flight_blocks_idle_off() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        m.request(Use::Explicit, t0).unwrap();
        m.observe(Radio::Connected(None), t0);
        assert_eq!(m.tick(t0 + Duration::from_secs(3600)), None);
    }

    #[test]
    fn always_never_idles() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Always, Radio::Connected(Some(3)), t0);
        m.request(Use::Automatic, t0).unwrap();
        m.release(t0);
        assert_eq!(m.tick(t0 + Duration::from_secs(3600)), None);
    }

    #[test]
    fn always_switches_on_at_start() {
        let t0 = Instant::now();
        let (_, action) = WifiManager::new(WifiMode::Always, IDLE, Radio::Off, t0);
        assert_eq!(action, Some(Action::SwitchOn));
        let (_, action) = WifiManager::new(WifiMode::Always, IDLE, Radio::On, t0);
        assert_eq!(action, None);
    }

    #[test]
    fn adopts_live_radio() {
        let t0 = Instant::now();
        let (mut m, action) = WifiManager::new(WifiMode::Off, IDLE, Radio::Connected(None), t0);
        assert_eq!(action, None);
        assert_eq!(m.radio(), Radio::Connected(None));
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn suspend_resume() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Connected(None), t0);
        assert_eq!(m.suspend(), Some(Action::SwitchOff));
        assert_eq!(m.resume(t0), None);
        let mut m = manager(WifiMode::Always, Radio::Connected(None), t0);
        assert_eq!(m.suspend(), Some(Action::SwitchOff));
        assert_eq!(m.resume(t0), Some(Action::SwitchOn));
    }

    #[test]
    fn suspend_forgets_uses() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        m.request(Use::Automatic, t0).unwrap();
        m.suspend();
        m.resume(t0);
        m.request(Use::Explicit, t0).unwrap();
        m.observe(Radio::Connected(None), t0);
        m.release(t0);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn observe_reports_new_connection() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::On, t0);
        assert!(m.observe(Radio::Connected(Some(1)), t0));
        assert!(!m.observe(Radio::Connected(Some(2)), t0));
        assert_eq!(m.radio(), Radio::Connected(Some(2)));
    }

    #[test]
    fn mode_change_to_always_switches_on() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Off, Radio::Off, t0);
        assert_eq!(m.set_mode(WifiMode::Always, t0), Some(Action::SwitchOn));
        assert_eq!(m.mode(), WifiMode::Always);
    }

    #[test]
    fn leaving_always_starts_idle_rule() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Always, Radio::Connected(None), t0);
        let t1 = t0 + Duration::from_secs(3600);
        assert_eq!(m.set_mode(WifiMode::OnDemand, t1), None);
        assert_eq!(m.tick(t1 + Duration::from_secs(179)), None);
        assert_eq!(m.tick(t1 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn lease_from_before_suspend_releases_nothing() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        let mut old = Lease::default();
        old.take(&mut m, Use::Automatic, t0).unwrap();
        m.suspend();
        m.resume(t0);
        let mut new = Lease::default();
        new.take(&mut m, Use::Explicit, t0).unwrap();
        m.observe(Radio::Connected(None), t0);
        old.release(&mut m, t0);
        assert_eq!(m.tick(t0 + IDLE), None);
        new.release(&mut m, t0);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn lease_holds_one_use() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Connected(None), t0);
        let mut lease = Lease::default();
        lease.take(&mut m, Use::Automatic, t0).unwrap();
        lease.take(&mut m, Use::Automatic, t0).unwrap();
        lease.release(&mut m, t0);
        lease.release(&mut m, t0);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn suspended_denies_switching_on_until_resume() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Always, Radio::Connected(None), t0);
        m.suspend();
        assert_eq!(m.request(Use::Explicit, t0), Err(Denied));
        assert_eq!(m.set_mode(WifiMode::Always, t0), None);
        assert_eq!(m.resume(t0), Some(Action::SwitchOn));
        assert_eq!(m.request(Use::Explicit, t0), Ok(Some(Action::Scan)));
    }

    const WIRELESS: &str = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE
 face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22
 wlan0: 0000   54.  -56.  -256        0      0      0      0      0        0
";

    fn wireless(link: &str) -> String {
        WIRELESS.replace("54.", link)
    }

    #[test]
    fn signal_from_real_format() {
        assert_eq!(signal_level(WIRELESS, "wlan0"), Some(3));
    }

    #[test]
    fn signal_thresholds() {
        assert_eq!(signal_level(&wireless("1."), "wlan0"), Some(1));
        assert_eq!(signal_level(&wireless("23."), "wlan0"), Some(1));
        assert_eq!(signal_level(&wireless("24."), "wlan0"), Some(2));
        assert_eq!(signal_level(&wireless("46."), "wlan0"), Some(2));
        assert_eq!(signal_level(&wireless("47."), "wlan0"), Some(3));
    }

    // MediaTek wlan_drv_gen4m (Libra Colour): no link quality, the level is the dBm as an
    // unsigned byte (209 is -47 dBm, the RSSI wpa_cli reported there; Nickel showed full bars).
    #[test]
    fn signal_from_level_when_quality_is_zero() {
        // Lines from the Libra Colour's info.log, both formats it printed.
        assert_eq!(signal_level(" wlan0: 0000    0.  209.    0.       0      0      0      0      0        0\n", "wlan0"), Some(3));
        assert_eq!(signal_level(" wlan0: 0000    0   210     0        0      0      0      0      0        0\n", "wlan0"), Some(3));
        let gen4m = |level: &str| WIRELESS.replace("54.  -56.", &format!("0.  {level}"));
        assert_eq!(signal_level(&gen4m("190."), "wlan0"), Some(2));
        assert_eq!(signal_level(&gen4m("165."), "wlan0"), Some(1));
        assert_eq!(signal_level(&gen4m("-50."), "wlan0"), Some(3));
        assert_eq!(signal_level(&gen4m("0."), "wlan0"), Some(1));
        assert_eq!(signal_level(&gen4m("40."), "wlan0"), Some(1));
    }

    #[test]
    fn signal_missing_or_unreadable() {
        assert_eq!(signal_level(WIRELESS, "eth0"), None);
        assert_eq!(signal_level("", "wlan0"), None);
        assert_eq!(signal_level(&wireless("x"), "wlan0"), None);
        assert_eq!(signal_level(" wlan0: 0000", "wlan0"), None);
    }

    const ROUTE: &str = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\tWindow\tIRTT
wlan0\t00000000\t0100A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0
wlan0\t0000A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0
";

    #[test]
    fn default_route() {
        assert!(has_default_route(ROUTE, "wlan0"));
        let link_only: String = ROUTE.lines().filter(|l| !l.contains("\t00000000\t0100")).collect::<Vec<_>>().join("\n");
        assert!(!has_default_route(&link_only, "wlan0"));
        assert!(!has_default_route(ROUTE, "eth0"));
        assert!(!has_default_route("", "wlan0"));
    }

    #[test]
    fn off_cuts_an_idle_radio_at_once() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::OnDemand, Radio::Connected(None), t0);
        assert_eq!(m.set_mode(WifiMode::Off, t0), Some(Action::SwitchOff));
        assert_eq!(m.radio(), Radio::Off);
        let mut m = manager(WifiMode::OnDemand, Radio::Off, t0);
        assert_eq!(m.set_mode(WifiMode::Off, t0), None);
    }

    #[test]
    fn off_cuts_the_radio_when_the_last_use_ends() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Always, Radio::Connected(None), t0);
        m.request(Use::Automatic, t0).unwrap();
        m.request(Use::Explicit, t0).unwrap();
        assert_eq!(m.set_mode(WifiMode::Off, t0), None);
        m.release(t0);
        assert_eq!(m.tick(t0), None);
        m.release(t0);
        assert_eq!(m.tick(t0), Some(Action::SwitchOff));
        // Once off, a radio switched on by a gesture follows the idle rule again.
        assert_eq!(m.request(Use::Explicit, t0), Ok(Some(Action::SwitchOn)));
        m.observe(Radio::Connected(None), t0);
        m.release(t0);
        assert_eq!(m.tick(t0 + Duration::from_secs(179)), None);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }

    #[test]
    fn leaving_off_keeps_the_radio() {
        let t0 = Instant::now();
        let mut m = manager(WifiMode::Always, Radio::Connected(None), t0);
        m.request(Use::Explicit, t0).unwrap();
        m.set_mode(WifiMode::Off, t0);
        assert_eq!(m.set_mode(WifiMode::OnDemand, t0), None);
        m.release(t0);
        assert_eq!(m.tick(t0), None);
        assert_eq!(m.tick(t0 + IDLE), Some(Action::SwitchOff));
    }
}
