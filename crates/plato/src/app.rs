use std::fs::File;
use std::env;
use std::thread;
use std::process::{Command, Stdio};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use plato_core::wifi::{self, Action, Radio, WifiManager};
use plato_core::wifi_events::{self, RadioWatch};
use plato_core::anyhow::{Error, Context as ResultExt, format_err};
use plato_core::chrono::Local;
use plato_core::framebuffer::{Framebuffer, UpdateMode};
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::framebuffer::{KoboFramebuffer1, KoboFramebuffer2};
use plato_core::view::{View, Event, EntryId, EntryKind, ViewId, AppCmd, RenderData, RenderQueue, UpdateData};
use plato_core::view::{handle_event, process_render_queue, wait_for_all};
use plato_core::view::image_viewer::ImageViewer;
use plato_core::view::common::{locate, locate_by_id, transfer_notifications, overlapping_rectangle};
use plato_core::view::common::{toggle_input_history_menu, toggle_keyboard_layout_menu};
use plato_core::view::frontlight::FrontlightWindow;
use plato_core::view::menu::{Menu, MenuKind};
use plato_core::view::dictionary::Dictionary as DictionaryApp;
use plato_core::view::calculator::Calculator;
use plato_core::view::sketch::Sketch;
use plato_core::view::touch_events::TouchEvents;
use plato_core::view::rotation_values::RotationValues;
use plato_core::document::sys_info_as_html;
use plato_core::input::{DeviceEvent, FingerStatus, PowerSource, ButtonCode, ButtonStatus, VAL_RELEASE, VAL_PRESS};
use plato_core::input::{usb_events, display_rotate_event, button_scheme_event};
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::input::{raw_events, device_events};
use plato_core::gesture::{GestureEvent, gesture_events};
use plato_core::helpers::{load_toml, save_toml};
use plato_core::settings::{LastBook, ButtonScheme, Settings, SETTINGS_PATH, RotationLock, IntermKind};
use plato_core::frontlight::{Frontlight, StandardFrontlight, NaturalFrontlight, PremixedFrontlight};
use plato_core::lightsensor::{LightSensor, KoboLightSensor};
use plato_core::battery::Battery;
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::battery::KoboBattery;
use plato_core::geom::{Rectangle, DiagDir, Region};
use plato_core::view::home::Home;
use plato_core::view::reader::Reader;
use plato_core::view::dialog::Dialog;
use plato_core::view::intermission::Intermission;
use plato_core::view::notification::Notification;
use plato_core::device::{CURRENT_DEVICE, Orientation, FrontlightKind};
use plato_core::library::Library;
use plato_core::font::Fonts;
use plato_core::rtc::Rtc;
use plato_core::context::Context;
use plato_core::reader_hub::{ui as reader_hub, worker::Notice};
use plato_core::view::translate::Translate;
use plato_core::view::wikipedia::Wiki;

#[cfg(all(target_arch = "arm", target_env = "musl"))]
use plato_core::framebuffer::voyage::VoyageFramebuffer;

const VOYAGE: bool = cfg!(all(target_arch = "arm", target_env = "musl"));
pub const APP_NAME: &str = "Plato";
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
const FB_DEVICE: &str = "/dev/fb0";
const RTC_DEVICE: &str = "/dev/rtc0";
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
const TOUCH_INPUTS: [&str; 5] = ["/dev/input/by-path/platform-2-0010-event",
                                 "/dev/input/by-path/platform-1-0038-event",
                                 "/dev/input/by-path/platform-1-0010-event",
                                 "/dev/input/by-path/platform-0-0010-event",
                                 "/dev/input/event1"];
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
const BUTTON_INPUTS: [&str; 4] = ["/dev/input/by-path/platform-gpio-keys-event",
                                  "/dev/input/by-path/platform-ntx_event0-event",
                                  "/dev/input/by-path/platform-mxckpd-event",
                                  "/dev/input/event0"];
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
const POWER_INPUTS: [&str; 3] = ["/dev/input/by-path/platform-bd71828-pwrkey.6.auto-event",
                                 "/dev/input/by-path/platform-bd71828-pwrkey.4.auto-event",
                                 "/dev/input/by-path/platform-bd71828-pwrkey-event"];


const BATTERY_REFRESH_INTERVAL: Duration = Duration::from_secs(299);
const AUTO_SUSPEND_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
const SUSPEND_WAIT_DELAY: Duration = Duration::from_secs(15);
const PREPARE_SUSPEND_WAIT_DELAY: Duration = Duration::from_secs(3);

struct Task {
    id: TaskId,
    _chan: Receiver<()>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum TaskId {
    CheckBattery,
    PrepareSuspend,
    Suspend,
}

struct HistoryItem {
    view: Box<dyn View>,
    rotation: i8,
    monochrome: bool,
    dithered: bool,
}

/// Also the action to carry out for the Wi-Fi manager's start.
fn build_context(fb: Box<dyn Framebuffer>, stock_power: bool) -> Result<(Context, Option<Action>), Error> {
    let rtc = if VOYAGE { None } else { Rtc::new(RTC_DEVICE)
                  .map_err(|e| eprintln!("Can't open RTC device: {:#}.", e))
                  .ok() };
    let path = Path::new(SETTINGS_PATH);
    let mut settings = if path.exists() {
        load_toml::<Settings, _>(path).context("can't load settings")?
    } else {
        Default::default()
    };

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    crate::kindle::prepare_settings(&mut settings);

    reader_hub::declare_library(&mut settings);
    if settings.libraries.is_empty() {
        return Err(format_err!("no libraries found"));
    }

    if settings.selected_library >= settings.libraries.len() {
        settings.selected_library = 0;
    }

    let library_settings = &settings.libraries[settings.selected_library];
    let library = Library::new(&library_settings.path, library_settings.mode)?;

    let library = if let Some((index, last)) = settings.last_book.as_ref()
        .filter(|_| settings.resume_reading && settings.resume_in_book)
        .and_then(|last| settings.libraries.iter()
            .position(|lib| lib.path == last.library)
            .filter(|&index| index != settings.selected_library)
            .map(|index| (index, last)))
    {
        let target = &settings.libraries[index];
        // A removable library may be unavailable. Keep the selected library
        // unless the previous book is still present and can be resumed.
        if target.path.is_dir() {
            match Library::new(&target.path, target.mode) {
                Ok(previous) if previous.resume_book(&last.path).is_some() => {
                    settings.selected_library = index;
                    previous
                }
                _ => library,
            }
        } else {
            library
        }
    } else {
        library
    };

    let fonts = Fonts::load().context("can't load fonts")?;

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let battery: Box<dyn Battery> = Box::new(crate::kindle::KindleBattery::new()?);
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let battery = Box::new(KoboBattery::new().context("can't create battery")?) as Box<dyn Battery>;

    let lightsensor = if CURRENT_DEVICE.has_lightsensor() {
        Box::new(KoboLightSensor::new().context("can't create light sensor")?) as Box<dyn LightSensor>
    } else {
        Box::new(0u16) as Box<dyn LightSensor>
    };

    let levels = settings.frontlight_levels;
    let frontlight = if VOYAGE {
        Box::new(levels) as Box<dyn Frontlight>
    } else { match CURRENT_DEVICE.frontlight_kind() {
        FrontlightKind::Standard => Box::new(StandardFrontlight::new(levels.intensity)
                                        .context("can't create standard frontlight")?) as Box<dyn Frontlight>,
        FrontlightKind::Natural => Box::new(NaturalFrontlight::new(levels.intensity, levels.warmth)
                                        .context("can't create natural frontlight")?) as Box<dyn Frontlight>,
        FrontlightKind::Premixed => Box::new(PremixedFrontlight::new(levels.intensity, levels.warmth)
                                        .context("can't create premixed frontlight")?) as Box<dyn Frontlight>,
    } };

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let frontlight = if stock_power {
            let frontlight: Box<dyn Frontlight> = Box::new(crate::kindle::KindleFrontlight::read()?);
            let levels = frontlight.levels();
            settings.frontlight = levels.intensity > 0.0;
            if settings.frontlight {
                settings.frontlight_levels = levels;
            }
            frontlight
    } else { frontlight };
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let _ = stock_power;

    // The Voyage reports its radio through `VoyageWifi`.
    let radio = if VOYAGE { Radio::Off } else { read_radio() };
    let (wifi, action) = WifiManager::from_settings(&settings, radio, Instant::now());
    Ok((Context::new(fb, rtc, library, settings,
                     fonts, battery, frontlight, lightsensor, wifi), action))
}

fn schedule_task(id: TaskId, event: Event, delay: Duration, hub: &Sender<Event>, tasks: &mut Vec<Task>) {
    let (ty, ry) = mpsc::channel();
    let hub2 = hub.clone();
    tasks.retain(|task| task.id != id);
    tasks.push(Task { id, _chan: ry });
    thread::spawn(move || {
        thread::sleep(delay);
        if ty.send(()).is_ok() {
            hub2.send(event).ok();
        }
    });
}

fn resume(id: TaskId, tasks: &mut Vec<Task>, view: &mut dyn View, hub: &Sender<Event>, rq: &mut RenderQueue, context: &mut Context, voyage_wifi: Option<&Sender<bool>>) {
    if id == TaskId::Suspend {
        tasks.retain(|task| task.id != TaskId::Suspend);
        if context.settings.frontlight {
            let levels = context.settings.frontlight_levels;
            context.frontlight.set_warmth(levels.warmth);
            context.frontlight.set_intensity(levels.intensity);
        }
        let action = context.wifi.resume(Instant::now());
        apply_wifi(action, "wake-up", context, voyage_wifi);
    }
    if id == TaskId::Suspend || id == TaskId::PrepareSuspend {
        tasks.retain(|task| task.id != TaskId::PrepareSuspend);
        if let Some(index) = locate::<Intermission>(view) {
            let rect = *view.child(index).rect();
            view.children_mut().remove(index);
            rq.add(RenderData::expose(rect, UpdateMode::Full));
        }
        hub.send(Event::ClockTick).ok();
        hub.send(Event::BatteryTick).ok();
    }
}

fn power_off(view: &mut dyn View, history: &mut Vec<HistoryItem>, updating: &mut Vec<UpdateData>, context: &mut Context) {
    let (tx, _rx) = mpsc::channel();
    view.handle_event(&Event::Back, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), context);
    while let Some(mut item) = history.pop() {
        item.view.handle_event(&Event::Back, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), context);
    }
    let interm = Intermission::new(context.fb.rect(), IntermKind::PowerOff, context);
    wait_for_all(updating, context);
    interm.render(context.fb.as_mut(), *interm.rect(), &mut context.fonts);
    context.fb.update(interm.rect(), UpdateMode::Full).ok();
}

