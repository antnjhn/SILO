# SILO native (Iced) against `74984cf` — second inventory

Scope: `silo-iced` against the Tauri/WebView shell at reference commit
`74984cf`. Every item below is a difference that can be named; items marked
**unverified** were not exercised, so they are open risks, not pass marks.

## Ported so far

- Filter panel (installation, tags, clear) and library text search.
- Scan-results checklist modal.
- Backup-name dialog.
- "Set up games from another PC" dialog, with survey and bring-across.
- On-screen keyboard (`osk.js`): 45 keys, pad wrap, Delete/Space/Done.
- SteamGridDB art browser (`#online-art-overlay`): search, gallery, slots, apply.
- Dock rebuilt on one width: 58px parts, 56×56 star and delete tiles, 22px gap.
- Travelling dock accent (`dockfill.js` spring) instead of a per-button fill.
- Right shoulder walks the top bar (`moveNavFocus(1)`); A opens the item.

## Remaining differences

### Rendering limits of Iced (labelled in code)

1. **No backdrop blur.** Every glass surface (top bar, dialogs, dock) uses the
   reference's dark tint without the 20px blur behind it.
2. **No 24s wallpaper breathe.** `siloBackgroundBreathe` is not in the native
   shell; the wallpaper is static apart from the cross-fade between games.
3. **Dock parts are 100px wide, not the design's 130px.** The reference's real
   cascade is narrower than its base rule: `.action-dock-btn` is 130px wide and
   58px tall, but `#details-actions .action-bar .action-dock-btn` overrides both
   to `width: auto; height: 44px`, and `#details-actions` is
   `grid-template-columns: max-content max-content` with `overflow-x: auto`.
   The bar therefore never shrinks; at 1100px and below the row scrolls and the
   delete tile stays pinned. This port keeps the 58px height, the 56×56 tiles
   and the 22px gap, but draws 100px parts: Iced has no scrolling row inside the
   fixed details column here, so the parts give way instead. A responsive width
   (`part_width(available)`, 130px when it fits, 96px floor) was written and
   reverted: the accent layer's goal no longer matched the tiles' boxes.
   The reference rule itself was then built and reverted too: auto-width 44px
   parts, a horizontally scrolling bar and a pinned delete tile, with the layer's
   goal computed from the same width array the tiles get (tests pass). On screen
   the bar came out about twice the width the maths assumes, which points at the
   window laying out at a smaller logical size than the 1280×720 the layout is
   written for. Until that scale is understood, the parts stay at 100px, which
   was seen to fit with the delete tile inside the window.
4. **No text caret in the on-screen keyboard.** `text_input` owns its caret, so
   keys append and Delete removes the last character; the reference inserts at
   the caret and deletes the selection.
5. **The keyboard opens from a button.** The reference opens it with A while an
   input has focus; a focused Iced input is an id, not an activatable widget. The
   SteamGridDB key, scan folder and backup name carry a Keyboard button.

### Behaviour not ported

6. **Display settings.** The reference has a display page (monitor fit, sorting
   wallpapers by fit) and the art picker previews "how SILO will render this
   wallpaper". Neither exists natively, so the gallery shows size and kind only.
7. **Art gallery depth.** One page of 12 cards; no "Show more", no pagination
   beyond the first page, no sort by monitor fit.
8. **Migration scope.** The native dialog surveys recorded save folders and
   brings saves across from each game's own SILO backup. The Tauri build also
   scans other machines, prefixes and Steam paths.
9. **Right shoulder has no keyboard twin.** Tab still walks the library; no key
   moves the bar focus.
10. **Bar focus ring is our own.** The reference uses `:focus-visible`; the
    native bar draws a 2px white ring at 55% alpha.

## Unverified — how to close them

### A real SteamGridDB search (needs a key, no controller)

1. Get a free personal API key from SteamGridDB (Account → API).
2. Start the shell: `SILO_DATA_DIR="$PWD/.verify/ui-parity/data-named"
   ./target/debug/silo-iced.exe`
3. Settings (gear) → SteamGridDB API key → type the key → leave Settings (the
   key commits on the way out).
4. Library → `+` (Add game) → type a name, e.g. `Hollow Knight` → **Find art
   online…** → **Search**.
5. Check, in this order: the match list is best-first; choosing a match shows a
   page of cards with thumbnails, size and style; the Wallpaper/Logo segments
   reload the grid; **Apply** closes the dialog and fills the form's artwork
   slot; saving the game copies the image into the artwork folder.

Not covered by a key: the pad, so the keyboard button is the only way in.

### The keyboard and the bar focus on a real pad (needs a controller, no key)

1. Connect any XInput/DirectInput pad before starting the shell.
2. Settings → Advanced → SteamGridDB key row → **Keyboard** button (or open the
   keyboard from the scan folder field).
3. Check: left/right move one key, up/down move a row, **A** types the focused
   key, **B** closes the panel, and the typed text lands in the field.
4. Press the right shoulder: the bar reveals, Home takes a ring, each press
   steps and wraps, **A** opens the ringed item, **B** drops the ring.
5. In Details, press the right shoulder and arrow keys: the dock's accent layer
   slides between controls, never into the 22px gap, and never onto the delete
   tile.

### The accent spring, on the record

`dockfill.rs` tests pin the geometry and the settle time, but no capture of the
layer mid-travel exists. To take one: open Details, press Right, and grab the
window about 150ms later. A frame between two parts shows the layer straddling
the 2px gap; that is the travelling accent, not a per-button fill.
