# Build Plato for Kindle Voyage

Build from the repository root on `master`. The package targets a jailbroken
Kindle Voyage running firmware **5.10.3** with KUAL installed. The launcher
checks the model and firmware before starting Plato.

## Build and package

Install Rust with Cargo and rustup, Zig **0.15.2**, GNU Make available as
`make`, Python 3, and the `curl`, `shasum`, `tar`, `zip` and `unzip`
utilities. The Kindle build cross-compiles a static ARMv7 musl executable.

From the repository root, add the Rust target and build:

```sh
rustup target add armv7-unknown-linux-musleabihf
ZIG=/absolute/path/to/zig sh tools/kindle-build/build.sh
```

The build downloads and verifies pinned MuPDF and DjVuLibre source archives,
then builds the native libraries and the Rust binaries. Subsequent builds
reuse files in `target/kindle`. Set `JOBS` to change the native build's
parallelism from its default of four jobs.

The reader ZIP needs `resources/blue_noise-128.png`. If it is missing,
fetch it with `./download.sh 'resources/blue_noise-128.png'`, which also
requires `wget` and `jq`. If you already have the file somewhere else,
set `PLATO_KINDLE_RESOURCES` to the absolute path to its containing directory.

```sh
sh tools/kindle-build/package-reader.sh
unzip -t target/kindle/plato-voyage-0.5.8.zip
```

| Output | Default path |
| --- | --- |
| Reader binary | `target/kindle/cargo/armv7-unknown-linux-musleabihf/release-lto/plato` |
| KUAL reader package | `target/kindle/plato-voyage-0.5.8.zip` |

To keep the build cache across `cargo clean` in the repository, export
`PLATO_KINDLE_BUILD` as an absolute path outside `target` before building.
Use the same value when packaging and look for the ZIP in that directory.

## Install or update on the Voyage

1. For a first install, mount the Kindle over USB and extract the
   reader ZIP at the root of the Kindle drive. It creates
   `extensions/plato-voyage/`.
2. For a full upgrade including launcher scripts, quit Plato and mount
   the Kindle over USB. Back up the existing `extensions/plato-voyage/` folder.
   Extract the ZIP on your computer. Copy `bin/plato`, `bin/start.sh`,
   `bin/standalone.sh`, `bin/framework.lua`, `config.xml` and `menu.json`
   from the new extension to the same paths on the Kindle. Keep your
   existing settings, books and library metadata.
3. Eject and unplug, then open **KUAL → Plato Voyage**. Choose one of
   the two launch modes below. Use **Menu → Quit** to return to Kindle.
4. To roll back, restore the six files together from the backup.

## Launch modes

**Start standalone Plato** frees memory for reading by stopping
the Kindle interface until you quit. This mode requires LuaJIT at
`/mnt/us/koreader/luajit` from an installed copy of KOReader. It uses
the interpreter without starting KOReader. If LuaJIT is unavailable,
use the other launch mode.

**Start with Kindle framework** leaves the Kindle framework running.
This mode uses the Kindle screensaver and needs no KOReader installation.

Both modes support PagePress, the power button, brightness, manual
rotation and sleep. With the framework stopped, Plato draws the sleep
screen. In `Settings.toml`, set `suspend` under `[intermissions]` to an
image path, an image directory, `"cover:"` for the most recently opened
in-progress book, or `"logo:"`.

## USB transfers

Connecting to a computer prompts once. Cancel to keep reading. If the
cable is already attached, select **Menu → USB Connect**. Wall charging
leaves the reader open.

Confirming saves your position and closes the reader before the Kindle
shares storage. Without the framework, Plato shows **Shared** and turns
off the light while the drive is mounted. If sharing does not start, the
launcher retries through the Kindle interface. With the framework running,
the Kindle handles the USB screen.

Always eject the drive safely. Wait for Plato to return before starting
another transfer. The launcher restores the selected mode and uses your
import and resume-reading preferences. If it cannot restart automatically,
open Plato again through KUAL.

## Run the rendering test

The normal build compiles only the reader. Build the rendering-test binary explicitly, then create its separate package:

```sh
PLATO_KINDLE_BIN=plato-render-smoke ZIG=/absolute/path/to/zig sh tools/kindle-build/build.sh
sh tools/kindle-build/package-smoke.sh
```

Extract the generated `plato-render-smoke-0.1.0.zip` at the Kindle drive root.
Eject and unplug, then select **KUAL → Plato Rendering Test → Render sample
PDF and EPUB**. Wait up to 45 seconds before reconnecting USB. Share the newest
`plato-diagnostics/render-smoke-*.txt`. Each fixture should report page
dimensions and nonzero dark and light pixel counts, followed by exit status 0.

The test rasterizes the two bundled documents in memory and records results
in the report. Its KUAL extension is separate from the display and input probes.

## Wi-Fi and manual rotation

In the top-right Plato menu, use **Enable Wi-Fi** to control the stock
Kindle radio. Plato connects through saved Kindle Wi-Fi profiles. Set up a
new network in the stock Kindle settings first.

Use **Menu → Rotate** to choose 0°, 90°, 180°, or 270°. The touch targets
and PagePress orientation follow the display. The Kindle framebuffer
stays in its stock mode during the session so the launcher can restore
the stock screen on exit.

## Update Plato without leaving the reader

Use either the cable prompt or **Menu → USB Connect**. Once the drive
mounts, you can edit `extensions/plato-voyage/Settings.toml`, add fonts
or replace `extensions/plato-voyage/bin/plato` with a compatible Voyage
build. Keep a backup of the working binary. Finish copying before you
eject the drive.

Every successful eject starts a fresh reader process from the drive.
It reads the current settings and fonts even if the binary is unchanged.
In framework-free mode the Kindle interface stays stopped throughout
normal transfers. The launcher scripts and Lua helper stay in memory,
so changes to those files take effect on the next launch from KUAL.

## Library and font settings

In `Settings.toml`, set `name` in
the appropriate `[[libraries]]` entry to change the display name. Set
`font-path` under `[reader]` to point at your custom fonts. Relative paths
such as `books` and `bookfonts` are relative to `extensions/plato-voyage/`.
A book's saved font selection takes precedence over the reader default.

## Kindle device profiles

The reader launcher checks the device and firmware before pausing stock
services. The reader selects a profile using the model code in `/proc/usid`
and reports the model name without printing the serial. The Voyage profile
requires firmware 5.10.3.

The profile in `crates/core/src/device/kindle.rs` supplies display geometry,
input devices, key codes, and power paths. Page keys are optional per profile.
Voyage still expects its PagePress node. A future profile without page keys
can omit it. New driver interfaces require their own backend and hardware
testing. The Voyage launcher and refresh protocol remain specific to Voyage.

Upgrade the launcher and binary together using the reader ZIP. On Voyage,
confirm that KUAL launches the reader, touch and both PagePress keys work in
portrait and landscape, and quit returns to the stock screen. The reader log
should report `Supported device: Kindle Voyage (Kindle 5.10.3)` at startup.

Run the launcher simulations on a host with dash and Python 3 using
`python3 tools/kindle-build/test-standalone.py`. See the
[Voyage port notes](../../notes/KINDLE_VOYAGE_PORT.md) for service handoff
and eject recovery details.

## Optional page profiling

The default build omits profiling. To build with tap and rendering traces:

```sh
ZIG=/absolute/path/to/zig sh tools/kindle-build/build.sh --features page-profiling
```

The shared profiler keeps Voyage trace labels in the reader diagnostics log.
Profiling builds wait for tapped page updates to complete; allow each page to
settle before tapping again when comparing traces. Rebuild without the feature
before packaging a normal reader release.
