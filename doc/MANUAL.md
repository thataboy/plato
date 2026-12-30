Table of Contents
=================

* [Home](#home)
   * [Address bar](#address-bar)
   * [Navigation bar](#navigation-bar)
   * [Shelf](#shelf)
   * [Search bar](#search-bar)
      * [Field selectors](#field-selectors)
      * [State selectors](#state-selectors)
   * [Bottom bar](#bottom-bar)
* [Reader](#reader)
   * [Viewer](#viewer)
      * [Text Selection](#text-selection)
   * [Changing settings and defaults](#changing-settings-and-defaults)
   * [Bottom bar](#bottom-bar-1)
   * [Top bar](#top-bar)
* [Home &amp; Reader](#home--reader)
   * [Menus](#menus)
   * [Top bar](#top-bar-1)
   * [Bottom bar](#bottom-bar-2)
   * [Keyboard](#keyboard)
* [Applications](#applications)
   * [Dictionary](#dictionary)
   * [Calculator](#calculator)
* [Input Fields](#input-fields)
* [Annex](#annex)
   * [Combination Sequences](#combination-sequences)

<!-- Created by https://github.com/ekalinin/github-markdown-toc -->

# Home

The following swipe sequences are recognized:

- Arrow west/east: go to the first/last page.
- Arrow north: set the current directory to the library's path.
- Arrow south: toggle the search bar.

## Address bar

When the navigation bar is present, this optional bar can be shown by swiping from the top bar to the shelf, and hidden by swiping from the shelf to the top bar.

## Navigation bar

This optional bar can be shown by swiping from the top bar to the shelf, and hidden by swiping from the shelf to the top bar.

This bar shows at most `max-levels` directory levels starting at the current directory. It can be used to navigate within the directory hierarchy.

- Tap to select/de-select a directory.
- Swipe north/south to resize.
- Swipe west/east to go to the next/previous page.

## Shelf

This is a view of the books within the current directory.

- Swipe west/east to go to the next/previous page.
- Tap on a book entry to open it.

The following swipe sequences are recognized:

- Arrow west/east: go to the first/last page.
- Top or bottom left/right corner: go to the previous/next status change.

## Search bar

The input's text is interpreted as a regular expression, and a book will match if any of its title, subtitle, author, series or file path matches.

One can target specific fields or states using selectors. A selector is a sequence of characters that starts with a single quote and is followed by a letter which represent a field or a state.

### Field selectors

The text that will be searched for is given after the selector.

- *t*: title.
- *u*: subtitle.
- *a*: author.
- *y*: year.
- *l*: language.
- *p*: publisher.
- *s*: series.
- *e*: edition.
- *v*: volume.
- *n*: number.

### State selectors

An exclamation mark can be prepended to a state selector's letter to invert its meaning.

- *R*: reading.
- *N*: new.
- *F*: finished.
- *A*: has annotations.
- *B*: has bookmarks.
- *O*: opened after the given date and time.
- *D*: added after the given date and time.

## Bottom bar

Tap and hold the next/previous page icon to go the last/first page.

Tap the library label to bring up the library menu.

# Reader

## Viewer

The screen is divided into nine regions:

![Touch Regions](../artworks/touch_regions.svg)

Tap gestures by region:

- *WS* (West Strip):
	- Normal Mode: previous page.
	- Search Mode: previous results page.
- *ES* (East Strip):
	- Normal Mode: next page.
	- Search Mode: next results page.
- *CR* (Center Rectangle) and *SS* (South Strip): toggle the top and bottom bars.
- *NS* (North Strip): bring up the book menu.
- *NWC* (North-West Corner): previous location.
- *NEC* (North-East Corner): toggle bookmark.
- *SWC* (South-West Corner): toggle the table of contents in normal mode, previous page in search mode.
- *SEC* (South-East Corner): go to page in normal mode, next page in search mode.

While reading EPUB or HTML, tap the bottom edge of the screen to toggle the progress bar.

In an EPUB, tap the number at the right end of the mini progress bar to switch
between turns left in the chapter (➤, the default) and turns left in the book
(◆). Hold the number to make that choice the default for other books. Plato
remembers a different choice for an individual book.

You can also tap or hold the label while it shows `-- ➤` or `--- ◆`. The
dashes remain until an exact count is available. In chapter mode, the mini
bar shows the book count for eight seconds when Plato finishes calculating
it, then returns to the chapter count. Reopening a book with a saved count
skips the preview. Changing the counter leaves page numbers, bookmarks and
the progress bar itself unchanged.

Swipe west/east to go to the next/previous page.

Swipe north/south to scroll the page stream when the zoom mode is fit-to-width. If the scroll mode is set to *page*, the scrolling is limited to the current page.

Rotate to change the screen orientation (one finger is the center, the other describes the desired rotation with a circular motion around the center: the two fingers should land and take off simultaneously).

Spread (resp. pinch) horizontally to switch the zoom mode to fit-to-width (resp. fit-to-page).
Spread (resp. pinch) vertically to switch the scroll mode to *screen* (resp. *page*).
Spread (resp. pinch) diagonally to zoom in (resp. out) on the current page (the zoom mode is set to *custom*).

When the zoom mode is *custom*:
- Tapping a peripheral region moves the view port in the corresponding direction.
- Swiping moves the view port in the swipe's opposite direction.

The following swipe sequences are recognized:

![Swipe Sequences](../artworks/swipe_sequences.svg)

- Arrow west/east: go to the previous/next chapter in normal mode, the first/last results in search mode.
- Arrow north/south: start searching text backward/forward.
- Top left/right corner: go to the previous/next bookmark.
- Bottom left corner: guess the frontlight if there's more than two frontlight presets defined, toggle the frontlight otherwise.
- Bottom right corner: toggle the dithering mode.

When **not** in *custom* zoom mode, the following diagonal swipe sequences are recognized:

- to northeast ↗ : toggle inverted mode
- to southwest ↙ : go back to home screen
- to northwest ↖ : rotate screen 90 degrees counterclockwise
- to southeast ↘ : rotate screen 90 degrees clockwise

Simultaneous swipe sequences:

- Cross (east arrow with the left hand, west arrow with the right hand): go back to the home screen.
- Diamond (west arrow with the left hand, east arrow with the right hand): toggle the top and bottom bars.
- Top left/right multi-corner: go to the previous/next annotation or highlight.

### Text Selection

To select text, tap and hold the first or last word of the selection. Wait for the selection feedback. Move your finger on the other end of the selection and lift it. If you've made a mistake, select *Adjust Selection* and tap on the correct ends; tap and hold the selection when you're done.

## Changing settings and defaults

When you change the margin width / font family / font size / font weight / line height / text align setting via the user interface, the change only applies to the book you are reading; the default setting is unchanged. This is by design and it's usually the behavior you want. To save a setting as the default, tap and hold on the corresponding icon. The new default will apply to subsequent books you open.

Conversely, you can set all the above settings to use default values via the book menu.

## Bottom bar

In an EPUB, `ℓ 43.5 / 380` gives your current location to one decimal place
and the book’s total length rounded to a whole number. One location represents
2,048 bytes of uncompressed source text, including markup. Locations stay the
same when you change the font or margins. The table of contents shows the
starting location of each chapter and subsection on the right. PDF and DjVu
entries show page numbers.

The expanded bottom bar shows how many page turns remain in the current
EPUB chapter. It shows zero on the last screen and leaves the count blank
when the exact number is unknown. The mini progress bar shows dashes instead.

By default, Plato displays the first page, then paginates the EPUB in the
background. It counts the remaining turns in your current chapter first,
even when the chapter spans many files. If you jump ahead or back, Plato
finishes the file in progress, then prioritizes your new chapter. It keeps
the work already done. Changing the font size or another layout setting
starts a pass for the new layout.

To disable whole-book pagination, set `idle-pagination = false` under
`[reader]` in `Settings.toml`. Only in this mode does
`chapter-endpoint-lookahead-files` limit how many extra files Plato can
lay out to count chapter turns. The default is `3`. Continuation files
and the file containing the next chapter's start share this allowance.
If the gap exceeds it, Plato skips the extra work. Set it to `0` to use
existing layouts only. The former name `chapter-page-count-extra-files`
is still accepted.

Full-text search also reuses cached EPUB layouts. You can start searching
while pagination is still running. When you reopen a fully paginated
book, Plato reads the saved counts immediately and rebuilds any missing
layouts as you reach them.

Plato keeps the five most recently used layouts per book, including partial
layouts. When the library cache exceeds 512 MiB or 33% of free space, Plato
removes cached layouts one book at a time, starting with the book you opened
least recently. This leaves your books, bookmarks and reading positions intact.

After replacing fonts, you can clear the layout cache by placing an empty
file named `INVALIDATE_LAYOUT_CACHE` at the top level of the USB drive.
On its next launch, Plato clears the layout caches of all available libraries
and removes the file. Plato rebuilds the layouts as you read.

A centered timer sized to `max(screen width, screen height) / 15` appears before EPUB loading/navigation predicted to take
roughly 150 ms or longer. The prediction uses uncached HTML size; actual time
also depends on styles, images, and typography. The dial has a filled face and overlays the page without an outer background and disappears when the
page is drawn.

Tap and hold the next/previous page icon to go the next/previous chapter.

## Top bar

Tap the title label to bring up the book menu.

# Home & Reader

Tap the top left (NW) and bottom right (SE) corners together to do a full screen refresh.

Tap the bottom left (SW) and top right (NE) corners together to take a screenshot.

## Menus

You can select a menu entry *without closing the menu* by tapping and holding it.

## Top bar

The frontlight can be toggled by holding the frontlight icon.

## Bottom bar

Tap the page indicator to go a specific page.

## Keyboard

The *ALT* and *SHIFT* keys can be locked by tapping them twice.

The *CMB* (combine) key can be used to enter special characters, e.g.: `CMB o e` produces `œ` (cf. [Combination Sequences](#combination-sequences)).

A tap and hold on the delete or motion keys will act on words instead of characters.

Tap and hold the space bar to bring up the keyboard layouts menu.

Keyboard layouts are described through a JSON object with the following keys:

- *name*: displayed in the keyboard layouts menu.
- *outputs*: list of output keys for each modifier combination (*none*, *shift*, *alt*, *shift+alt*).
- *keys*: description of each key on the keyboard. The following special key names (and abbreviations) are recognized: *Shift* (*Sft*), *Return* (*Ret*), *Alternate* (*Alt*), *Combine* (*Cmb*), *MoveFwd* (*MoveF*, *MF*), *MoveBwd* (*MoveB*, *MB*), *DelFwd* (*DelF*, *DF*), *DelBwd* (*DelB*, *DB*), *Space* (*Spc*). *▢* is used to indicate an output key.
- *widths*: width/height ratio for each key. The key gap's ratio is 0.06.

# Applications

Applications can be launched from the *Applications* submenu of the main menu.

You can go back to the previous view by tapping the top-left *back arrow*.

## Dictionary

*Dictionary* can be launched from the *Reader* view by tapping and holding a word or by making a text selection and tapping *Define* in the selection menu.

Dictionaries will be searched recursively in the `dictionaries` directory. The supported format is *dictd*: `.dict.dz` (or `.dict`) and `.index`. The dictionary definitions can be styled by creating a stylesheet at `css/dictionary-user.css`. The definitions that aren't formatted with XML are wrapped inside a *pre* tag. The font size and margin width can be changed in the `[dictionary]` section of `Settings.toml`.

You can select the search target by tapping the label in the bottom bar. You can set the input languages of a dictionary by tapping and holding the target's label. You can then provide a comma-separated list of IETF language tags (e.g.: *en, en-US, en-GB*).

You can toggle the fuzzy search mode by tapping the related entry in the search menu (brought up by tapping the search icon). If it's enabled, the headwords that differ only slightly ([Levenshtein distance](https://en.wikipedia.org/wiki/Levenshtein_distance) ≤ 1) from the current query will be considered matches.

## Calculator

*Calculator* is a thin wrapper around [ivy](https://github.com/robpike/ivy), an APL-like calculator. A keyboard on the bottom accepts input. Pressing return sends the input to `ivy` and the response is displayed on the screen.

To learn more about how to use `ivy`, type `)help`. For an introduction, type `)help intro`. To run the interactive demo, type `)demo`. An important point to keep in mind is that all binary operations are right-associative (like in APL or J), so `3*5+7` is parsed as `3*(5+7)` not `(3*5)+7`.

You can back and forth in history by tapping on the buttons to the left and right of the input field respectively. `ivy`'s output can also be scrolled up or down.

You can adjust the margin and font size by tapping on the buttons in the bottom bar.

Here is an example of `ivy` code showing its conciseness. The code below appears in one of the Plato screenshots. It defines a binary operator `lab` that takes two inputs `a` and `b` and displays an `a` by `b` grid of Unicode characters.

```j
op a lab b = char 9584 + ? a b rho 2
```

You can add custom operators in a file called `lib.ivy` (alongside the `ivy` binary), if it exists, it will be loaded when the application starts.

# Input Fields

Tapping an input field will:
- Focus the input field if it isn't.
- Move the cursor under your finger if it is.

Tap and hold inside an input field to bring up the input history menu.

# Annex

## Combination Sequences

	o e   œ       a `   à       u "   ű       ] ]   ⟧
	O e   Œ       e `   è       o "   ő       + -   ±
	a e   æ       i `   ì       U "   Ű       - :   ÷
	A E   Æ       o `   ò       O "   Ő       < =   ≤
	c ,   ç       u `   ù       z .   ż       > =   ≥
	C ,   Ç       A `   À       Z .   Ż       = /   ≠
	a ;   ą       E `   È       t h   þ       - ,   ¬
	e ;   ę       I `   Ì       T h   Þ       ~ ~   ≈
	A ;   Ą       O `   Ò       a o   å       < <   «
	E ;   Ę       U `   Ù       A o   Å       > >   »
	a ~   ã       a ^   â       l /   ł       1 2   ½
	o ~   õ       e ^   ê       d /   đ       1 3   ⅓
	n ~   ñ       i ^   î       o /   ø       2 3   ⅔
	A ~   Ã       o ^   ô       L /   Ł       1 4   ¼
	O ~   Õ       u ^   û       D /   Đ       3 4   ¾
	N ~   Ñ       w ^   ŵ       O /   Ø       1 5   ⅕
	a '   á       y ^   ŷ       m u   µ       2 5   ⅖
	e '   é       A ^   Â       l -   £       3 5   ⅗
	i '   í       E ^   Ê       p p   ¶       4 5   ⅘
	o '   ó       I ^   Î       s o   §       1 6   ⅙
	u '   ú       O ^   Ô       | -   †       5 6   ⅚
	y '   ý       U ^   Û       | =   ‡       1 8   ⅛
	z '   ź       W ^   Ŵ       s s   ß       3 8   ⅜
	s '   ś       Y ^   Ŷ       S s   ẞ       5 8   ⅝
	c '   ć       a :   ä       o _   º       7 8   ⅞
	n '   ń       e :   ë       a _   ª       # f   ♭
	A '   Á       i :   ï       o o   °       # n   ♮
	E '   É       o :   ö       ! !   ¡       # s   ♯
	I '   Í       u :   ü       ? ?   ¿       % o   ‰
	O '   Ó       y :   ÿ       . -   ·       e =   €
	U '   Ú       A :   Ä       . =   •       o r   ®
	Y '   Ý       E :   Ë       . >   ›       o c   ©
	Z '   Ź       I :   Ï       . <   ‹       o p   ℗
	S '   Ś       O :   Ö       ' 1   ′       t m   ™
	C '   Ć       U :   Ü       ' 2   ″       
	N '   Ń       Y :   Ÿ       [ [   ⟦       

### Font weight

For EPUB and HTML books, tap the stacked WT weight icon and signed value to the right of the font size slider. Choose -3.0 through +3.0 in 0.5 steps; negative lightens, positive boldens, and zero restores the font’s original strokes. Changes are saved per book and preserve text layout. Hold the weight icon to make the current value the global default. Resetting reader settings restores that default. Font weight can also be saved in themes.

The `[reader]` `font-weight` setting supplies the default for books without an override. Its units are pixels at 300 DPI, scaled for the device. Both manual configuration and the UI support -3.0 to +3.0.

Themes is centered in the space left of the location seek bar; Search is on its right. Starting a seek hides both icons and shows the seek offset and return control instead. Reopening the reader bars restores the icons.

Menus use the available space above or below their anchor, with a small screen-edge clearance. Additional columns and a “More” submenu appear only when entries exceed the available height and width.

### Search results list

Book search opens a results list immediately and adds matches as they are found.
Results are grouped by chapter when chapter information is available. Each result
shows a bold page location and a context snippet with the matching text highlighted
inline. The search term appears at the upper left. Libra displays six results per
page, with whitespace between chapter groups.

Use Prev/Next, swipe, or the hardware page buttons to browse the list. Tap a result
to open its book page. The right-aligned **Book »** footer control opens the book
without selecting a different result. Tap the **« nn found...** or **« nn results**
link in the book's results bar to return to the same list page.

Before the first result arrives, the list displays **Searching: <term>**. The
upper-right Stop button stops scanning and preserves the results. After scanning
stops or finishes, it becomes Close; tapping Close exits search mode and returns
to the book. Search results remain interactive while scanning continues.

In book search mode, the top status bar and ordinary page arrows are hidden.
The results bar shows **nn found...** while scanning and **nn results** when
stopped or complete. Page labels use lowercase **page** and omit percentages.
Stop/Close appears immediately at the upper right. The search input bar retains
its original smaller X.
