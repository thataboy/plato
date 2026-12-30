use std::fs::File;
use std::env;
use std::thread;
use std::process::Command;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use plato_core::anyhow::{Error, Context as ResultExt, format_err};
use plato_core::chrono::Local;
use plato_core::framebuffer::{Framebuffer, UpdateMode};
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::framebuffer::{KoboFramebuffer1, KoboFramebuffer2};
use plato_core::view::{View, Event, EntryId, EntryKind, ViewId, AppCmd, RenderData, RenderQueue, UpdateData};
use plato_core::view::{handle_event, process_render_queue, wait_for_all};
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
use plato_core::frontlight::Frontlight;
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::frontlight::{StandardFrontlight, NaturalFrontlight, PremixedFrontlight};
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
use plato_core::device::{CURRENT_DEVICE, Orientation};
#[cfg(not(all(target_arch = "arm", target_env = "musl")))]
use plato_core::device::FrontlightKind;
use plato_core::library::Library;
use plato_core::font::Fonts;
use plato_core::rtc::Rtc;
use plato_core::context::Context;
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


const CLOCK_REFRESH_INTERVAL: Duration = Duration::from_secs(60);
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

fn build_context(fb: Box<dyn Framebuffer>) -> Result<Context, Error> {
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

    if settings.libraries.is_empty() {
        return Err(format_err!("no libraries found"));
    }

    if settings.selected_library >= settings.libraries.len() {
        settings.selected_library = 0;
    }

    // Run before any book can resume or a layout worker can start, including
    // on the fresh launch after USB sharing.
    let storage_root = if VOYAGE { "/mnt/us" } else { plato_core::settings::INTERNAL_CARD_ROOT };
    let executable = env::current_exe().ok().or_else(|| env::args_os().next().map(Into::into));
    if let Err(error) = crate::cache_invalidation::check(executable.as_deref(), Path::new(storage_root),
                                                        &settings.libraries) {
        eprintln!("Can't invalidate layout cache: {error:#}");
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

    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let levels = settings.frontlight_levels;
    #[cfg(not(all(target_arch = "arm", target_env = "musl")))]
    let frontlight = match CURRENT_DEVICE.frontlight_kind() {
        FrontlightKind::Standard => Box::new(StandardFrontlight::new(levels.intensity)
                                        .context("can't create standard frontlight")?) as Box<dyn Frontlight>,
        FrontlightKind::Natural => Box::new(NaturalFrontlight::new(levels.intensity, levels.warmth)
                                        .context("can't create natural frontlight")?) as Box<dyn Frontlight>,
        FrontlightKind::Premixed => Box::new(PremixedFrontlight::new(levels.intensity, levels.warmth)
                                        .context("can't create premixed frontlight")?) as Box<dyn Frontlight>,
    };

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let frontlight = {
        let light: Box<dyn Frontlight> = Box::new(crate::kindle::KindleFrontlight::read()?);
        let levels = light.levels();
        settings.frontlight = levels.intensity > 0.0;
        if settings.frontlight {
            settings.frontlight_levels = levels;
        }
        light
    };

    Ok(Context::new(fb, rtc, library, settings,
                    fonts, battery, frontlight, lightsensor))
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

fn resume(id: TaskId, tasks: &mut Vec<Task>, view: &mut dyn View, hub: &Sender<Event>, rq: &mut RenderQueue, context: &mut Context) {
    if id == TaskId::Suspend {
        tasks.retain(|task| task.id != TaskId::Suspend);
        if context.settings.frontlight {
            let levels = context.settings.frontlight_levels;
            context.frontlight.set_warmth(levels.warmth);
            context.frontlight.set_intensity(levels.intensity);
        }
        if context.settings.wifi {
            Command::new("scripts/wifi-enable.sh")
                    .status()
                    .ok();
        }
    }
    if id == TaskId::Suspend || id == TaskId::PrepareSuspend {
        tasks.retain(|task| task.id != TaskId::PrepareSuspend);
        if let Some(index) = locate::<Intermission>(view) {
            let rect = *view.child(index).rect();
            view.children_mut().remove(index);
            rq.add(RenderData::expose(rect, UpdateMode::Full));
        }
        hub.send(Event::WakeUp).ok();
        hub.send(Event::ClockTick).ok();
        hub.send(Event::BatteryTick).ok();
    }
}

fn suspend_views(view: &mut dyn View, history: &mut [HistoryItem], tx: &Sender<Event>,
                 bus: &mut VecDeque<Event>, rq: &mut RenderQueue, context: &mut Context) {
    view.handle_event(&Event::Suspend, tx, bus, rq, context);
    // The book can be underneath a dictionary or system information screen.
    for item in history {
        if item.view.is::<Reader>() {
            item.view.handle_event(&Event::Suspend, tx, bus, rq, context);
        }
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

fn set_wifi(enable: bool, context: &mut Context, voyage_wifi: Option<&Sender<bool>>) {
    if let Some(wifi) = voyage_wifi {
        wifi.send(enable).ok();
        return;
    }
    if context.settings.wifi == enable {
        return;
    }
    context.settings.wifi = enable;
    if context.settings.wifi {
        Command::new("scripts/wifi-enable.sh")
                .status()
                .ok();
    } else {
        Command::new("scripts/wifi-disable.sh")
                .status()
                .ok();
        context.online = false;
    }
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
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    VoyageUsb { reenter: bool },
    Restart,
    Share,
    Reboot,
    PowerOff,
}

pub fn run() -> Result<(), Error> {
    let mut inactive_since = Instant::now();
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

    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let plato_sleep = env::var("PLATO_VOYAGE_POWER").as_deref() == Ok("plato-sleep");
    let mut context = build_context(fb).context("can't build context")?;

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
        gesture_events(plato_core::input::voyage::events(plato_core::device::kindle::current()?, voyage_buttons.clone(), voyage_rotation)?),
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
    let mut voyage_usb = crate::voyage_usb::Connection::at_launch(
        plato_core::input::voyage::cable_present().unwrap_or(context.plugged)
    );
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let _stock_events = {
        let (stock_tx, stock_rx) = mpsc::channel();
        let listeners = plato_core::input::voyage::StockEvents::listen(stock_tx)?;
        let events = tx.clone();
        thread::spawn(move || {
            for event in stock_rx {
                if events.send(Event::Device(event)).is_err() { break; }
            }
        });
        listeners
    };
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
    }

    let tx4 = tx.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(CLOCK_REFRESH_INTERVAL);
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

    if !VOYAGE {
        let script = if context.settings.wifi { "scripts/wifi-enable.sh" } else { "scripts/wifi-disable.sh" };
        Command::new(script).status().ok();
    }

    if !VOYAGE {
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
    let mut view: Box<dyn View> = Box::new(Home::new(context.fb.rect(), &tx, &mut rq, &mut context)?);
    if startup_book.is_some() {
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
    let mut sleep_cycle = crate::voyage_sleep::SleepCycle::default();
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    if plato_sleep {
        crate::kindle::enable_plato_sleep()?;
    }
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    let mut last_stock_activity: Option<Instant> = None;
    let mut next_event = startup_book.map(|book| Event::Open(Box::new(book)));
    while let Some(mut evt) = next_event.take().or_else(|| rx.recv().ok()) {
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
            let became_online = online && !context.online;
            context.settings.wifi = enabled;
            context.online = online;
            if became_online {
                tx.send(Event::Device(DeviceEvent::NetUp)).ok();
            }
            continue;
        }
        #[cfg(all(target_arch = "arm", target_env = "musl"))]
        {
            match evt {
                Event::Device(DeviceEvent::VoyageSleep) => {
                    if sleep_cycle.enter() {
                        suspend_views(view.as_mut(), &mut history, &tx, &mut bus, &mut rq, &mut context);
                        context.library.flush();
                        if let Err(error) = save_toml(&context.settings, Path::new(SETTINGS_PATH)) {
                            eprintln!("Voyage sleep settings save failed: {error:#}");
                        }
                        rq = RenderQueue::new();
                        bus.clear();
                        if plato_sleep {
                            wait_for_all(&mut updating, &mut context);
                            let rect = context.fb.rect();
                            let sleep = Intermission::new(rect, IntermKind::Suspend, &context);
                            // Use the full panel directly. The ordinary protected
                            // refresh path would turn the light back on at sleep.
                            sleep.render(context.fb.as_mut(), rect, &mut context.fonts);
                            if let Err(error) = context.fb.update(&rect, UpdateMode::Full) {
                                eprintln!("Voyage sleep screen failed: {error:#}");
                            }
                        } else {
                            plato_core::input::voyage::set_stock_window_manager(true)?;
                        }
                    }
                    continue;
                }
                Event::Device(DeviceEvent::VoyageWake) => {
                    if let Some(generation) = sleep_cycle.request_wake() {
                        let events = tx.clone();
                        thread::spawn(move || {
                            thread::sleep(Duration::from_millis(850));
                            events.send(Event::Device(DeviceEvent::VoyageWakeSettled(generation))).ok();
                        });
                    }
                    continue;
                }
                Event::Device(DeviceEvent::VoyageWakeSettled(generation)) => {
                    if sleep_cycle.settle(generation) {
                        if !plato_sleep {
                            plato_core::input::voyage::set_stock_window_manager(false)?;
                        }
                        last_stock_activity = None;
                        context.frontlight.restore();
                        rq.add(RenderData::new(view.id(), context.fb.rect(), UpdateMode::Full));
                        process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        tx.send(Event::WakeUp).ok();
                        tx.send(Event::ClockTick).ok();
                        tx.send(Event::BatteryTick).ok();
                        if voyage_usb.wake(plato_core::input::voyage::cable_present()) {
                            ask_voyage_usb(view.as_mut(), &mut rq, &mut context, false);
                            process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        }
                    }
                    continue;
                }
                Event::Device(DeviceEvent::Plug(PowerSource::Host)) => {
                    let present = plato_core::input::voyage::cable_present();
                    if present != Some(false) { context.plugged = true; }
                    if voyage_usb.host_connected(sleep_cycle.asleep(), present) {
                        // Kindle powerd can blank the light on physical USB insertion.
                        context.frontlight.restore();
                        ask_voyage_usb(view.as_mut(), &mut rq, &mut context, false);
                        process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);
                        if let Some(index) = locate_by_id(view.as_ref(), ViewId::ShareDialog) {
                            let dialog = view.child(index).id();
                            let events = tx.clone();
                            thread::spawn(move || {
                                thread::sleep(Duration::from_millis(750));
                                events.send(Event::Device(DeviceEvent::VoyageUsbLightCheck(dialog))).ok();
                            });
                        }
                    }
                    continue;
                }
                Event::Device(DeviceEvent::VoyageUsbLightCheck(dialog)) => {
                    if !sleep_cycle.asleep() && locate_by_id(view.as_ref(), ViewId::ShareDialog)
                        .is_some_and(|index| view.child(index).id() == dialog)
                    {
                        context.frontlight.restore();
                    }
                    continue;
                }
                Event::Device(DeviceEvent::Unplug(source)) => {
                    context.plugged = false;
                    if source == PowerSource::Host || plato_core::input::voyage::cable_present() == Some(false) {
                        voyage_usb = crate::voyage_usb::Connection::Disconnected;
                        if let Some(index) = locate_by_id(view.as_ref(), ViewId::ShareDialog) {
                            let rect = *view.child(index).rect();
                            view.children_mut().remove(index);
                            if !sleep_cycle.asleep() {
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
                _ if sleep_cycle.asleep() => continue,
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
                        if plato_sleep {
                            wait_for_all(&mut updating, &mut context);
                            let rect = context.fb.rect();
                            let shared = Intermission::new(rect, IntermKind::Share, &context);
                            let mut frame = RenderQueue::new();
                            frame.add(RenderData::new(shared.id(), rect, UpdateMode::Full));
                            process_render_queue(&shared, &mut frame, &mut context, &mut updating);
                        }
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
        match evt {
            Event::Device(de) => {
                match de {
                    DeviceEvent::Button { code: ButtonCode::Power, status: ButtonStatus::Released, .. } => {
                        if context.shared || context.covered {
                            continue;
                        }

                        if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend) {
                            resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
                        } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                            resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
                        } else {
                            suspend_views(view.as_mut(), &mut history, &tx, &mut bus, &mut rq, &mut context);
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

                        suspend_views(view.as_mut(), &mut history, &tx, &mut bus, &mut rq, &mut context);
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
                            resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
                        } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                            resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
                        }
                    },
                    DeviceEvent::NetUp => {
                        if tasks.iter().any(|task| task.id == TaskId::PrepareSuspend ||
                                                   task.id == TaskId::Suspend) {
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
                                    resume(TaskId::PrepareSuspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
                                } else if tasks.iter().any(|task| task.id == TaskId::Suspend) {
                                    resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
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
                            if !context.covered {
                                resume(TaskId::Suspend, &mut tasks, view.as_mut(), &tx, &mut rq, &mut context);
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
                tasks.retain(|task| task.id != TaskId::PrepareSuspend);
                wait_for_all(&mut updating, &mut context);
                let path = Path::new(SETTINGS_PATH);
                save_toml(&context.settings, path).map_err(|e| eprintln!("Can't save settings: {:#}.", e)).ok();
                context.library.flush();

                if context.settings.frontlight {
                    context.settings.frontlight_levels = context.frontlight.levels();
                    context.frontlight.set_intensity(0.0);
                    context.frontlight.set_warmth(0.0);
                }
                if context.settings.wifi {
                    Command::new("scripts/wifi-disable.sh")
                            .status()
                            .ok();
                    context.online = false;
                }
                // https://github.com/koreader/koreader/commit/71afe36
                schedule_task(TaskId::Suspend, Event::Suspend,
                              SUSPEND_WAIT_DELAY, &tx, &mut tasks);
            },
            Event::Suspend => {
                if context.settings.auto_power_off > 0.0 {
                    context.rtc.iter().for_each(|rtc| {
                        rtc.set_alarm(context.settings.auto_power_off)
                           .map_err(|e| eprintln!("Can't set alarm: {:#}.", e))
                           .ok();
                    });
                }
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
                if context.settings.wifi {
                    Command::new("scripts/wifi-disable.sh")
                            .status()
                            .ok();
                    context.online = false;
                }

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
                let open_toc = info.reader.is_none() && context.settings.open_new_books_at_toc;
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
                if let Some(mut r) = Reader::new(context.fb.rect(), *info, &tx, &mut context) {
                    if open_toc {
                        r.open_toc_on_first_open();
                    }
                    context.settings.resume_in_book = true;
                    context.settings.last_book = Some(LastBook {
                        library: context.library.home.clone(),
                        path: path.clone(),
                    });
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
                    rq.add(RenderData::new(view.id(), *view.rect(), UpdateMode::Full));
                    handle_event(view.as_mut(), &Event::Invalid(path), &tx, &mut bus, &mut rq, &mut context);
                }
            },
            Event::Select(EntryId::About) => {
                let dialog = Dialog::new(ViewId::AboutDialog,
                                         None,
                                         format!("Plato {}", env!("CARGO_PKG_VERSION")),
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
                    if VOYAGE && id == ViewId::ShareDialog {
                        context.frontlight.restore();
                    }
                    let rect = overlapping_rectangle(view.child(index));
                    rq.add(RenderData::expose(rect, UpdateMode::Gui));
                    view.children_mut().remove(index);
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
            Event::SetWifi(enable) => {
                set_wifi(enable, &mut context, voyage_wifi.as_ref());
            },
            Event::Select(EntryId::ToggleWifi) => {
                set_wifi(!context.settings.wifi, &mut context, voyage_wifi.as_ref());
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
            Event::CheckFetcher(..) |
            Event::FetcherAddDocument(..) |
            Event::FetcherRemoveDocument(..) |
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
                    suspend_views(view.as_mut(), &mut history, &tx, &mut bus, &mut rq, &mut context);
                    let interm = Intermission::new(context.fb.rect(), IntermKind::Suspend, &context);
                    rq.add(RenderData::new(interm.id(), *interm.rect(), UpdateMode::Full));
                    schedule_task(TaskId::PrepareSuspend, Event::PrepareSuspend,
                                  PREPARE_SUSPEND_WAIT_DELAY, &tx, &mut tasks);
                    view.children_mut().push(Box::new(interm) as Box<dyn View>);
                }
            },
            _ => {
                handle_event(view.as_mut(), &evt, &tx, &mut bus, &mut rq, &mut context);
            },
        }

        #[cfg(feature = "page-profiling")]
        plato_core::tap_profile::point("event handled");
        process_render_queue(view.as_ref(), &mut rq, &mut context, &mut updating);

        while let Some(ce) = bus.pop_front() {
            tx.send(ce).ok();
        }
    }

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
        #[cfg(all(target_arch = "arm", target_env = "musl"))]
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
