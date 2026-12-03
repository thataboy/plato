# reader-kobo on the Kobo Libra Colour: feasibility study

Status: study accepted; phase 1, colour decision and docs done, follow-ups in "Handoff". Date: 2026-12-02.

Goal: run reader-kobo (this Plato fork, synced with reader-hub) on Gabriel's new Kobo Libra Colour,
next to the Libra H₂O it already runs on.

## Verdict

Feasible, at low cost: the Libra Colour runs **firmware 4.46.23852**, a 4.x, where NickelMenu is expected to work. Plato upstream has
supported the Libra Colour (`monza`) since commit `6506454` (November 2024), and reader-kobo
inherits all of it: the hardware layer (`device.rs`, `framebuffer/`, `frontlight/`, `battery/`,
`input.rs`, `scripts/`, `contrib/plato.sh`) is identical to the fork's upstream merge base `864293d`.
reader-kobo's own additions are device-independent, except the Wi-Fi manager's system calls in
`crates/plato/src/app.rs` (`read_radio`, `run_wifi_script`), which use generic Linux interfaces
parsed in `crates/core/src/wifi.rs`.

The remaining risk is a firmware update. Besides the 4.x line, Kobo ships a **5.x** line (5.18.270971 is
published for the Libra Colour, Clara Colour and Clara BW) and a **6.0 beta** for the same models.
NickelMenu officially supports neither: on 5.x/6.0, the launcher, not reader-kobo, is the blocker.

The Libra Colour was plugged in at the end of the study and only read: `.kobo/version` gives serial
`N428…`, kernel 4.9.77, firmware 4.46.23852, model 390; the user partition is empty (27 GB free, no
`.adds/`). The Libra H₂O (`N873…`, firmware 4.38.23852, model 384) was also mounted and left alone.
Everything else about the Colour comes from code and public sources and needs the on-device checks.

## Hardware compared

