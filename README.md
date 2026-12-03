# reader-kobo

Kobo client for [reader-hub](https://github.com/Crocmagnon/reader-hub), a self-hosted sync server for e-readers. reader-hub gathers what you read from several sources — articles from [Readeck](https://codeberg.org/readeck/readeck), feed entries from [Miniflux](https://miniflux.app), books from [BookOrbit](https://github.com/bookorbit/bookorbit) — and serves them to your devices as collections defined on the server. reader-kobo downloads them, shows each collection (or group of collections) as a folder, and sends your reading back: progress, finished, unread. It is a fork of [Plato](https://github.com/baskerville/plato) by Bastien Dejean, through [thataboy's fork](https://github.com/thataboy/plato), and stays close to it so upstream changes can be merged in. License: AGPL-3.0.

What reader-kobo adds to thataboy's Plato:

- A « Reader hub » library: collections as folders, groups of collections as folders with a second row of sub-folders (sorted ignoring case and accents), books carrying their series and number.
- Two-way sync from the status line menu (« Synchroniser »): downloads with progress (« Téléchargement N/M »), reading positions and statuses pushed to the sources, offline queue.
- A three-position Wi-Fi setting (« Wi-Fi » menu: « Toujours allumé », « Autorisé », « Éteint »; `wifi = "always" | "on-demand" | "off"` in `Settings.toml`): one manager switches the radio on for whatever needs it (only explicit gestures when « Éteint »), off after `wifi-idle-off` minutes without use and on sleep, and detects the connection by its default route (`/proc/net/route`). Automatic syncs pause after a failed Wi-Fi wait (« Synchroniser et reprendre » lifts the pause).
- Fixed-length progress bars in the library, the list kept on its page after a sync, a French AZERTY keyboard layout.
- Frontlight gestures: a tap in the bottom-left corner toggles the light in the reader; a vertical swipe on the left or right 12 mm edge adjusts the intensity (left) or the warmth (right, premixed frontlights only) in the reader and on the home book list, in KOReader-style steps, with the level shown in a notification.
- Image viewer: in EPUB and HTML books, a tap and hold on an image shows it full screen (KOReader-style), turned with the device as the rotation lock allows; a tap, swipe or page button closes it, and the book takes the device's new orientation.
- Sleep, USB share and power-off screens in French (« En veille », « Partage USB », « Éteint »), with the reader-hub logo under the text (`logo:`, and the fallback of `cover:` and image folders), instead of Plato's dodecahedron: in colour on colour screens, grey otherwise, the same size under every text (`icons/reader-hub.svg`, `icons/reader-hub-dark.svg` on black).
- A fix for a layout panic on zero-width blocks (proposed upstream).
- Development tools: an emulator driven through a control socket (`tools/emu`), end-to-end scenarios against a real local stack (`tools/e2e/run.py`, stack in reader-hub's `dev/stack`), and the Kobo build (`tools/kobo-build.sh`).

All reader-hub code lives in `crates/core/src/reader_hub/` (domain and adapters); the rest of Plato is touched only through small hooks, listed by `git diff upstream/master -- crates/ ':!crates/core/src/reader_hub'`.

### Devices (reader-kobo)

One binary for both devices, each with its own reader-hub device token:

- *Libra H₂O* (model 384, firmware 4.38).
- *Libra Colour* (model 390, firmware 4.46; stay on 4.x, NickelMenu does not support 5.x or the 6.0 beta):
  - MediaTek: the device does not go to sleep while plugged in (wall or computer), whether the power button, the cover or the idle timer asks: sleeping while charging can hang the kernel. The sleep screen shows and the light and Wi-Fi go off, but the actual suspend is retried every 15 s while plugged in.
  - MediaTek: the Wi-Fi level comes from the driver's dBm (the quality column of `/proc/net/wireless` is always 0 with `wlan_drv_gen4m`).
  - Kaleido screen: books, images and covers show in colour with the default settings. « Apply Dithering » (per document; `dithered-kinds` sets it for documents never opened) switches to the colour waveforms and the driver's dithering: slightly richer colour on some images, slower page turns.

### Installation (reader-kobo)

1. Before copying anything, so that Nickel does not index reader-kobo's files (reader-kobo's icons would show up as books): with the e-reader shared over USB, add this line under `[FeatureSettings]` in `.kobo/Kobo/Kobo eReader.conf` (create the section if missing), then eject:

   ```ini
   ExcludeSyncFolders=(\\.(?!kobo|adobe).+|([^.][^/]*/)+\\..+)
   ```

   Nickel then ignores dot folders at the root (`.adds/` included, `.kobo*` and `.adobe*` excepted) and dot files in sub-folders: books kept in a hidden folder no longer show in Nickel.
2. Take the package `reader-kobo-<version>-kobo.zip` of the latest [release](https://github.com/Crocmagnon/reader-kobo/releases) (or build it, see [doc/BUILD.md](doc/BUILD.md), `tools/kobo-build.sh`) and copy its contents (or those of `dist/`) to `/mnt/onboard/.adds/reader-kobo/` on the e-reader.
3. With [NickelMenu](https://pgaskin.net/NickelMenu/), create `/mnt/onboard/.adds/nm/reader-hub` with the line from `contrib/nickelmenu-reader-hub`:

   ```
   menu_item : main : Reader hub : cmd_spawn : quiet : exec /mnt/onboard/.adds/reader-kobo/plato.sh
   ```

4. Create `/mnt/onboard/.adds/reader-kobo/Settings.toml` from `Settings-sample.toml` and add:

   ```toml
   keyboard-layout = "Français"  # optional: AZERTY, accents on Alt+Shift; before any [section]

   [reader-hub]
   url = "https://reader-hub.example"
   token = "<device token>"

   [reader]
   ignore-document-css = true  # recommended: Readeck article CSS is replaced by css/epub-user.css
   ```

---

![Logo](artworks/plato-logo.svg)

*Plato* is a document reader for *Kobo*'s e-readers, created by [Bastien Dejean](https://github.com/baskerville)

*The rest of this README is thataboy's, about his fork:*

This fork by me contains changes and additional features you may find useful, including:

- Themes, CSS tweaking.
- Google translate and wikipedia search.
- Page scrubber.
- Updated library view, including cover view.
- Progress bar
- lots more.

[![Tn05](artworks/thumbnail05.png)](artworks/screenshot05.png) [![Tn06](artworks/thumbnail06.png)](artworks/screenshot06.png) [![Tn07](artworks/thumbnail07.png)](artworks/screenshot07.png) [![Tn08](artworks/thumbnail08.png)](artworks/screenshot08.png)

## Installation

If you already have Plato installed, simply download latest release [here](https://github.com/thataboy/plato/releases) then extract the entire zip file's content into where Plato is installed, usually `./adds/plato`, overwriting everything (your settings will be preserved).

If this is your first time installing Plato, the easiest way is to get the
[Plato one-click install package from mobileread.com](https://www.mobileread.com/forums/showthread.php?t=314220). After installing that, do the step above to install my version of Plato.

## Documentation

Read the [full install and set up guide](doc/GUIDE.md) and [user manual](doc/MANUAL.md).

Read the [build guide](doc/BUILD.md) if you want to build the app yourself.

## Supported firmwares

Any 4.*X*.*Y* firmware, with *X* ≥ 6, will do.

## Supported devices

- *Libra Colour*.
- *Clara Colour*.
- *Clara BW*.
- *Elipsa 2E*.
- *Clara 2E*.
- *Libra 2*.
- *Sage*.
- *Elipsa*.
- *Nia*.
- *Libra H₂O*.
- *Forma*.
- *Clara HD*.
- *Aura H₂O Edition 2*.
- *Aura Edition 2*.
- *Aura ONE*.
- *Glo HD*.
- *Aura H₂O*.
- *Aura*.
- *Glo*.
- *Touch C*.
- *Touch B*.

## Supported formats

- PDF, CBZ, FB2, MOBI, XPS and TXT via [MuPDF](https://mupdf.com/index.html).
- ePUB through a built-in renderer.
- DJVU via [DjVuLibre](http://djvu.sourceforge.net/index.html).

## Features

- Crop the margins.
- Continuous fit-to-width zoom mode with line preserving cuts.
- Rotate the screen (portrait ↔ landscape).
- Adjust the contrast.
- Define words using *dictd* dictionaries.
- Annotations, highlights and bookmarks.
- Retrieve articles from online sources through [hooks](doc/HOOKS.md) (an example *wallabag* [article fetcher](doc/ARTICLE_FETCHER.md) is provided).

[![Tn01](artworks/thumbnail01.png)](artworks/screenshot01.png) [![Tn02](artworks/thumbnail02.png)](artworks/screenshot02.png) [![Tn03](artworks/thumbnail03.png)](artworks/screenshot03.png) [![Tn04](artworks/thumbnail04.png)](artworks/screenshot04.png)

## Donations

[![Donate](https://img.shields.io/badge/Donate-PayPal-green.svg)](https://www.paypal.com/cgi-bin/webscr?cmd=_s-xclick&hosted_button_id=KNAR2VKYRYUV6)
