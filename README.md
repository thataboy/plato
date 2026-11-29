# reader-kobo

Client Kobo de [reader-hub](https://github.com/Crocmagnon/reader-hub), le serveur de synchronisation de lecture : il récupère les articles (Readeck) et synchronise l'état de lecture. C'est un fork de [Plato](https://github.com/baskerville/plato) de Bastien Dejean, via le fork de [thataboy](https://github.com/thataboy/plato). Licence AGPL-3.0.

### Installation (reader-kobo)

1. Construire le paquet (voir [doc/BUILD.md](doc/BUILD.md), `tools/kobo-build.sh`) et copier le contenu de `dist/` dans `/mnt/onboard/.adds/reader-kobo/` sur la liseuse.
2. Avec [NickelMenu](https://pgaskin.net/NickelMenu/), ajouter dans `/mnt/onboard/.kobo/nickel-menu/reader-kobo` (fichier `contrib/nickelmenu-reader-hub`) :

   ```
   menu_item : main : Reader hub : cmd_spawn : quiet : exec /mnt/onboard/.adds/reader-kobo/plato.sh
   ```

3. Créer `/mnt/onboard/.adds/reader-kobo/Settings.toml` à partir de `Settings-sample.toml` et ajouter :

   ```toml
   [reader-hub]
   url = "https://reader-hub.example"
   token = "<token de l'appareil>"

   [reader]
   ignore-document-css = true  # recommandé : le CSS des articles Readeck est remplacé par css/epub-user.css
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