| | Libra H₂O (2019) | Libra Colour (2024) | Impact on reader-kobo |
|---|---|---|---|
| Codename, model number | `storm`, 384 | `monza`, 390 | `device.rs` matches both codenames; `plato.sh` knows both model numbers |
| SoC | NXP i.MX6 SLL, 1 GHz, single core | MediaTek MT8113T, faster, multi-core ¹ | Faster rendering; MTK quirks (below) |
| RAM | 512 MB | 1 GB ¹ | More headroom |
| EPDC, framebuffer | NXP `mxcfb` (`KoboFramebuffer1`, mark 7) | MTK `hwtcon` (`KoboFramebuffer1`, mark 13) | Handled upstream; night mode goes through `/proc/hwtcon/cmd` |
| Panel | 7" Carta, 1264×1680, 300 ppi, 16 greys | 7" Kaleido 3, 1264×1680 at 300 ppi in grey, colour filter (CFA) at 150 ppi | Same geometry and DPI: reader-kobo's layout is unchanged |
| Colour | none | 4096 colours through the CFA | `color_samples() = 3`, but colour waveforms only for "dithered" documents (see below) |
| Rotation | startup 0, mirroring (3, 1) | startup 1, mirroring (2, 1), gyroscope | Checked by testers in Plato #364 |
| Touch | Multitouch protocol B | Multitouch protocol B | Same code path; KOReader has an open issue on MTK touch lag (#12867) |
| Page buttons | yes | yes | `has_page_turn_buttons()` covers both |
| Frontlight | ComfortLight PRO, premixed, `lm3630a_led/color` | ComfortLight PRO, premixed, same `lm3630a_led/color` | Same code |
| Wi-Fi | SDIO module, `insmod`/`rmmod` | MediaTek CONNSYS, module `wlan_drv_gen4m`, toggled through `/dev/wmtWifi` | Upstream scripts handle it (`POWER_TOGGLE=wmt`); our radio reading must be checked |
| Bluetooth | no | yes (audiobooks) | Unused |
| Stylus | no | Kobo Stylus 2 | Not supported by Plato on this model; out of scope |
| Battery sysfs | probably `mc13892_bat` (KOReader's default) | `bd71827_bat` on 4.x, `battery` on 6.0 | Plato tries all three paths |
| USB storage | Freescale gadget | MTK gadget | Upstream `usb-*.sh` handle MTK since `38ecc13` |
| Firmware | 4.38.23852 | 4.46.23852 (kernel 4.9.77) | 4.x: NickelMenu expected to work (its official test range stops at 4.31, with a failsafe beyond) |

¹ From public specifications, not checked on the device: confirm on it (`/proc/cpuinfo`, `free`).

### Colour, as the code stands

The framebuffer picks the colour waveforms (GCC16/GLRC16) only when `mark >= 12`, `color_samples > 1`
**and** the view is "dithered" (`framebuffer/kobo1.rs:230,245`). `dithered` is set per document from
`reader.dithered-kinds`, which defaults to `cbz`, `png`, `jpg`, `jpeg` (`settings/mod.rs:618`), and
is off on the home screen. So by default, Readeck EPUBs, PDFs and the home thumbnails are rendered in
colour into the framebuffer but refreshed with greyscale waveforms. How that looks on Kaleido is
unknown: to see in phase 1. Adding `epub`/`pdf` to `dithered-kinds` is a settings-only experiment.

Seen on the device (change 4, 2026-12-02): without the colour waveforms, Kaleido still shows
colour, in books and on the home screen. On mark ≥ 7, `set_dithered` does no software dithering
(`framebuffer/kobo1.rs:486`); on the Colour, « dithered » picks the colour waveforms, turns each
page turn into a full update (GLRC16 instead of partial GLR16, `kobo1.rs:230`) and asks the HWTCON
driver for Y8→Y4 dithering (`kobo1.rs:300-310`). Page turns were slower, likely from the full
update. `dithered-kinds` only applies to a document never opened: then each document keeps its own
« Apply Dithering » state in its metadata (`app.rs:1158-1171`, `reader/mod.rs:3540`).

## What upstream supports

**Plato (baskerville):** Libra Colour and Clara Colour since `6506454` (issue #364, closed
2024-11-25). Testers confirmed colours (after a channel swap fix), rotation and touch. One tester saw
restarts on some large EPUBs with the first test binary; nobody confirmed it was fixed. A Wi-Fi error
(`wlan0` "No such device") appeared in one log and was never discussed. PR #423 (MTK suspend drain)
was closed unmerged, mostly because `suspend.sh` already writes `/sys/power/state-extended`; it also
proposed cancelling suspend while plugged in, which nobody took up.

**thataboy's fork (our upstream):** carries all of the above unchanged.

**KOReader:** supports the Libra Colour (`Kobo_monza`, FBInk "Monza @ Mark 13", MTK quirks). Lessons
that apply to us:
- On MTK, **suspend or standby while charging "horribly implodes the kernel"** (NiLuJe, PR #12221);
  KOReader refuses both whenever the device charges, whatever the cable. Plato has no such guard
  (see change 3).
- The NTX "am I plugged in?" ioctl also crashes MTK kernels (PR #12401). Plato never calls it: its
  plug state comes from Nickel's hardware-status FIFO (`usb plug/ac add/remove`, `input.rs:286-324`),
  and its initial state from the battery's `status` (`app.rs:393`).
- Firmware 6.0 renamed the battery node (KOReader #16422): KOReader saw 0 %, "always charging", so its
  suspend guard never let the device sleep and the battery died. Plato's path list already includes
  the new node; the lesson for our own guard is to fail towards sleeping, and to log.
- Firmware 5.x/6.0 ("Kobo v5", PR #12401): new userland, `PLATFORM`/`PRODUCT` no longer exported
  (source `/usr/libexec/platform/nickel-env.sh`), different `wpa_supplicant` arguments, MTK `mtu3`
  USB gadget, KFMon broken on 5.18. Binaries built with the old toolchain mostly still run.

**NickelMenu:** its site says 4.x, "not currently compatible with firmware 5.x"; ReaderTweaks says no
official 5.x or 6.0 support yet. A third-party fork (Nickelite) claims 5.18.270971 and 6.0.279225;
unverified.

## What reader-kobo changed, and how it meets the Colour

The Wi-Fi work (PRs #30, #31, #33, #35) and the clock (#34):

- **Switching the radio** still runs `scripts/wifi-enable.sh` / `wifi-disable.sh`, now from one
  worker thread. Unchanged scripts, so the MTK path (`wmt`) is upstream's. But the fork switches the
  radio off after 180 s idle and at every sleep, so it cycles `/dev/wmtWifi` far more often than
  upstream, and the `wmt` path of `wifi-enable.sh` re-runs `insmod` and the `wmt_dbg` sequence on
  every switch-on, then waits only 4 s for the interface (lines 19-41, 77-82). Repeated cycles are
  the thing to test.
- **Reading the radio** (`read_radio`): `/sys/class/net/$INTERFACE/flags` (IFF_UP), a default route
  in `/proc/net/route`, and the signal level from `/proc/net/wireless`. After `wifi-disable.sh` on
  MTK, the interface either stays listed with IFF_UP cleared or disappears (a #364 log shows
  "No such device"); both read as off. Whether `wlan_drv_gen4m` fills `/proc/net/wireless` is
  **unknown**; if not, the indicator shows `Connected(None)`, drawn as the full fan, so a weak signal
  would look like a strong one.
- **Scan** runs `wpa_cli -i $INTERFACE scan` then `reassociate`: generic.
- **NetUp** comes from Nickel's hardware-status FIFO (`network bound`), and also from the fork's
  3-second radio poll as soon as a default route appears (`wifi_events.rs:75-80`): the sync sees the
  connection even if the FIFO stays silent.
- **Timings**: the sync waits up to 45 s for a network. The MTK enable path adds a `sleep 1` and
  firmware loading; to measure.
- **Clock** (#34) and **Wi-Fi indicator** (#33): pure UI. reader-kobo's views scale by DPI and use
  greys; same DPI as the H₂O.

## Installation, rollback, risks

Same layout as on the H₂O; nothing outside the user partition except NickelMenu:

1. Read the firmware version first (Settings → Device information, or `.kobo/version` over USB:
   third field is the firmware, sixth the model, `…0390` for the Libra Colour, `…0384` for the H₂O).
2. If 4.x: install NickelMenu (`KoboRoot.tgz`; its failsafe uninstalls it if Nickel fails to start),
   copy the reader-kobo bundle to `.adds/reader-kobo/`, add the menu entry
   (`contrib/nickelmenu-reader-hub`), and a `Settings.toml` with this device's own reader-hub token
   and reader-hub as the only library.
3. Rollback: delete `.adds/reader-kobo/` and the menu entry; uninstall NickelMenu by creating
   `.adds/nm/uninstall` and rebooting. With reader-hub as the only library, reader-kobo writes
   nothing outside `.adds/reader-kobo/` and `.reader-hub/` (a Plato library elsewhere, such as
   `/mnt/onboard`, would get `.metadata.json` and `.reading-states`).

Risks:

| Risk | Likelihood | Mitigation |
|---|---|---|
| Brick | Very low: nothing touches the system partition but NickelMenu, which has a failsafe | Kobo's factory reset remains (procedure for this model to look up before phase 1) |
| Hang at launch or during a test | Medium on a first MTK run | Long press on power to reboot; keep `info.log` |
| Kernel hang when asleep while charging (wall or computer) | Real on MTK per KOReader | Change 3 before daily use; until then, never let it sleep plugged in |
| Wi-Fi stuck after many on/off cycles | Unknown | Cycle test in change 0 |
| A Nickel update to 5.x/6.0 during a Kobo-store sync | Medium | Don't join the beta; check the version before each store sync. Any update also disables NickelMenu: reinstall |
| Device already on 5.x/6.0 | Ruled out: it runs 4.46 | No supported launcher: design question 1. Kobo warns a downgrade can erase books, annotations and statistics, and an MTK downgrade path is unverified here (one report of 5.18 → 4.45 on a Libra Colour) |
| Kaleido ghosting and dimmer whites | Certain, hardware | Accept; tune refresh settings |

## Probable changes in reader-kobo

Estimates in focused working days, for the device as it is (4.46).

| # | Change | Why | Estimate |
|---|---|---|---|
| 0 | On-device smoke test: launch, rotation, touch, buttons, frontlight warmth direction, night mode, USB share, suspend/resume, Wi-Fi on/off, ~20 Wi-Fi cycles and sleep/wake cycles, sync, `info.log` | Nothing here was run on a Colour | 0.5–1 d |
| 1 | reader-hub: issue a second device token (`add-device`), its own `Settings.toml` | Each device syncs as itself | 0.25 d |
| 2 | Wi-Fi on MTK: fix what the smoke test shows (enable timing, repeated `insmod`); a signal-level fallback (`wpa_cli signal_poll`) if `/proc/net/wireless` is empty | `read_radio` and the indicator were only proved on the H₂O | 0.5–1.5 d |
| 3 | MTK sleep guard: no suspend while charging, on every path (power button, auto-suspend `MightSuspend`, cover), and no going back to sleep when plugged in while asleep (`Plug(Wall)` keeps the `Suspend` task, `app.rs:869-874`, and `Suspend` reschedules itself, `app.rs:1006`). Source of truth: the FIFO plug state and/or `status`, failing towards sleep if unreadable, with a log line | Kernel hang on MTK | 0.5–1 d, worth offering upstream |
| 4 | Colour decision: try `epub`/`pdf` in `dithered-kinds`, dithering on the home screen; look at Readeck images, covers, the QR overlay | Default refresh uses greyscale waveforms for EPUB and PDF | 0.5–1 d |
| 5 | Docs: device list in the README, constraints in the specs (two devices, MTK) | Keep docs true | 0.25 d |
| 6 | *(only on 5.x/6.0)* A launcher without NickelMenu (KFMon, or Nickelite), `PRODUCT`/`PLATFORM` from `nickel-env.sh` (without them `Device::new` falls back to a 600×800 Touch A/B), `wpa_supplicant` arguments, USB gadget | New userland | 2–5 d, uncertain; upstream Plato has none of it |
| 7 | *(optional)* Colour-aware reader-kobo UI (colour accents, highlights) | Comfort | 1–2 d |

Total for a 4.x device: about **2.5 to 5 days**, most of it testing.

## Phases

0. **Identify**: model and firmware read over USB on 2026-12-02 (done). Once a shell is available:
   `/proc/cpuinfo`, `free`, `ls /sys/class/power_supply`, and Nickel's `PRODUCT`, `PLATFORM`,
   `WIFI_MODULE`, `INTERFACE`.
1. **Install and smoke test**: installed on 2026-12-02; first smoke test done, second pending.
   - Change 1 done: device « Libra Colour » created in reader-hub by Gabriel; its token is kept in
     `~/.config/reader-hub/libra-colour.token` (0600) on the workstation.
   - Written to the Colour: `.kobo/KoboRoot.tgz` (NickelMenu v0.6.0, SHA-256 `322ff9aa…d064af`),
     `.adds/nm/reader-hub`, `.adds/reader-kobo/` (main plus the first commit of #39), and a
     `Settings.toml` copied from the H₂O's (without `[last-book]`, with this device's token and
     `epub`/`pdf` added to `dithered-kinds` for change 4).
   - Smoke test (Gabriel, 2026-12-02, about 21:51–22:01): rotation, touch, page buttons,
     frontlight warmth, night mode, reader-hub sync (first sync 76 s, then ~15 s from Wi-Fi on), a
     colour cover and a Readeck article with images all fine. Wi-Fi on/off and sleep/wake tried a
     few times, not ten.
   - Guard: proved on the device. On a wall charger, `info.log` shows three « Not suspending while
     charging » and no suspend; the power button woke it.
   - Not yet proved: a real sleep on battery. The wakes came 4–5 s after the power button, before
     `Suspend` fires (3 s + 15 s); `info.log` has no « Went to sleep ».
   - Wi-Fi level: the indicator shows the minimum where Nickel shows full bars. #40 logs the
     driver's `/proc/net/wireless` line and `wpa_cli signal_poll` once per connection to fix the
     mapping (change 2). `wifi-enable.sh` re-runs `insmod` on loaded modules (« File exists »):
     harmless, to tidy in change 2.
   - One Plato restart around 21:56, with no error in `info.log`: likely not a crash. Only 25 s
     separate the last line (21:55:42) from the new start (21:56:07), too short for a reboot or
     for Nickel then a relaunch from NickelMenu: a requested restart (`/tmp/plato_restart`).
   - Installed since: the binary of #40 (on top of the final #39), nothing else changed.
   - Next: real sleep on battery (wait 30 s before waking, three times), sleep on a charger then
     unplug (must go to sleep), Wi-Fi on where Nickel showed full bars, then `info.log`.
2. **Fixes** (one PR each): change 3 first (#39, draft), then 2 (#40 first logs the data), then 4.
3. **Docs** (change 5), done.

## Handoff (2026-12-02, evening)

Done:
- #38 (this study) and #39 (MTK sleep guard) merged into `main`. On the Colour: three real sleeps
  on battery, and the guard deferring sleep on a charger (`battery: Some(Charging)`). Not tested:
  unplugging while deferred, which should put the device to sleep.
- #40 (change 2), merged into `main` as `1618f8e`: with `wlan_drv_gen4m` the quality column of
  `/proc/net/wireless` is always 0 and the level column is the dBm as an unsigned byte (`209.` =
  −47 dBm = `wpa_cli` RSSI; Nickel showed 4 bars where Plato showed 1). `signal_level` now puts that
  dBm on the 0..70 quality scale (dBm + 110); `wifi-enable.sh` no longer reloads loaded modules;
  `info.log` gets the raw readings once per connection.
- Nickel had indexed reader-kobo's SVG icons: with Gabriel's go, the `.adds/` rows were removed
  from `content` (132) and `volume_shortcovers` (66) in `KoboReader.sqlite`, and the H₂O's
  `ExcludeSyncFolders` line added under `[FeatureSettings]`. Backups:
  `~/.local/share/kobo-backups/libra-colour-2026-12-02/`.
- #40 checked on the Colour (2026-12-02, 22:38): no more `insmod … File exists`, signal line
  `215.` = −41 dBm = `wpa_cli` RSSI, so 69 on the 0..70 scale; Gabriel saw the maximum of bars.
  Not checked: the wake-up path (only one Wi-Fi start since install), a side-by-side count with
  Nickel's bars. Look at the next `info.log` that has a `SwitchOn: wake-up`.
- Change 4, colour trial: Gabriel compared a Readeck article with and without « Apply Dithering »:
  slightly better colour on some images, not very visible overall, slower page turns. Decision:
  keep the code default (`cbz`, `png`, `jpg`, `jpeg`); the Colour's `Settings.toml` went back to it
  (2026-12-02, backup `Settings.toml.before-dithered-kinds` in the backup folder above). Documents
  opened during the trial keep « Apply Dithering » until it is unchecked in each (asked of Gabriel).
  The home thumbnails already show colour, nothing to change. Not looked at: the QR overlay. PDF:
  not of interest for now.
- Change 5, docs (#42): README « Devices » section and install step 1 `ExcludeSyncFolders`
  (before copying, so Nickel never indexes the icons), first-slice spec constraints.

Open:
1. Later: offer the sleep guard upstream (decision 6), after a few weeks on the Colour.

Rules that still hold: identify the Colour by model 390 in `.kobo/version` before any write (the
H₂O, model 384, is often mounted too and must not be touched, and another session tidies it);
write to a device only with Gabriel's go, relayed by the chef; report to the chef. Host tests need
`tools/dev-env.sh` again after a `tools/kobo-build.sh` (the Kobo build replaces the host MuPDF
libs).

Not to redo: the hardware study, the firmware check (4.46), the reader-hub token
(`~/.config/reader-hub/libra-colour.token`), the NickelMenu install (v0.6.0), the signal diagnosis.

Worktree: `.claude/worktrees/kobo-colour-2` (branch `libra-colour-dithering-decision` for change 4).

## Spontaneous reboot (2026-12-02, ~23:50)

What happened: on battery, a Readeck article closed at about 23:49:30 (the state file's time;
that build logged no saves), then three sleeps
the kernel refused (`sh: write error: Operation not permitted`, 23:49:46, 23:50:04, 23:50:23; on
the Colour that is the e-ink driver `hwtcon` still busy, KOReader #12787), a wake at 23:50:27, and
nothing more in `info.log`. Gabriel saw a sudden full restart with the « kobo by Fnac » splash,
without holding the power button. Plato relaunched at 23:56:48 found an empty
`.reader-hub-state.json` and downloaded the whole library again.

Established:
- The device restarted, not just Plato: Gabriel saw the boot splash, and a crash of Plato alone
  can't empty the state file, written to a temporary file, synced, then renamed.
- The state file was whole on disk: each `suspend.sh` runs `sync` first.

Likely, not proved: its 0 bytes with its 23:49:30 time are what `fsck.fat` leaves when it
truncates a file whose clusters it found damaged, so something wrote to the volume after 23:50:27
and the reset caught it unsynced. No `FSCK*.REC`, `.tmp` or `.part` left (`fsck.fat -a` truncates
without saving).

Also established:
- Not the known MTK hang when sleeping on a charger (#39): it was not plugged in.
- Refused sleeps alone don't restart the device: KOReader sees them in loops on the Colour.
- The device booted at about 23:56:20: on 2026-12-03 at 09:06:19 the first #48 start line gave an
  uptime of 32 999.98 s. The kernel kept running, or hung, for up to ~6 minutes after the last
  line before restarting, which fits a hang then the watchdog.

Open: what crashed the kernel (likely around the aborted suspends, `hwtcon` or the MediaTek Wi-Fi
driver, then the watchdog). Nothing in `info.log` can tell. Fixed meanwhile: a lost state no longer
refetches the files on disk (#47). For the next time (#48): Plato start and exit lines with the
uptime (a start with no exit before it is a restart of the device), the state file size at each load
and save, the kernel log at the first refused sleep, and once per boot the kernel command line,
the reset-related kernel lines and any new kernel log kept from before the boot (pstore,
`last_kmsg`) with its crash markers, copied to `.adds/reader-kobo/crash/`. Such a log may hold the
previous boot's log after a clean restart too: the markers (panic, oops, watchdog) tell.

After the spontaneous reboot, the Colour had kept no kernel log (#48 on the device, 2026-12-03,
in the boot that followed it, uptime 33 886 s): `boot: no saved kernel log (pstore, last_kmsg)`,
with pstore absent, unsupported or empty (the script doesn't tell which), and no
`androidboot.bootreason` or similar in the kernel command line. Nine hours after boot, `dmesg` had
no reset-related line left either. A hang cut by the watchdog may leave nothing where a panic
would: `boot-report.sh` stays on and reports a saved log if a later boot finds one. Otherwise the
cause of a next reboot will be inferred from the `boot:` and `plato-supervisor:` lines (a start
with no exit before it, the uptime giving the boot time) and what precedes them in `info.log`,
such as the `dmesg` of a first refused sleep.

## USB share delay (2026-12-03)

The Colour shows up on the computer about 22 s after the share is accepted; the Libra H₂O in
0.1–0.2 s (50 plugs since 2026-11-21). Not a regression: the Colour's first plug into Gabriel's
PC, on 2026-12-02, already took 21.8 s. Nothing to fix in reader-kobo (decision of Gabriel).

Cause: as soon as the cable is plugged in, the Colour shows the host a high-speed device although
no gadget is bound yet, and that device never answers. The host's kernel log has
`new high-speed USB device`, then `device descriptor read/64, error -110` at +5 s and +21 s
(`usbcore.initial_descriptor_timeout`, 5 s), and only its next try, with a new device number,
sees the gadget that Nickel or `usb-enable.sh` bound in the meantime, usually 2 to 5 s after the
plug. When the share is accepted more than ~25 s after the plug, that first try has died on its
own and the gadget is seen at once. The 4 fast shares in the host's log (2026-12-02 and 03) had
no such early device: the host's first line came with the bind.

Measured with Gabriel, Colour under Nickel alone (reader-kobo not running), one plug per case:

| Case | Shows up on the host |
|---|---|
| Accepted after 37 s | at once after « Connect »; the device was seen at the plug, before any share |
| Accepted at once, Colour's usual USB-C port (AMD xHCI, bus 1) | 21.7 s, two timeouts |
| Accepted at once, H₂O's usual port (other controller, other cable) | 21.8 s, two timeouts |

The 13 slow plugs under Plato from 2026-12-02 to 2026-12-03 have the same pattern, with
`info.log` (`SwitchOff: USB sharing`, `Plato exited`) dating the gadget bind 2 to 5 s after the
plug. So it is the Colour's MTK kernel or hardware, shared by Nickel and reader-kobo, and not the
PC or its port. Not tested: the H₂O on the Colour's USB-C port (no cable).

Not done, kept in case the delay becomes a nuisance: toggling the UDC's `soft_connect` in
`usb-enable.sh` before the bind, so the host drops the first try (uncertain gain: the host may
still wait for the timeout in progress), or lowering `usbcore.initial_descriptor_timeout` on the
PC.

## Decisions (Gabriel, 2026-12-02)

All the recommendations below were accepted:

1. Stay on 4.46; refuse the 6.0 beta and 5.x updates until NickelMenu supports them.
2. Greys first for reader-kobo's own UI, with an `epub`/`pdf` `dithered-kinds` trial (change 4).
3. One reader-hub token per Kobo.
4. One binary for both devices.
5. Run both devices for a few weeks, then decide which is the main one.
6. Offer the MTK sleep guard upstream later, once it has run on the Colour.

## Design questions for Gabriel

1. **Stay on 4.46?** The device runs 4.46.23852. *Recommendation: yes: refuse the 6.0 beta and 5.x
   updates until NickelMenu supports them; check the version after each Kobo-store sync, and avoid
   store syncs on Wi-Fi when not needed. Change 6 only if an update slips through.*
2. **Colour or greys first?** *Recommendation: greys first for reader-kobo's own UI; do change 4 to
   decide how EPUB/PDF are refreshed; leave change 7 for later.*
3. **A separate device on reader-hub?** *Recommendation: yes, one token per Kobo.* Positions made on
   the other Kobo then arrive as "someone else moved it" and are applied best-effort from the
   approximate text count, which the current design already allows. Revisit the server-side native
   locator cache (a non-goal "for one Kobo") only if cross-device positions prove too imprecise.
4. **Same build for both devices?** *Recommendation: yes, one binary* (the target, glibc 2.19 sysroot
   and `device.rs` already cover both).
5. **Which device is the main one?** It sets priorities: if the Colour becomes the daily reader,
   change 3 comes before daily use and change 2 before new features. *Recommendation: run both for a
   few weeks, then decide.*
6. **Push the MTK sleep guard upstream?** *Recommendation: yes, to thataboy then baskerville, after
   it has run on the Colour for a while (PR #423 floated the idea); it keeps our divergence small.*

## Sources

- Plato: issue #364 (Libra/Clara Colour support), PR #423 (MTK suspend), commits `6506454` and
  `38ecc13` in this repository.
- KOReader: PR #12221 (Kaleido/MTK refactor, no suspend while charging), PR #12401 (Kobo v5
  firmware, NTX plug ioctl), issue #12867 (touch lag on the Libra Colour, open), issue #16422
  (fw 6.0 battery node), `frontend/device/kobo/device.lua` (battery paths).
- Kobo help centre: firmware 5.18.270971 notes, downgrade warning.
- NickelMenu site (pgaskin.net/NickelMenu): 4.x, not 5.x.
- ReaderTweaks NickelMenu guide: no official 5.x/6.0 support; 6.0 beta for the Libra Colour, Clara
  Colour and Clara BW.
