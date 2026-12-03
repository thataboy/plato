# Sleep screen: what Plato shows and what can change

Status: study, waiting for Gabriel's choice. Date: 2026-12-03.

Question: can reader-kobo's sleep screen be changed?

## Verdict

Yes, and most of it without code: Plato already has four sleep screen modes, chosen by one line of
`Settings.toml`. There is no menu for it, which is why it looks fixed. Changes to how a mode
behaves (B1, B2 below) stay in `crates/core/src/view/intermission.rs` and `settings/mod.rs`; a menu
entry (B3) or an information screen (C) touch more.

## What Plato does today

When the device goes to sleep (power button, sleep cover, or `auto-suspend` after 30 minutes idle),
`crates/plato/src/app.rs` pushes an `Intermission` view over the screen, does a full e-ink refresh,
then suspends. E-ink keeps the image while the device sleeps. The same view serves two other
moments, each with its own setting: power off and USB share.

What the view draws is set in `Settings.toml`, section `[intermissions]`
(`crates/core/src/settings/mod.rs`). Plato always writes this section, so it is in each device's
file:

```toml
[intermissions]
suspend = "cover:"   # default
power-off = "logo:"  # default
share = "logo:"      # default
```

Each value is one of (`crates/core/src/view/intermission.rs`, `Intermission::new`):

| Value | Shows |
|---|---|
| `"cover:"` (default for sleep) | The cover of the most recently opened book whose status is *reading* (opened, not finished), in the **current library**. EPUB: the cover declared in the book, or an image named like a cover, or else the first page. PDF/CBZ: the first page. Scaled to fit, centred, white bars. If no book is in progress: the text below. |
| `"logo:"` | The word "Sleeping" ("Powered off", "Shared") and Plato's dodecahedron, on white (on black for power off). |
| a path to a file | That file's first page, scaled to fit, centred: PNG or JPEG, but also anything Plato opens (SVG, PDF…). |
| a path to a folder | A random PNG/JPEG from the folder and its subfolders (hidden files skipped), a new one each time. The order is shuffled so none repeats before all have shown, until Plato restarts (a USB share counts) or the number of images changes. |

A relative path is relative to reader-kobo's folder (`.adds/reader-kobo/`, where `contrib/plato.sh`
starts it), so `suspend = "sleep"` reads `.adds/reader-kobo/sleep/`; an absolute path
(`/mnt/onboard/…`) is unambiguous. A path that does not exist falls back to the text. A file that
exists but cannot be opened, or a `cover:` book that fails to open, gives a blank white screen.
Images keep their colours on the Libra Colour (the view asks for the device's colour samples) and
are greyscale on the H₂O.

So, on Gabriel's devices now, unless `Settings.toml` was edited: the cover of the book in progress
in the library on screen, or "Sleeping" when that library has nothing in progress.

### Limits of `cover:` worth knowing

- **Current library only.** Switching to another library (e.g. a reader-hub one) changes which book
  is picked; a library with nothing in progress shows "Sleeping".
- **Finished books are skipped**, even the one open on screen once its last page is reached:
  the device then shows the previous book in progress, or "Sleeping".
- **Articles without a cover** (likely for reader-hub articles: Readeck EPUBs, not checked) show
  their first page, near full screen.
- No title, progress, battery or clock on the screen.

## Options

### A. Configure what exists (no code)

Procedure: plug the device into the computer and accept USB sharing (Plato saves its settings and
stops), edit `.adds/reader-kobo/Settings.toml`, set `suspend` to an image or a folder, copy the
images, eject: Plato restarts and reads the file. Plato saves `Settings.toml` at every sleep and on
exit, so an edit made while it runs is lost. Each device has its own file.

Risk: a wrong path only falls back to "Sleeping", but a TOML syntax error (a missing quote) or a
misspelt or deleted key stops Plato from starting: "Reader hub" in NickelMenu seems to do nothing
until the file is fixed over USB.

Tip for images: portrait, at the screen's size (both devices are 1264×1680), PNG; colour is shown
only on the Libra Colour.

### B. Small changes to the existing modes (code)

1. **Cover of the last book opened, whatever its library or status.** Plato already records it
   (`last_book`, set at each opening, in any library): a dozen lines, finished books included.
   Picking "the last book *in progress* across all libraries" would instead mean loading every
   library's database at each sleep: more code and slower, not recommended.
2. **Fallback**: with no book to show, an image or folder instead of "Sleeping"
   (e.g. cover, else the folder). A few dozen lines.
3. **Menu entry** to choose the mode from Plato's menus instead of editing `Settings.toml`. Plato
   has no settings screen for this; the most a small change can do is a fixed list (cover / logo /
   folder `sleep/`). Touches the menus and `app.rs` as well, so larger than B1 or B2.

### C. An information screen (code, larger)

Cover with a band showing title, author, progress (%, or page/total), and possibly battery level
and time of sleep; or a text-only screen with the same. Doable in the same view (the fonts and
drawing helpers are there), but needs a layout decision and device trials on both screens. Note
that the time shown would be the time the device went to sleep, frozen.

## What is not checked

- Nothing was run on a device; the devices were not mounted. Everything above is read from the code
  and was checked against it by an independent review.
- The current `suspend` value in each device's `Settings.toml` (default `cover:` assumed).
- Whether reader-hub's articles carry a cover image.
