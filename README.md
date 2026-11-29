# reader-kobo

Kobo client for [reader-hub](https://github.com/Crocmagnon/reader-hub), the reading sync server: it fetches articles (Readeck) and syncs reading state. It is a fork of [Plato](https://github.com/baskerville/plato) by Bastien Dejean, through [thataboy's fork](https://github.com/thataboy/plato). License: AGPL-3.0.

### Installation (reader-kobo)

1. Build the package (see [doc/BUILD.md](doc/BUILD.md), `tools/kobo-build.sh`) and copy the contents of `dist/` to `/mnt/onboard/.adds/reader-kobo/` on the e-reader.
2. With [NickelMenu](https://pgaskin.net/NickelMenu/), create `/mnt/onboard/.adds/nm/reader-hub` with the line from `contrib/nickelmenu-reader-hub`:

   ```
   menu_item : main : Reader hub : cmd_spawn : quiet : exec /mnt/onboard/.adds/reader-kobo/plato.sh
   ```

3. Create `/mnt/onboard/.adds/reader-kobo/Settings.toml` from `Settings-sample.toml` and add:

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