type Job = Box<dyn FnOnce() + Send>;

/// Runs the Kobo's Wi-Fi scripts one after the other, off the UI thread: switching the radio on
/// takes seconds.
static WIFI_SCRIPTS: LazyLock<Sender<Job>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    thread::spawn(move || rx.into_iter().for_each(|job| job()));
    tx
});
/// Scripts sent and not finished yet: meanwhile the interface's state is in flux.
static WIFI_SCRIPTS_PENDING: AtomicUsize = AtomicUsize::new(0);

/// Waits until the Wi-Fi scripts sent so far have run.
fn wait_for_wifi_scripts() {
    let (done, finished) = mpsc::channel();
    WIFI_SCRIPTS.send(Box::new(move || { done.send(()).ok(); })).ok();
    finished.recv().ok();
}

/// Carries out what the Wi-Fi manager decided, and logs it with its `reason`. The manager's
/// state is updated at once; the Kobo's scripts run later, in order, on their own thread.
fn apply_wifi(action: Option<Action>, reason: &str, context: &mut Context, voyage_wifi: Option<&Sender<bool>>) {
    let Some(action) = action else { return };
    wifi_events::announce(action, reason, context);
    if let Some(wifi) = voyage_wifi {
        // The Kindle looks for its networks by itself.
        if action != Action::Scan {
            wifi.send(action == Action::SwitchOn).ok();
        }
        return;
    }
    WIFI_SCRIPTS_PENDING.fetch_add(1, Ordering::SeqCst);
    WIFI_SCRIPTS.send(Box::new(move || {
        run_wifi_script(action);
        WIFI_SCRIPTS_PENDING.fetch_sub(1, Ordering::SeqCst);
    })).ok();
}

fn run_wifi_script(action: Action) {
    match action {
        Action::SwitchOn => {
            Command::new("scripts/wifi-enable.sh").status().ok();
        },
        Action::SwitchOff => {
            Command::new("scripts/wifi-disable.sh").status().ok();
        },
        Action::Scan => {
            // Fails quietly if the interface is still coming up.
            let interface = env::var("INTERFACE").unwrap_or_default();
            for command in ["scan", "reassociate"] {
                Command::new("wpa_cli").args(["-i", &interface, command])
                       .stdout(Stdio::null()).stderr(Stdio::null())
                       .status().ok();
            }
        },
    }
}

/// The Kobo's radio: on when its interface is up, connected when it has a default route.
fn read_radio() -> Radio {
    let Ok(interface) = env::var("INTERFACE") else { return Radio::Off };
    let up = std::fs::read_to_string(format!("/sys/class/net/{interface}/flags")).ok()
                .and_then(|f| i64::from_str_radix(f.trim().trim_start_matches("0x"), 16).ok())
                .is_some_and(|flags| flags & 1 != 0);
    if !up {
        return Radio::Off;
    }
    let routed = std::fs::read_to_string("/proc/net/route")
                     .is_ok_and(|r| wifi::has_default_route(&r, &interface));
    if routed {
        let level = std::fs::read_to_string("/proc/net/wireless").ok()
                        .and_then(|w| wifi::signal_level(&w, &interface));
        Radio::Connected(level)
    } else {
        Radio::On
    }
}

/// Logs what the driver reports about the signal, once per connection: the signal level shown
/// comes from `/proc/net/wireless`, whose scale differs between Wi-Fi drivers.
fn log_signal() {
    thread::spawn(|| {
        let interface = env::var("INTERFACE").unwrap_or_default();
        let wireless = std::fs::read_to_string("/proc/net/wireless").unwrap_or_default();
        let line = wireless.lines().find(|l| l.trim_start().starts_with(&format!("{interface}:")))
                           .unwrap_or("none").trim().to_string();
        let poll = Command::new("wpa_cli").args(["-i", &interface, "signal_poll"]).output()
                          .map(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().collect::<Vec<_>>().join(" "))
                          .unwrap_or_default();
        eprintln!("wifi: {} signal: /proc/net/wireless: {line}; signal_poll: {poll}",
                  Local::now().format("%Y-%m-%d %H:%M:%S"));
    });
}

#[derive(PartialEq, Eq)]
enum VoyageMotion {
    Finger(i32),
    Slider(plato_core::view::SliderId),
}

fn voyage_motion(event: &Event) -> Option<VoyageMotion> {
    match *event {
        Event::Device(DeviceEvent::Finger { id, status: FingerStatus::Motion, .. }) =>
            Some(VoyageMotion::Finger(id)),
        Event::Slider(id, _, FingerStatus::Motion) => Some(VoyageMotion::Slider(id)),
        _ => None,
    }
}

fn ask_voyage_usb(view: &mut dyn View, rq: &mut RenderQueue, context: &mut Context, reopen: bool) {
    if locate_by_id(view, ViewId::ShareDialog).is_none() {
        let dialog = Dialog::new(
            ViewId::ShareDialog,
            Some(Event::VoyageConnectUsb { reopen }),
            "Connect to USB storage?".into(),
            context,
        );
        rq.add(RenderData::new(dialog.id(), *dialog.rect(), UpdateMode::Gui));
        view.children_mut().push(Box::new(dialog));
    }
}

#[derive(PartialEq)]
enum ExitStatus {
    Quit,
    VoyageUsb { reenter: bool },
    Restart,
    Share,
    Reboot,
    PowerOff,
}

pub fn run() -> Result<(), Error> {
    let mut inactive_since = Instant::now();
    // Set while a MediaTek Kobo waits for its cable to go before sleeping.
    let mut suspend_deferred = false;
    let mut exit_status = ExitStatus::Quit;

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let (mut fb, voyage_rotation) = {
        let framebuffer = VoyageFramebuffer::open(plato_core::device::kindle::current()?)?;
        let rotation = framebuffer.rotation_handle();
        (Box::new(framebuffer) as Box<dyn Framebuffer>, rotation)
    };
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let mut fb: Box<dyn Framebuffer> = if CURRENT_DEVICE.mark() != 8 {
        Box::new(KoboFramebuffer1::new(FB_DEVICE).context("can't create framebuffer")?)
    } else {
        Box::new(KoboFramebuffer2::new(FB_DEVICE).context("can't create framebuffer")?)
    };

    let initial_rotation = CURRENT_DEVICE.transformed_rotation(fb.rotation());
    let startup_rotation = CURRENT_DEVICE.startup_rotation();
    if !CURRENT_DEVICE.has_gyroscope() && initial_rotation != startup_rotation {
        fb.set_rotation(startup_rotation).ok();
    }

    let stock_power = VOYAGE && env::var("PLATO_VOYAGE_POWER").as_deref() == Ok("stock");
    let (mut context, wifi_action) = build_context(fb, stock_power).context("can't build context")?;

    context.plugged = context.battery.status().is_ok_and(|v| v[0].is_wired());

    let usb_result = env::var("PLATO_USB_RESULT").unwrap_or_default();
    let import = if usb_result == "done" {
        context.settings.import.unshare_trigger
    } else {
        context.settings.import.startup_trigger
    };
    if import {
        context.batch_import();
    }
    context.load_dictionaries();
    context.load_keyboard_layouts();

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let voyage_buttons = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
        context.settings.button_scheme == ButtonScheme::Inverted,
    ));
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let (raw_sender, touch_screen) = (
        None::<Sender<plato_core::input::InputEvent>>,
        gesture_events(plato_core::input::voyage::events(plato_core::device::kindle::current()?, voyage_buttons.clone(), voyage_rotation, !stock_power)?),
    );
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let (raw_sender, touch_screen) = {
        let mut paths = Vec::new();
        for ti in &TOUCH_INPUTS {
            if Path::new(ti).exists() {
                paths.push(ti.to_string());
                break;
            }
        }
        for bi in &BUTTON_INPUTS {
            if Path::new(bi).exists() {
                paths.push(bi.to_string());
                break;
            }
        }
        for pi in &POWER_INPUTS {
            if Path::new(pi).exists() {
                paths.push(pi.to_string());
                break;
            }
        }

        let (sender, raw_receiver) = raw_events(paths);
        (Some(sender), gesture_events(device_events(raw_receiver, context.display, context.settings.button_scheme)))

    };

    let (tx, rx) = mpsc::channel();
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let voyage_wifi = Some(crate::kindle::wifi_worker(tx.clone()));
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let voyage_wifi = None::<Sender<bool>>;
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let mut voyage_usb_seen = stock_power
        && plato_core::input::voyage::cable_present().unwrap_or(context.plugged);
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let mut voyage_usb_pending = false;
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let _stock_events = if stock_power {
        let (stock_tx, stock_rx) = mpsc::channel();
        let listeners = plato_core::input::voyage::StockEvents::listen(stock_tx)?;
        let events = tx.clone();
        thread::spawn(move || {
            for event in stock_rx {
                if events.send(Event::Device(event)).is_err() { break; }
            }
        });
        Some(listeners)
    } else { None };
    let tx2 = tx.clone();

    thread::spawn(move || {
        while let Ok(evt) = touch_screen.recv() {
            tx2.send(evt).ok();
        }
    });

    if !VOYAGE {
        let usb_port = usb_events();
        let tx3 = tx.clone();
        thread::spawn(move || {
            while let Ok(evt) = usb_port.recv() {
                tx3.send(Event::Device(evt)).ok();
            }
        });
    } else if !stock_power {
        let timeout = tx.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_secs(180));
            timeout.send(Event::Select(EntryId::Quit)).ok();
        });
    }

    let tx4 = tx.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(plato_core::view::wall_clock::until_next_minute());
            tx4.send(Event::ClockTick).ok();
        }
    });

    let tx5 = tx.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(BATTERY_REFRESH_INTERVAL);
            tx5.send(Event::BatteryTick).ok();
        }
    });

    if context.settings.auto_suspend > 0.0 {
        let tx6 = tx.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(AUTO_SUSPEND_REFRESH_INTERVAL);
                tx6.send(Event::MightSuspend).ok();
            }
        });
    }

    context.fb.set_inverted(context.settings.inverted);

    apply_wifi(wifi_action, "start", &mut context, voyage_wifi.as_ref());
    let mut radio_watch = RadioWatch::new(context.wifi.radio(), tx.clone());

    if !stock_power {
        if context.settings.frontlight {
            let levels = context.settings.frontlight_levels;
            context.frontlight.set_warmth(levels.warmth);
            context.frontlight.set_intensity(levels.intensity);
        } else {
            context.frontlight.set_intensity(0.0);
            context.frontlight.set_warmth(0.0);
        }
    }

    let mut tasks: Vec<Task> = Vec::new();
    let mut history: Vec<HistoryItem> = Vec::new();
    let startup_book = if context.settings.resume_reading && context.settings.resume_in_book {
        context.settings.last_book.as_ref()
            .filter(|last| last.library == context.library.home)
            .and_then(|last| context.library.resume_book(&last.path))
    } else {
        None
    };
    context.settings.resume_in_book = false;

    let mut rq = RenderQueue::new();
    let mut updating = Vec::new();
    if startup_book.is_some() {
        let mut splash = plato_core::view::filler::Filler::new(context.fb.rect(), plato_core::color::WHITE);
        splash.children_mut().push(Box::new(Notification::new(
            "Resume reading...".to_string(), &tx, &mut rq, &mut context,
        )));
        process_render_queue(&splash, &mut rq, &mut context, &mut updating);
        wait_for_all(&mut updating, &mut context);
    }
    reader_hub::start(&mut context, &tx);
    let mut view: Box<dyn View> = Box::new(Home::new(context.fb.rect(), &tx, &mut rq, &mut context)?);
    let mut resuming = startup_book.is_some();
    if resuming {
        // Keep the library as the Back destination without drawing it on startup.
        rq.clear();
    }

    println!("\n\n{} is running on {}.", APP_NAME,
                                            CURRENT_DEVICE.model);
    println!("The framebuffer resolution is {} by {}.", context.fb.rect().width(),
                                                        context.fb.rect().height());

    let mut bus = VecDeque::with_capacity(4);

    schedule_task(TaskId::CheckBattery, Event::CheckBattery,
                  BATTERY_REFRESH_INTERVAL, &tx, &mut tasks);
    tx.send(Event::WakeUp).ok();
    if usb_result == "failed" {
        tx.send(Event::Notify("Could not start USB sharing. See info.log.".to_string())).ok();
    }

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let (mut stock_asleep, mut wake_generation) = (false, 0u32);
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let mut last_stock_activity: Option<Instant> = None;
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let mut stock_suspend_baseline = None;
    let mut next_event = startup_book.map(|book| Event::Open(Box::new(book)));
    // The radio check runs once the previous event is fully handled, whichever way its arm ended.
    let mut signal_logged = !VOYAGE && matches!(context.wifi.radio(), Radio::Connected(_));
    if signal_logged {
        log_signal();
    }
    while let Some(mut evt) = next_event.take().or_else(|| {
        if radio_watch.changed(context.wifi.radio()) {
            let connected = matches!(context.wifi.radio(), Radio::Connected(_));
            if connected && !signal_logged && !VOYAGE {
                log_signal();
            }
            signal_logged = connected;
            return Some(Event::WifiChanged);
        }
        rx.recv().ok()
    }) {
        #[cfg(feature = "page-profiling")]
        let _tap = if let Event::ProfileTap(point, released) = evt {
            evt = Event::Gesture(GestureEvent::Tap(point));
            Some(plato_core::tap_profile::Tap::begin(released))
        } else {
            None
        };
        if VOYAGE {
            if let Some(motion) = voyage_motion(&evt) {
                // If a refresh fell behind, skip obsolete intermediate moves.
                // Keep release, presses, and other fingers in their original order.
                for _ in 0..64 {
                    let Ok(next) = rx.try_recv() else { break };
                    if voyage_motion(&next).as_ref() == Some(&motion) {
                        evt = next;
                    } else {
                        next_event = Some(next);
                        break;
                    }
                }
            }
        }
        if let Event::Device(DeviceEvent::VoyageWifi { enabled, online }) = evt {
            let radio = match (enabled, online) {
                (_, true) => Radio::Connected(None),
                (true, false) => Radio::On,
                (false, false) => Radio::Off,
            };
            context.wifi.observe(radio, Instant::now());
            if !online {
                context.online = false;
            } else if !context.online {
                // `NetUp` sets `online`.
                tx.send(Event::Device(DeviceEvent::NetUp)).ok();
            }
            continue;
        }
        #[cfg(all(target_arch = "arm", target_env = "musl"))]
        if stock_power {
            match evt {
                Event::Device(DeviceEvent::VoyageSleep) => {
                    wake_generation = wake_generation.wrapping_add(1);
                    if !stock_asleep {
                        stock_asleep = true;
                        stock_suspend_baseline = plato_core::input::voyage::suspended_seconds();
                        view.handle_event(&Event::Suspend, &tx, &mut bus, &mut rq, &mut context);
                        context.library.flush();
                        if let Err(error) = save_toml(&context.settings, Path::new(SETTINGS_PATH)) {
                            eprintln!("Voyage sleep settings save failed: {error:#}");
                        }
                        rq = RenderQueue::new();
                        bus.clear();
                        plato_core::input::voyage::set_stock_window_manager(true)?;
                        eprintln!("Voyage reader paused for stock screensaver.");
                    }
                    continue;
                }
                Event::Device(DeviceEvent::VoyageWake) => {
                    if stock_asleep {
                        wake_generation = wake_generation.wrapping_add(1);
                        let generation = wake_generation;
                        let events = tx.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(850));
                            events.send(Event::Device(DeviceEvent::VoyageWakeSettled(generation))).ok();
                        });
                    }
                    continue;
                }
                Event::Device(DeviceEvent::VoyageWakeSettled(generation)) => {
                    if stock_asleep && generation == wake_generation {
                        plato_core::input::voyage::set_stock_window_manager(false)?;
                        stock_asleep = false;
                        if let (Some(before), Some(after)) = (
                            stock_suspend_baseline.take(),
                            plato_core::input::voyage::suspended_seconds(),
                        ) {
                            eprintln!("Voyage kernel suspend time: {:.2}s", (after - before).max(0.0));
                        }
                        context.frontlight.restore();
                        rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
                        process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        tx.send(Event::ClockTick).ok();
                        tx.send(Event::BatteryTick).ok();
                        eprintln!("Voyage reader redrawn after stock wake.");
                        if std::mem::take(&mut voyage_usb_pending) {
                            ask_voyage_usb(view.as_mut(), &mut rq, &mut context, false);
                            process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        }
                    }
                    continue;
                }
                Event::Device(DeviceEvent::Plug(PowerSource::Host)) => {
                    if !voyage_usb_seen && plato_core::input::voyage::cable_present() != Some(false) {
                        voyage_usb_seen = true;
                        eprintln!("Voyage USB connection detected. Waiting for confirmation.");
                        if stock_asleep {
                            voyage_usb_pending = true;
                        } else {
                            ask_voyage_usb(view.as_mut(), &mut rq, &mut context, false);
                            process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        }
                    }
                    continue;
                }
                Event::Device(DeviceEvent::Unplug(source)) => {
                    context.plugged = false;
                    if source == PowerSource::Host || plato_core::input::voyage::cable_present() == Some(false) {
                        voyage_usb_seen = false;
                        voyage_usb_pending = false;
                        if let Some(index) = locate_by_id(view.as_ref(), ViewId::ShareDialog) {
                            let rect = *view.child(index).rect();
                            view.children_mut().remove(index);
                            if !stock_asleep {
                                context.frontlight.restore();
                                rq.add(RenderData::expose(rect, UpdateMode::Gui));
                                process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                            }
                        }
                    }
                    tx.send(Event::BatteryTick).ok();
                    continue;
                }
                Event::Device(DeviceEvent::Plug(PowerSource::Wall)) => {
                    context.plugged = true;
                    tx.send(Event::BatteryTick).ok();
                    continue;
                }
                Event::Device(DeviceEvent::VoyageMonitorLost) => {
                    eprintln!("Voyage system event listener stopped. Returning to stock.");
                    tx.send(Event::Select(EntryId::Quit)).ok();
                    continue;
                }
                Event::Select(EntryId::Quit) => {}
                _ if stock_asleep => continue,
                Event::Device(DeviceEvent::Finger { status: plato_core::input::FingerStatus::Down, .. })
                | Event::Device(DeviceEvent::Button { status: ButtonStatus::Pressed, .. }) => {
                    if last_stock_activity.is_none_or(|when| when.elapsed() >= Duration::from_secs(60)) {
                        last_stock_activity = Some(Instant::now());
                        thread::spawn(crate::kindle::note_activity);
                    }
                }
                _ => {}
            }
        }
        if VOYAGE {
            match evt {
                Event::Device(DeviceEvent::Button { code: ButtonCode::Power, status: ButtonStatus::Released, .. })
                | Event::Select(EntryId::Quit)
                | Event::VoyageConnectUsb { .. } => {
                    #[cfg(all(target_arch = "arm", target_env = "musl"))]
                    if let Event::VoyageConnectUsb { reopen } = evt {
                        if plato_core::input::voyage::cable_present() == Some(false)
                            || (reopen && !plato_core::input::voyage::usb_host_present())
                        {
                            tx.send(Event::Notify("Connect the Kindle to your computer first.".into())).ok();
                            continue;
                        }
                        exit_status = ExitStatus::VoyageUsb { reenter: reopen };
                        eprintln!("Voyage USB handoff confirmed.");
                    }
                    // Reader handles Back by persisting its reading position.
                    view.handle_event(&Event::Back, &tx, &mut bus, &mut rq, &mut context);
                    for item in &mut history {
                        item.view.handle_event(&Event::Back, &tx, &mut bus, &mut rq, &mut context);
                    }
                    break;
                }
                Event::Device(DeviceEvent::Button { code: ButtonCode::Power, .. })
                | Event::Gesture(GestureEvent::HoldButtonLong(ButtonCode::Power))
                | Event::Device(DeviceEvent::CoverOn | DeviceEvent::CoverOff | DeviceEvent::Plug(_) | DeviceEvent::Unplug(_))
                | Event::PrepareSuspend | Event::Suspend | Event::MightSuspend
                | Event::PrepareShare | Event::Share | Event::Select(EntryId::Reboot) => continue,
                _ => {}
            }
        }
        reader_hub::on_app_event(&evt, view.as_mut(), &tx, &mut rq, &mut context);
        match evt {
            Event::Device(de) => {
                match de {
                    DeviceEvent::Button { code: ButtonCode::Power, status: ButtonStatus::Released, .. } => {
                        if context.shared || context.covered {
                            continue;
                        }

                        if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend) {
                            resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                        } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                            resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                        } else {
                            view.handle_event(&Event::Suspend, &tx, &mut bus, &mut rq, &mut context);
                            let interm = Intermission::new(context.fb.rect(), IntermKind::Suspend, &context);
                            rq.add(RenderData::new(interm.id(), *interm.rect(), UpdateMode::Full));
                            schedule_task(TaskId::PrepareSuspend, Event::PrepareSuspend,
                                          PREPARE_SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                            view.children_mut().push(Box::new(interm) as Box<dyn View>);
                        }
                    },
                    DeviceEvent::Button { code: ButtonCode::Light, status: ButtonStatus::Pressed, .. } => {
                        tx.send(Event::ToggleFrontlight).ok();
                    },
                    DeviceEvent::CoverOn => {
                        if context.covered {
                           continue;
                        }

                        context.covered = true;

                        if !context.settings.sleep_cover || context.shared ||
                           tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                                   task.id == TaskId::Suspend) {
                            continue;
                        }

                        view.handle_event(&Event::Suspend, &tx, &mut bus, &mut rq, &mut context);
                        let interm = Intermission::new(context.fb.rect(), IntermKind::Suspend, &context);
                        rq.add(RenderData::new(interm.id(), *interm.rect(), UpdateMode::Full));
                        schedule_task(TaskId::PrepareSuspend, Event::PrepareSuspend,
                                      PREPARE_SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                        view.children_mut().push(Box::new(interm) as Box<dyn View>);
                    },
                    DeviceEvent::CoverOff => {
                        if !context.covered {
                           continue;
                        }

                        context.covered = false;

                        if context.shared || !context.settings.sleep_cover {
                            continue;
                        }

                        if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend) {
                            resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                        } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                            resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                        }
                    },
                    DeviceEvent::NetUp => {
                        if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                                   task.id == TaskId::Suspend) {
                            continue;
                        }
                        wifi_events::net_up(&mut context);
                        // Both udhcpc and the Wi-Fi poll report the connection.
                        if context.online {
                            continue;
                        }
                        let message = if VOYAGE {
                            "Connected to Wi-Fi.".to_string()
                        } else {
                            let ip = Command::new("scripts/ip.sh").output()
                                             .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
                                             .unwrap_or_default();
                            let essid = Command::new("scripts/essid.sh").output()
                                                .map(|o| String::from_utf8_lossy(&o.stdout).trim_end().to_string())
                                                .unwrap_or_default();
                            format!("Network is up ({}, {}).", ip, essid)
                        };
                        let notif = Notification::new(message,
                                                      &tx, &mut rq, &mut context);
                        context.online = true;
                        reader_hub::net_up(&context);
                        view.children_mut().push(Box::new(notif) as Box<dyn View>);
                        if view.is::<Home>() || view.is::<Translate>() || view.is::<Wiki>() {
                            view.handle_event(&evt, &tx, &mut bus, &mut rq, &mut context);
                        } else if let Some(entry) = history.get_mut(0).filter(|entry| entry.view.is::<Home>() || view.is::<Translate>() || view.is::<Wiki>()) {
                            let (tx, _rx) = mpsc::channel();
                            entry.view.handle_event(&evt, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), &mut context);
                        }
                    },
                    DeviceEvent::Plug(power_source) => {
                        if context.plugged {
                            continue;
                        }

                        context.plugged = true;

                        tasks.retain(|task| task.id != TaskId::CheckBattery);

                        if context.covered {
                            continue;
                        }

                        match power_source {
                            PowerSource::Wall => {
                                if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                                    continue;
                                }
                            },
                            PowerSource::Host => {
                                if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend) {
                                    resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                                } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                                    resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                                }

                                if context.settings.auto_share {
                                    tx.send(Event::PrepareShare).ok();
                                } else {
                                    let dialog = Dialog::new(ViewId::ShareDialog,
                                                             Some(Event::PrepareShare),
                                                             "Share storage via USB?".to_string(),
                                                             &mut context);
                                    rq.add(RenderData::new(dialog.id(), *dialog.rect(), UpdateMode::Gui));
                                    view.children_mut().push(Box::new(dialog) as Box<dyn View>);
                                }

                                inactive_since = Instant::now();
                            },
                        }

                        tx.send(Event::BatteryTick).ok();
                    },
                    DeviceEvent::Unplug(..) => {
                        if !context.plugged {
                            continue;
                        }

                        context.plugged = false;
                        schedule_task(TaskId::CheckBattery, Event::CheckBattery,
                                      BATTERY_REFRESH_INTERVAL, &tx, &mut tasks);
                        if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                            if suspend_deferred {
                                tx.send(Event::Suspend).ok();
                            } else if !context.covered {
                                resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context, voyage_wifi.as_ref());
                            }
                        } else {
                            tx.send(Event::BatteryTick).ok();
                        }
                    },
                    DeviceEvent::RotateScreen(n) => {
                        if context.shared || tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                                                     task.id == TaskId::Suspend) {
                            continue;
                        }

                        if view.is::<RotationValues>() {
                            println!("Gyro rotation: {}", n);
                        }

                        if let Some(rotation_lock) = context.settings.rotation_lock {
                            let orientation = CURRENT_DEVICE.orientation(n);
                            if rotation_lock == RotationLock::Current ||
                               (rotation_lock == RotationLock::Portrait && orientation == Orientation::Landscape) ||
                               (rotation_lock == RotationLock::Landscape && orientation == Orientation::Portrait) {
                                continue;
                            }
                        }

                        // The image viewer turns its image without rotating the display under it,
                        // when the book could follow.
                        if locate_by_id(view.as_ref(), ViewId::ImageViewer).is_some() {
                            if view.might_rotate() {
                                handle_event(view.as_mut(), &Event::Device(DeviceEvent::RotateScreen(n)), &tx, &mut bus, &mut rq, &mut context);
                            }
                            continue;
                        }

                        tx.send(Event::Select(EntryId::Rotate(n))).ok();
                    },
                    DeviceEvent::UserActivity if context.settings.auto_suspend > 0.0 => {
                        inactive_since = Instant::now();
                    },
                    _ => {
                        handle_event(view.as_mut(), &evt, &tx, &mut bus, &mut rq, &mut context);
                    }
                }
            },
            Event::CheckBattery => {
                schedule_task(TaskId::CheckBattery, Event::CheckBattery,
                              BATTERY_REFRESH_INTERVAL, &tx, &mut tasks);
                if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                           task.id == TaskId::Suspend) {
                    continue;
                }
                if let Ok(v) = context.battery.capacity().map(|v| v[0]) {
                    if !VOYAGE && v < context.settings.battery.power_off {
                        power_off(view.as_mut(), &mut history, &mut updating, &mut context);
                        exit_status = ExitStatus::PowerOff;
                        break;
                    } else if v < context.settings.battery.warn {
                        let notif = Notification::new("The battery capacity is getting low.".to_string(),
                                                      &tx, &mut rq, &mut context);
                        view.children_mut().push(Box::new(notif) as Box<dyn View>);
                    }
                }
            },
            Event::PrepareSuspend => {
                suspend_deferred = false;
                tasks.retain(|task| task.id != TaskId::PrepareSuspend);
                wait_for_all(&mut updating, &mut context);
                let path = Path::new(SETTINGS_PATH);
                save_toml(&context.settings, path).map_err(|e| eprintln!("Can't save settings: {:#}.", e)).ok();
                reader_hub::suspending(&context);
                context.library.flush();

                if context.settings.frontlight {
                    context.settings.frontlight_levels = context.frontlight.levels();
                    context.frontlight.set_intensity(0.0);
                    context.frontlight.set_warmth(0.0);
                }
                let action = context.wifi.suspend();
                apply_wifi(action, "suspend", &mut context, voyage_wifi.as_ref());
                // https://github.com/koreader/koreader/commit/71afe36
                schedule_task(TaskId::Suspend, Event::Suspend,
                              SUSPEND_WAIT_DELAY, &tx, &mut tasks);
            },
            Event::Suspend => {
                // Unreadable means not charging: a guard that can't read the battery must not
                // keep the device awake until it is flat (KOReader #16422).
                let status = context.battery.status();
                let charging = status.as_ref().is_ok_and(|v| v[0].is_wired());
                if !CURRENT_DEVICE.may_suspend(charging) {
                    if !suspend_deferred {
                        println!("Not suspending while charging (battery: {:?}); retrying every {}s.",
                                 status.ok().map(|v| v[0]), SUSPEND_WAIT_DELAY.as_secs());
                        suspend_deferred = true;
                    }
                    schedule_task(TaskId::Suspend, Event::Suspend,
                                  SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                    continue;
                }
                if suspend_deferred {
                    println!("No longer charging: suspending.");
                    suspend_deferred = false;
                }
                if context.settings.auto_power_off > 0.0 {
                    context.rtc.iter().for_each(|rtc| {
                        rtc.set_alarm(context.settings.auto_power_off)
                           .map_err(|e| eprintln!("Can't set alarm: {:#}.", e))
                           .ok();
                    });
                }
                // The radio switched off at PrepareSuspend must be off before sleeping.
                wait_for_wifi_scripts();
                let before = Local::now();
                println!("{}", before.format("Went to sleep on %B %-d, %Y at %H:%M:%S."));
                Command::new("scripts/suspend.sh")
                        .status()
                        .ok();
                let after = Local::now();
                println!("{}", after.format("Woke up on %B %-d, %Y at %H:%M:%S."));
                Command::new("scripts/resume.sh")
                        .status()
                        .ok();
                inactive_since = Instant::now();
                // If the wake is legitimate, the task will be cancelled by `resume`.
                schedule_task(TaskId::Suspend, Event::Suspend,
                              SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                if context.settings.auto_power_off > 0.0 {
                    let dur = plato_core::chrono::Duration::seconds((86_400.0 * context.settings.auto_power_off) as i64);
                    if let Some(fired) = context.rtc.as_ref()
                                                .and_then(|rtc| rtc.alarm()
                                                                   .map_err(|e| eprintln!("Can't get alarm: {:#}", e))
                                                                   .map(|rwa| !rwa.enabled() ||
                                                                              (rwa.year() <= 1970 &&
                                                                               ((after - before) - dur).num_seconds().abs() < 3))
                                                                   .ok()) {
                        if fired {
                            power_off(view.as_mut(), &mut history, &mut updating, &mut context);
                            exit_status = ExitStatus::PowerOff;
                            break;
                        } else {
                            context.rtc.iter().for_each(|rtc| {
                                rtc.disable_alarm()
                                   .map_err(|e| eprintln!("Can't disable alarm: {:#}.", e))
                                   .ok();
                            });
                        }
                    }
                }
            },
            Event::Select(EntryId::ConnectUsb) |
            Event::PrepareShare if !VOYAGE => {
                if context.shared {
                    continue;
                }
                if env::var_os("PLATO_USB_SUPERVISOR").is_none() {
                    tx.send(Event::Notify("USB sharing requires the updated Plato launcher.".to_string())).ok();
                    continue;
                }

                context.shared = true;
                tasks.clear();
                view.handle_event(&Event::Back, &tx, &mut bus, &mut rq, &mut context);
                while let Some(mut item) = history.pop() {
                    item.view.handle_event(&Event::Back, &tx, &mut bus, &mut rq, &mut context);
                    if item.rotation != context.display.rotation {
                        wait_for_all(&mut updating, &mut context);
                        if let Ok(dims) = context.fb.set_rotation(item.rotation) {
                            if let Some(sender) = &raw_sender { sender.send(display_rotate_event(item.rotation)).ok(); }
                            context.display.rotation = item.rotation;
                            context.display.dims = dims;
                        }
                    }
                    view = item.view;
                }
                let action = context.wifi.suspend();
                apply_wifi(action, "USB sharing", &mut context, voyage_wifi.as_ref());

                let interm = Intermission::new(context.fb.rect(), IntermKind::Share, &context);
                rq.add(RenderData::new(interm.id(), *interm.rect(), UpdateMode::Full));
                view.children_mut().push(Box::new(interm) as Box<dyn View>);
                tx.send(Event::Share).ok();
            },
            Event::Share => {
                wait_for_all(&mut updating, &mut context);
                exit_status = ExitStatus::Share;
                break;
            },
            Event::Gesture(ge) => {
                match ge {
                    GestureEvent::HoldButtonLong(ButtonCode::Power) => {
                        power_off(view.as_mut(), &mut history, &mut updating, &mut context);
                        exit_status = ExitStatus::PowerOff;
                        break;
                    },
                    GestureEvent::MultiTap(mut points) => {
                        if points[0].x > points[1].x {
                            points.swap(0, 1);
                        }
                        let rect = context.fb.rect();
                        let r1 = Region::from_point(points[0], rect,
                                                    context.settings.reader.strip_width,
                                                    context.settings.reader.corner_width);
                        let r2 = Region::from_point(points[1], rect,
                                                    context.settings.reader.strip_width,
                                                    context.settings.reader.corner_width);
                        match (r1, r2) {
                            (Region::Corner(DiagDir::NorthWest), Region::Corner(DiagDir::SouthEast)) => {
                                rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
                            },
                            (Region::Corner(DiagDir::SouthWest), Region::Corner(DiagDir::NorthEast)) => {
                                tx.send(Event::Select(EntryId::TakeScreenshot)).ok();
                            },
                            _ => (),
                        }
                    },
                    _ => {
                        handle_event(view.as_mut(), &evt, &tx, &mut bus, &mut rq, &mut context);
                    },
                }
            },
            Event::ToggleFrontlight => {
                context.set_frontlight(!context.settings.frontlight);
                view.handle_event(&Event::ToggleFrontlight, &tx, &mut bus, &mut rq, &mut context);
            },
            Event::Open(info) => {
                let resume = std::mem::take(&mut resuming);
                let rotation = context.display.rotation;
                let dithered = context.fb.dithered();
                if let Some(reader_info) = info.reader.as_ref() {
                    if let Some(n) = reader_info.rotation.map(|n| CURRENT_DEVICE.from_canonical(n)) {
                        if if VOYAGE { n != rotation } else { CURRENT_DEVICE.orientation(n) != CURRENT_DEVICE.orientation(rotation) } {
                            wait_for_all(&mut updating, &mut context);
                            if let Ok(dims) = context.fb.set_rotation(n) {
                                if let Some(sender) = &raw_sender { sender.send(display_rotate_event(n)).ok(); }
                                context.display.rotation = n;
                                context.display.dims = dims;
                            }
                        }
                    }
                    context.fb.set_dithered(reader_info.dithered);
                } else {
                    context.fb.set_dithered(context.settings.reader.dithered_kinds.contains(&info.file.kind));
                }
                let path = info.file.path.clone();
                if let Some(r) = Reader::new(context.fb.rect(), *info, &tx, &mut context) {
                    context.settings.resume_in_book = true;
                    context.settings.last_book = Some(LastBook {
                        library: context.library.home.clone(),
                        path: path.clone(),
                    });
                    reader_hub::opened(&mut context, &path);
                    let mut next_view = Box::new(r) as Box<dyn View>;
                    transfer_notifications(view.as_mut(), next_view.as_mut(), &mut rq, &mut context);
                    history.push(HistoryItem {
                        view,
                        rotation,
                        monochrome: context.fb.monochrome(),
                        dithered,
                    });
                    view = next_view;
                } else {
                    if context.display.rotation != rotation {
                        if let Ok(dims) = context.fb.set_rotation(rotation) {
                            if let Some(sender) = &raw_sender { sender.send(display_rotate_event(rotation)).ok(); }
                            context.display.rotation = rotation;
                            context.display.dims = dims;
                        }
                    }
                    context.fb.set_dithered(dithered);
                    if resume {
                        rq.add(RenderData::new(view.id(), *view.rect(), UpdateMode::Full));
                    }
                    handle_event(view.as_mut(), &Event::Invalid(path), &tx, &mut bus, &mut rq, &mut context);
                }
            },
            Event::Select(EntryId::About) => {
                let dialog = Dialog::new(ViewId::AboutDialog,
                                         None,
                                         plato_core::view::common::about_text(),
                                         &mut context);
                rq.add(RenderData::new(dialog.id(), *dialog.rect(), UpdateMode::Gui));
                view.children_mut().push(Box::new(dialog) as Box<dyn View>);
            },
            Event::Select(EntryId::SystemInfo) => {
                view.children_mut().retain(|child| !child.is::<Menu>());
                let html = sys_info_as_html();
                let r = Reader::from_html(context.fb.rect(), &html, None, &tx, &mut context);
                let mut next_view = Box::new(r) as Box<dyn View>;
                transfer_notifications(view.as_mut(), next_view.as_mut(), &mut rq, &mut context);
                history.push(HistoryItem {
                    view,
                    rotation: context.display.rotation,
                    monochrome: context.fb.monochrome(),
                    dithered: context.fb.dithered(),
                });
                view = next_view;
            },
            Event::OpenHtml(ref html, ref link_uri) => {
                view.children_mut().retain(|child| !child.is::<Menu>());
                let r = Reader::from_html(context.fb.rect(), html, link_uri.as_deref(), &tx, &mut context);
                let mut next_view = Box::new(r) as Box<dyn View>;
                transfer_notifications(view.as_mut(), next_view.as_mut(), &mut rq, &mut context);
                history.push(HistoryItem {
                    view,
                    rotation: context.display.rotation,
                    monochrome: context.fb.monochrome(),
                    dithered: context.fb.dithered(),
                });
                view = next_view;
            },
            Event::Select(EntryId::Launch(app_cmd)) => {
                view.children_mut().retain(|child| !child.is::<Menu>());
                let monochrome = context.fb.monochrome();
                let mut next_view: Box<dyn View> = match app_cmd {
                    AppCmd::Sketch => {
                        context.fb.set_monochrome(true);
                        Box::new(Sketch::new(context.fb.rect(), &mut rq, &mut context))
                    },
                    AppCmd::Calculator => Box::new(Calculator::new(context.fb.rect(), &tx, &mut rq, &mut context)?),
                    AppCmd::Dictionary { ref query, ref language } => Box::new(DictionaryApp::new(context.fb.rect(), query,
                                                                                                  language, &tx, &mut rq, &mut context)),
                    AppCmd::Translate { ref query, ref source, ref target } => {
                        Box::new(Translate::new(context.fb.rect(), query, source, target, &tx, &mut rq, &mut context))
                    },
                    AppCmd::Wiki { ref query } => {
                        Box::new(Wiki::new(context.fb.rect(), query, &tx, &mut rq, &mut context))
                    },

                    AppCmd::TouchEvents => {
                        Box::new(TouchEvents::new(context.fb.rect(), &mut rq, &mut context))
                    },
                    AppCmd::RotationValues => {
                        Box::new(RotationValues::new(context.fb.rect(), &mut rq, &mut context))
                    },
                };
                transfer_notifications(view.as_mut(), next_view.as_mut(), &mut rq, &mut context);
                history.push(HistoryItem {
                    view,
                    rotation: context.display.rotation,
                    monochrome,
                    dithered: context.fb.dithered(),
                });
                view = next_view;
            },
            Event::Back => {
                let leaving_reader = view.is::<Reader>();
                if let Some(item) = history.pop() {
                    view = item.view;
                    if view.is::<Home>() {
                        context.settings.resume_in_book = false;
                    }
                    if item.monochrome != context.fb.monochrome() {
                        context.fb.set_monochrome(item.monochrome);
                    }
                    if item.dithered != context.fb.dithered() {
                        context.fb.set_dithered(item.dithered);
                    }
                    if CURRENT_DEVICE.orientation(item.rotation) != CURRENT_DEVICE.orientation(context.display.rotation) {
                        wait_for_all(&mut updating, &mut context);
                        if let Ok(dims) = context.fb.set_rotation(item.rotation) {
                            if let Some(sender) = &raw_sender { sender.send(display_rotate_event(item.rotation)).ok(); }
                            context.display.rotation = item.rotation;
                            context.display.dims = dims;
                        }
                    }
                    view.handle_event(&Event::Reseed, &tx, &mut bus, &mut rq, &mut context);
                    if leaving_reader {
                        reader_hub::reader_closed(&mut context);
                    }
                } else if !view.is::<Home>() {
                    break;
                }
            },
            Event::TogglePresetMenu(rect, index) => {
                if let Some(index) = locate_by_id(view.as_ref(), ViewId::PresetMenu) {
                    let rect = *view.child(index).rect();
                    view.children_mut().remove(index);
                    rq.add(RenderData::expose(rect, UpdateMode::Gui));
                } else {
                    let preset_menu = Menu::new(rect, ViewId::PresetMenu, MenuKind::Contextual,
                                                vec![EntryKind::Command("Remove".to_string(),
                                                                        EntryId::RemovePreset(index))],
                                                &mut context);
                    rq.add(RenderData::new(preset_menu.id(), *preset_menu.rect(), UpdateMode::Gui));
                    view.children_mut().push(Box::new(preset_menu) as Box<dyn View>);
                }
            },
            Event::Show(ViewId::Frontlight) => {
                if !context.settings.frontlight {
                    context.set_frontlight(true);
                    view.handle_event(&Event::ToggleFrontlight, &tx, &mut bus, &mut rq, &mut context);
                }
                let flw = FrontlightWindow::new(&mut context);
                rq.add(RenderData::new(flw.id(), *flw.rect(), UpdateMode::Gui));
                view.children_mut().push(Box::new(flw) as Box<dyn View>);
            },
            Event::ToggleInputHistoryMenu(id, rect) => {
                toggle_input_history_menu(view.as_mut(), id, rect, None, &mut rq, &mut context);
            },
            Event::ToggleNear(ViewId::KeyboardLayoutMenu, rect) => {
                toggle_keyboard_layout_menu(view.as_mut(), rect, None, &mut rq, &mut context);
            },
            Event::Close(ViewId::Frontlight) => {
                if let Some(index) = locate::<FrontlightWindow>(view.as_ref()) {
                    let rect = *view.child(index).rect();
                    view.children_mut().remove(index);
                    rq.add(RenderData::expose(rect, UpdateMode::Gui));
                }
            },
            Event::Close(id) => {
                if let Some(index) = locate_by_id(view.as_ref(), id) {
                    if stock_power && id == ViewId::ShareDialog {
                        context.frontlight.restore();
                    }
                    // The book takes the orientation the device was turned to while an image
                    // was shown, read only now so that no turn queued before the close is lost;
                    // the rotation redraws the book.
                    let turned = view.child(index).downcast_ref::<ImageViewer>()
                                     .map(ImageViewer::rotation)
                                     .filter(|&n| n != context.display.rotation);
                    if turned.is_none() {
                        let rect = overlapping_rectangle(view.child(index));
                        rq.add(RenderData::expose(rect, UpdateMode::Gui));
                    }
                    view.children_mut().remove(index);
                    if let Some(n) = turned {
                        tx.send(Event::Select(EntryId::Rotate(n))).ok();
                    }
                }
            },
            Event::Select(EntryId::ToggleInverted) => {
                context.fb.toggle_inverted();
                context.settings.inverted = context.fb.inverted();
                rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
            },
            Event::Select(EntryId::ToggleDithered) => {
                context.fb.toggle_dithered();
                rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
            },
            Event::Select(EntryId::Rotate(n)) if n != context.display.rotation && view.might_rotate() => {
                wait_for_all(&mut updating, &mut context);
                if let Ok(dims) = context.fb.set_rotation(n) {
                    if let Some(sender) = &raw_sender { sender.send(display_rotate_event(n)).ok(); }
                    context.display.rotation = n;
                    let fb_rect = Rectangle::from(dims);
                    if context.display.dims != dims {
                        context.display.dims = dims;
                        view.resize(fb_rect, &tx, &mut rq, &mut context);
                    } else {
                        rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
                    }
                } else {
                    // A closed image viewer leaves its image on screen for the rotation to redraw.
                    rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
                }
            },
            Event::Select(EntryId::SetRotationLock(rotation_lock)) => {
                context.settings.rotation_lock = rotation_lock;

            },
            Event::Select(EntryId::SetButtonScheme(button_scheme)) => {
                context.settings.button_scheme = button_scheme;
                #[cfg(all(target_arch = "arm", target_env = "musl"))]
                voyage_buttons.store(button_scheme == ButtonScheme::Inverted, std::sync::atomic::Ordering::Relaxed);

                // Sending a pseudo event into the raw_events channel toggles the inversion in the device_events channel
                match button_scheme {
                    ButtonScheme::Natural => {
                        if let Some(sender) = &raw_sender { sender.send(button_scheme_event(VAL_RELEASE)).ok(); }
                    },
                    ButtonScheme::Inverted => {
                        if let Some(sender) = &raw_sender { sender.send(button_scheme_event(VAL_PRESS)).ok(); }
                    }
                }
            },
            Event::RequestNetwork(..) | Event::WifiPoll | Event::Select(EntryId::SetWifiMode(..)) |
            Event::ReaderHub(Notice::WantWifi { .. }) => {
                // The Voyage reports its radio by itself; while a script runs, the interface may
                // not show its result yet.
                let read = || (!VOYAGE && WIFI_SCRIPTS_PENDING.load(Ordering::SeqCst) == 0).then(read_radio);
                let (action, reason) = wifi_events::handle(&evt, &mut context, &tx, read);
                apply_wifi(action, reason, &mut context, voyage_wifi.as_ref());
            },
            Event::Select(EntryId::TakeScreenshot) => {
                let name = Local::now().format("screenshot-%Y%m%d_%H%M%S.png");
                let msg = match context.fb.save(&name.to_string()) {
                    Err(e) => format!("{}", e),
                    Ok(_) => format!("Saved {}.", name),
                };
                let notif = Notification::new(msg, &tx, &mut rq, &mut context);
                view.children_mut().push(Box::new(notif) as Box<dyn View>);
            },
            Event::ReaderHub(..) |
            Event::CheckFetcher(..) |
            Event::FetcherAddDocument(..) |
            Event::FetcherRemoveDocument(..) |
            Event::FetcherSetWifi(..) |
            Event::FetcherSearch { .. } if !view.is::<Home>() => {
                if let Some(entry) = history.get_mut(0).filter(|entry| entry.view.is::<Home>()) {
                    let (tx, _rx) = mpsc::channel();
                    entry.view.handle_event(&evt, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), &mut context);
                }
            },
            Event::Notify(msg) => {
                let notif = Notification::new(msg, &tx, &mut rq, &mut context);
                view.children_mut().push(Box::new(notif) as Box<dyn View>);
            },
            Event::Select(EntryId::ConnectUsb) if VOYAGE => {
                ask_voyage_usb(view.as_mut(), &mut rq, &mut context, true);
            },
            Event::Select(EntryId::Restart | EntryId::Quit) if !VOYAGE => {
                // Save the current position even if another view covers the reader.
                view.handle_event(&evt, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), &mut context);
                for item in &mut history {
                    item.view.handle_event(&evt, &tx, &mut VecDeque::new(), &mut RenderQueue::new(), &mut context);
                }
                if matches!(evt, Event::Select(EntryId::Restart)) {
                    exit_status = ExitStatus::Restart;
                }
                break;
            },
            Event::Select(EntryId::Reboot) => {
                exit_status = ExitStatus::Reboot;
                break;
            },
            Event::MightSuspend if context.settings.auto_suspend > 0.0 => {
                if context.shared || tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                                             task.id == TaskId::Suspend) {
                    inactive_since = Instant::now();
                    continue;
                }
                let seconds = 60.0 * context.settings.auto_suspend;
                if inactive_since.elapsed() > Duration::from_secs_f32(seconds) {
                    view.handle_event(&Event::Suspend, &tx, &mut bus, &mut rq, &mut context);
                    let interm = Intermission::new(context.fb.rect(), IntermKind::Suspend, &context);
                    rq.add(RenderData::new(interm.id(), *interm.rect(), UpdateMode::Full));
                    schedule_task(TaskId::PrepareSuspend, Event::PrepareSuspend,
                                  PREPARE_SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                    view.children_mut().push(Box::new(interm) as Box<dyn View>);
                }
            },
            _ => {
                // Under the sleep screen, the views update without drawing: a render would redraw the
                // sleep screen (and reopen its cover) over them. The wake-up's expose draws them.
                let mut scratch = RenderQueue::new();
                let rq = if locate::<Intermission>(view.as_ref()).is_some() { &mut scratch } else { &mut rq };
                handle_event(view.as_mut(), &evt, &tx, &mut bus, rq, &mut context);
            },
        }

        #[cfg(feature = "page-profiling")]
        plato_core::tap_profile::point("event handled");
        process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);

        while let Some(ce) = bus.pop_front() {
            tx.send(ce).ok();
        }
    }

    // USB sharing, restart, power off: the scripts already decided run before Plato exits.
    wait_for_wifi_scripts();

    if exit_status == ExitStatus::Restart {
        wait_for_all(&mut updating, &mut context);
    }

    if matches!(exit_status, ExitStatus::Quit | ExitStatus::Restart) && !CURRENT_DEVICE.has_gyroscope() && context.display.rotation != initial_rotation {
        context.fb.set_rotation(initial_rotation).ok();
    }

    if tasks.iter().all(|task| task.id != TaskId::Suspend) {
        if context.settings.frontlight {
            context.settings.frontlight_levels = context.frontlight.levels();
        }
    }

    if VOYAGE {
        wait_for_all(&mut updating, &mut context);
    }
    context.library.flush();

    let path = Path::new(SETTINGS_PATH);
    save_toml(&context.settings, path).context("can't save settings")?;

    match exit_status {
        ExitStatus::VoyageUsb { reenter } => {
            let path = env::var_os("PLATO_VOYAGE_USB_REQUEST")
                .context("Voyage launcher cannot request USB storage")?;
            std::fs::write(path, if reenter { "reenter" } else { "connect" })
                .context("requesting stock USB storage")?;
        },
        ExitStatus::Share => {
            File::create("/tmp/plato_usb_share").context("can't request USB sharing")?;
            // Settings already contain the live levels for the next launch.
            if context.settings.frontlight {
                context.frontlight.set_intensity(0.0);
                context.frontlight.set_warmth(0.0);
            }
        },
        ExitStatus::Restart => {
            File::create("/tmp/plato_restart").context("can't request Plato restart")?;
        },
        ExitStatus::Reboot => {
            File::create("/tmp/reboot").ok();
        },
        ExitStatus::PowerOff => {
            File::create("/tmp/power_off").ok();
        },
        _ => (),
    }

    Ok(())
}
