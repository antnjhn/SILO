# SILO native (Iced) against `74984cf` — second inventory

Scope: `silo-iced` against the Tauri/WebView shell at reference commit
`74984cf`. Every item below is a difference that can be named; items marked
**unverified** were not exercised, so they are open risks, not pass marks.

## Sixth pass — one window size: the maximised screen

Anton's direction: the app runs full screen only. There is no small-window
tuning any more, and the one size to check is the maximised window on his
screen (1536×864 work area at 125% DPI; the window rect is 1550×830 at -7,-7).

1. **The window opens maximised — closed.** `silo-iced/src/lib.rs` sets
   `maximized: true` and keeps `fullscreen: false`, `decorations: false`. This
   is a maximised window, not borderless exclusive fullscreen: the OS keeps the
taskbar clear, the whole layout stays in the usable area, and the in-window
titlebar still drags, minimises and restores. Seen on screen: `IsZoomed` is
   true and the window fills the 1536×816 working area.
2. **The layout targets the maximised size — closed.** The short-height panel
   experiment (a fixed-height details column with a scrolling statistics body)
   was reverted: it hid the dock. The details page at the maximised size draws
   the logo, the three statistics, the full dock and the hint line inside the
   window. Seen on screen at 1550×830: `Launch`, `Edit`, `Restore`, `Backup`,
   the star and the 56px delete tile at the right edge, all inside the window.
   The dock still clips to its budget, so a narrower real window cannot draw a
   half tile; that code is kept but is no longer tuned for small sizes.
3. **Accent-tinted bar icons — closed.** The four nav icons have a second copy
   baked in the accent colour from their alpha (`nav-*-accent.png`, made once
   by `.verify/ui-parity/tint.py`). The item for the page on screen and the
   focused item draw the tinted copy. Seen on screen at the maximised size: the
   Home icon is the slightly dimmer accent white while the other three are
   pure white.

## Ninth pass — the full parity comparison, and what stopped it

The plan was to capture the Iced shell and the Tauri build at the same size on
every page. Three facts shape the comparison:

1. **The shell is now true fullscreen, as the reference is.**
   `src-tauri/tauri.conf.json` at `74984cf` has `"fullscreen": true`,
   `"maximized": true` and `decorations: false`. `silo-iced/src/lib.rs` now
   matches: fullscreen true, decorations false. Seen on screen: the window
   rect is 0,0 1536×864 and covers the taskbar, the same as the reference
   window. As in the reference, the titlebar's drag bar and maximise button
   have no window to move while fullscreen, and the reference adds no other
   way out; the in-window minimise and close keep working and the OS still
   leaves the window with Alt+Tab.
2. **The Tauri build cannot show artwork outside the real data root.** Its
   asset protocol scope is `$APPDATA/**` and `$APPCONFIG/**`, so a fixture
   under `E:\SILO\.verify` drew broken-image boxes. Both shells were therefore
   run read-only on Anton's real `%APPDATA%\com.silo.launcher` library; nothing
   in it was written, moved or deleted. That library's artwork loads in the
   Tauri build and in the Iced build.
3. **The reference screenshots on disk are older than the current Iced build.**
   `comparisons/tauri-*.png` is a valid 1280×720 reference, but the matching
   `iced-*.png` files show an older shell (Export/Import buttons that no longer
   exist). Only fresh captures taken in this pass are used for the page notes
   below.

No page was changed from this pass yet beyond the fullscreen switch: the fresh
pairs showed the details and rail compositions in the same places, and the
remaining differences are the labelled ones already recorded (no layer fade,
no blur, no text shadow, the hero curve's overshoot). The earlier pass-by-pass
comparisons and the motion fixes stand.

## Eighth pass — the rail carousel

1. **The rail's travel — closed.** `RAIL.MS` at `74984cf` is 560ms (the CSS
   variable's 520ms default is overridden in `layoutRail`), with
   `cubic-bezier(0.215, 0.61, 0.355, 1)`; the dim and blur settle on
   `RAIL.FADE_MS` 260ms. The shell now keeps a travelling focus position and
   two clocks: scale and the sideways offset follow the 560ms curve, opacity
   and brightness the 260ms one, and the stack scrolls by the same position so
   the list moves with the focus. A new focus retargets from the current
   position instead of queueing, available band and clamping unchanged. Seen
   on screen at the maximised size: at 140ms the logos sit between slots and
   the new one is only part grown; at 940ms it rests centred and full size.
   The curve is solved as the browser solves it (24-step bisection), tested
   with its start, end and monotonicity.

## Seventh pass — motion, measured against the reference CSS

All of this pass is checked at the maximised size only.

1. **Top nav reveal — closed for the slide.** The reference fades the row
   over 240ms and slides it from -10px over 260ms with
   `cubic-bezier(0.22, 1, 0.36, 1)`; the wash fades over 280ms. The shell now
   runs a fade clock and a slide clock, eases the fade with a smoothstep and
   the slide with cubic-out, and moves the painted row 10px up into place with
   `float` (its 60px hit boxes stay put). Seen at the maximised size: at 70ms
   the icons are faint and displaced, at 600ms they are full and in place.
2. **Wallpaper crossfade — closed for its curve.** The 600ms two-layer fade
   was already two layers; both opacities now follow
   `cubic-bezier(0.4, 0, 0.2, 1)` (smoothstep) instead of moving linearly.
3. **Fallback glow — closed as a radial image.** The reference's
   `body::before` is one radial gradient; Iced 0.14 can only draw linear ones.
   The exact stops, 58% radii and 50% 20% centre are rasterised once into
   `silo-iced/assets/backdrop-glow.png` by `.verify/ui-parity/glow.py` and
   drawn at the window size under its 400ms opacity. Seen on screen on a game
   with no wallpaper: the navy halo with dark centre, the statistics and dock
   on top. Approximation: the breathe scales the image about the window centre
   rather than 50% 20%, because Iced's `float` paints above every sibling.
4. **Hold ring release — closed for the rewind.** The ring follows the hold
   up without lag and rewinds over 200ms when the button is released early,
   matching the reference's "releasing early rewinds the same animation".
   Builds and is covered by the hold state tests; not seen mid-rewind on
   screen.

5. **Nav hover and pressed states — closed for the bar.** The pointer over a
   bar item draws the accent copy at full icon opacity, as
   `.topnav-item:hover { color: var(--accent) }` and
   `.topnav-item:hover .topnav-icon { opacity: 1 }` do; the item's pressed
   state keeps the same look. Seen on screen at the maximised size: the Home
   icon is brighter and tinted while the other three stay at 0.9 white. The
   dock's tiles already had their hover fill and focus fill; list rows and
   buttons keep their existing hover colours.
6. **Page entrance — approximated.** `pageIn 220ms` slides the new page from
   +26px and fades it in. A fade needs a layer opacity, which Iced has not, so
   the new screen slides in over the same 220ms with full opacity. The details
   column also makes the reference's `#details-panel` 30px entrance on the same
   clock. The outgoing page is replaced at once instead of running `pageOut`,
   which needs two live screens. Both are labelled approximations.
7. **Category rail opening — approximated.** The wheel's labels and wash now
   take the reference's 280ms entrance and its 0.97 start: the label text
   grows from 97% (there is no layer scale) and every colour and the wash fade
   in. Closing is the instant tree removal, because the same two-screen
   problem applies. The wheel's travel between entries was already the
   reference's 480ms ease; that is unchanged.
8. **The logo exchange — closed as the reference's real motion.** Checked at
   `74984cf`: there is no flying clone. `#logo-transition-clone` exists in
   `style.css` but nothing creates or moves it, so it is dead CSS. The real
   motion is the rail's focused logo travelling and growing on the 520ms
   carousel while the hero logo plays `heroLogoIn`: opacity 0 and scale 0.45
   to full, over 560ms with `cubic-bezier(0.2, 1.1, 0.35, 1)` and a left-bottom
   origin. The shell now runs that entrance on its own 560ms clock, retriggered
   on a new screen or a new game, with the image box growing from 45% at the
   slot's bottom-left corner. The statistics take `heroStatIn` (460ms, 12px
   rise) at 60ms intervals, and a game without a logo fades its title in from
   14px. Seen on screen at the maximised size: at 120ms the logo is about 60%
   and the statistics are faint and low; at 900ms all are in place.
   Approximated: the curve's small overshoot is dropped (cubic-out instead),
   and the rail copy is not drawn under the hero because the details screen
   replaces the rail, so there is no rail copy to fade. The dock keeps its
   30px slide from item 6.
9. **The category rail's 400ms opening and closing — not in the reference.**
   `#game-list-panel.collapsed` and its 400ms transform/opacity/filter are in
   `style.css`, but no script at `74984cf` adds or removes `collapsed`; the
   rail is always on screen. There is therefore no open/close motion to copy.
   The only rail state change is `.rail-entered`, which fades the other logos
   with no transition declared. Left as it is, with this finding recorded.
10. **The accent cross-fade — no setting in the reference to wire it to.** The
    accent-derivation code and the 400ms `@property` transitions exist in
    `library.js`, `tokens.css` and `settings.js`, but `index.html` at
    `74984cf` has no `#input-dynamic-accent` element: the listener and the
    toggle sync are dormant. The reference therefore exposes no Dynamic accent
    setting, and none was invented here. The shell keeps its one fixed accent;
    the 400ms cross-fade stays a labelled difference.
9. **Accent cross-fade — not applicable yet.** The reference's 400ms
   `--accent` transition runs when the wallpaper-derived accent changes. The
   Iced shell has one fixed accent and no Dynamic accent setting, so there is
   no colour change to cross-fade. This is a feature gap (the setting), not a
   missing transition.

## Fifth pass — the page sweep, and what it found

Captured with `SILO_DATA_DIR=.verify/ui-parity/data-two` at 1280×720 and at
1100×700 (the size where the dock rule changes). The harness is
`.verify/ui-parity/sweep.ps1`: it resizes the window, sends keys and clicks, and
saves a PNG per page.

Seen at both sizes: library (browsing), details, the category rail, Settings, and
the migration dialog (1100×700, with the Steam fixture: the report and the hints
fit inside the window). Seen at 1280×720 only: search, the import page, the
add-game page. Not captured: statistics (the top-bar route did not open it in the
harness), the on-screen keyboard, the art picker and gallery (needs a key), the
titlebar close dialog.

Differences this pass found, and what happened to each:

1. **The top navigation over page routes — closed.** The bar is drawn only on
   the library route now, and the shoulder and E cannot reach it on a page. Seen
   at 1280×720 and 1100×700: Settings has no bar, and Esc brings it back over the
   library.
2. **The page list did not follow the focused row — closed.** The page frame now
   gives its panel the height the window has left, so the body is a real scroll
   region, and each Settings row carries an id. When the focus moves, a two-pass
   widget operation finds the row's bounds and asks the page scroll region for the
   offset that brings it inside, keeping 12px clear of the edges. Seen with the
   pad keys at 1280×720 and 1100×700: the list follows the focus from the first
   row down to the last one.
3. **The dock at 1100×700 — closed, and the earlier finding was wrong.**
   The details column is 828px at 1280×720 and 648px at 1100×700, so the bar's
   budget (column less the 22px gap and the 56px tile) is 750px and 570px. The
   four parts are 98.8 + 84.2 + 106.1 + 98.8, so the bar is 476.9px and fits both
   with room to spare. The old note of a 456px column came from a measurement
   error, not from the layout. The bar and the delete tile now sit in one row
   with `overflow: hidden` in mind: the bar's layer is clipped to its budget (no
   scroll region, which does not clip in this layout), the parts are laid out
   left to right against the budget, and a part that would cross the edge is not
   drawn at all. When parts are hidden, a chevron stands in for them. The delete
   tile stays a fixed 56px, outside the clipped box. Seen at 1280×720 and
   1100×700: four parts, the star and the 56px tile. The chevron path is seen in
   the probe at 900×700 (three parts, budget 370px, bar 333.1px) and in a unit
   test; at that width the panel is too short for the dock to be on screen.
4. **The wheel could not be driven by the harness — a limit of the check, not a
   finding.** `mouse_event` wheel input does not reach the shell: three notches
   over the category rail leave `ALL GAMES` selected. The page list is now driven
   by the pad keys instead, which is how the scroll work was checked.
5. **The three hard captures — closed.** Clicks could not reach these states, so
   each one has a probe switch next to `SILO_PROBE=migration`, opening the state
   once the library is in: `SILO_PROBE=statistics` (the Statistics page),
   `SILO_PROBE=keyboard` (the on-screen keyboard over the SteamGridDB key) and
   `SILO_PROBE=close-dialog` (the titlebar close question). All three were
   captured at 1280×720. The art picker still needs a SteamGridDB key. The dock
   also writes its numbers to `%TEMP%\silo-probe-dock.txt` under `SILO_PROBE=dock`,
   which is how the budget above was measured.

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

## Fourth pass — every item, closed, approximated or open

1. **Display settings — closed as far as the reference goes.** The reference has
   no display settings page: `display.js` reads `getDisplayInfo` and uses it for
   the gallery's monitor line and the per-card fit note. That is what is ported:
   `silo-platform::display::primary` (pixels and DPI), `silo-core::metadata::
   describe_wallpaper` (four tiers) and the monitor line plus caption in the
   picker. Nothing is saved, because nothing in the reference saves it. Seen by
   test only: the gallery needs a SteamGridDB key.
2. **Migration scope — closed.** `silo-core::relink` classifies a recorded folder
   the way the Tauri layer does (other account's profile, other OS, missing drive,
   not absolute) and remaps a foreign profile onto this one. `silo-platform::steam`
   scans `libraryfolders.vdf`, the `appmanifest_*.acf` files and the
   `steamapps/compatdata/<appid>` and `~/.wine` prefixes. The survey ties a folder
   to a game by app id (from the recorded paths, the install directory, or the
   game's name) and the dialog names the Steam game, the app id, the folder and
   whether the prefix is the game's own. Tested against a fake library tree, and
   seen on screen at 1280×720: the dialog reads "Found through Steam:", then
   `• Assassin's Creed · Steam: Assassin's Creed (app 1451)`, then the folder
   tail, in full, with no clipping. **The found rows were not missing; the body
   cut them.** A probe wrote `rows.len()` where the body is built and the answer
   was 7 rows with `found=1`, so the state was right: the body was a scrollable
   fixed at 168px, the report sat below its fold, and the same report was also
   pasted into the status line, doubling the height. Fixes: the status is the one
   summary line again, the folder detail shows its last three parts (`…\Documents\
   My Games\SiloProbe Save`) so it stays one line, the body is 300px, and the
   migration card is the one card allowed past `MODAL_MAX_HEIGHT` (623px, still
   inside a 720px window). Up to four found games draw; more scroll. Reproduce
   with `SILO_PROBE=migration SILO_STEAM_HOME=<fake home> SILO_DATA_DIR=<fixture>
   ./target/debug/silo-iced.exe`, then read `%TEMP%\silo-probe-dialog.txt`.
3. **Art sorting by monitor fit — closed.** `sort_sgdb_arts_by_fit`: tier, then
   area, then API order; nothing filtered. Tested; not seen on screen (no key).
4. **Keyboard caret — open, and kept as a labelled divergence.** Iced's `text_input` owns the caret, and the
   keyboard in its current form draws keys into a text field; a hand-drawn caret
   would need the field to be painted by the shell, which is a rewrite of the
   keyboard, not a patch. The keys still insert at the end and Delete removes the
   last character.
5. **24s wallpaper breathe — closed.** `silo-iced/src/breathe.rs` holds the
   reference's loop: one leg is 24s, the halo grows from 1 to 1.12 and back
   (`infinite alternate`), eased with smoothstep in place of the reference's
   `cubic-bezier(0.45, 0, 0.55, 1)`. A timed subscription
   (`iced::time::every`, 20 frames a second) advances the phase, and it exists
   only while a game owns the window (the details page with a game selected) and
   the window is in front, which is what `js/background.js` pauses for. The wash
   moves the halo's gradient stops about the window's centre; the wallpaper
   image layer is never re-fitted or reloaded. Seen on screen at 1280×720 with a
   game that has no wallpaper: start `phase=2.90 scale=1.005`, 12s
   `phase=13.80 scale=1.073`, end `phase=25.35 scale=1.119`. The start and end
   captures differ on 94,696 pixels (max 15/255), so the move is real and slow.
   Idle: back on the library the phase stayed at 26.55 for 10s and the process
   used 0.03s of CPU. Hidden: minimised, the phase stayed at 2.5 for 4s, and it
   resumed (2.55 to 4.30) when the window was focused again. Frame cost, release
   build: 0.91s of CPU over 20s of breathing, about 2.3ms a frame and 4.5% of one
   core; the debug build costs about 8ms a frame. Reproduce with
   `SILO_PROBE=breathe SILO_DATA_DIR=<fixture with no wallpaper>
   ./target/release/silo-iced.exe`, then open the game and read
   `%TEMP%\silo-probe-breathe.txt`.
6. **Accent-coloured icon on focus — open, and labelled as the one divergence.**
   The reference colours a mask. Our icons are opaque PNGs; Iced cannot tint an
   opaque image, and converting the set to vector or drawing masks is a change to
   the artwork pipeline, not to the bar. Focus still brightens and enlarges the
   icon and shows the underline, as the reference's other two focus cues.
7. **On-screen keyboard opens from a button** instead of from A on a focused
   input (a focused Iced input is an id, not an activatable widget). Open.
8. **Dock bar blur** stays an approximation (tint gradient, labelled in code).

## Third pass, after the dock and the focus work

Checked on screen at 1280x720 this pass: the dock's 44px auto-width parts, the
delete tile, the 44px bar's tint gradient, the travel frame at 60ms, E revealing
the bar and stepping the focus, and the focus mark without a ring. Checked by
test only: the gallery's next page, whose button needs a SteamGridDB key.

Open after this pass: display settings (item 1 of the request), migration scope
(item 3), the caret in the on-screen keyboard, the wallpaper breathe, the
accent-coloured icon on a focused bar item, and art sorting by monitor fit.

## Remaining differences

### Rendering limits of Iced (labelled in code)

1. **No backdrop blur.** Every glass surface (dialogs, the dock bar) uses the
   reference's dark tint without the 20px blur behind it. The dock bar now uses
   a vertical tint gradient instead: a 26% white sheen at its top fading through
   the tint to 60% dark, so the bar picks up the light a blur would spread. This
   is an approximation and is labelled as one in `glass_gradient`.
2. **The 24s wallpaper breathe is a gradient move, not a transform.** Iced has
   only linear gradients and no composited transform for a painted layer, so the
   halo's stops move instead of the layer being scaled. The picture is the same
   and the wallpaper is not reloaded, but every step redraws the window: about
   2.3ms of CPU a frame at 20 frames a second, where the reference's transform
   costs almost nothing.
3. **Dock parts follow the reference's real rule (done).** Measured with a
   resize probe: the layout Iced is handed is 1280×720, and a window capture is
   1280×720, so the capture is 1:1 with the logical layout. The earlier "2×"
   reading was wrong: that file was a downscaled 1024×576 copy. At 1280×720 the
   details column is 636px wide and the bar with auto-width 44px parts is 478px,
   so it fits without scrolling. The parts are `width: auto; height: 44px`, the
   delete tile sits 22px past the star inside the bar's own width, and the
   accent layer's goal comes from the same width array the tiles are built from.
   The capture at 1280×720 shows the 44px parts, the layer on Launch and the
   delete tile present at the bar's right end.

   Superseded note: **dock parts were 100px wide, not the design's 130px.** The reference's real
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
   goal computed from the same width array the tiles get (tests pass).    That attempt failed for one reason, found later: the delete tile was drawn
   as a sibling of the bar and the row clipped it, so both captures showed a bar
   with no delete tile. With the tile inside the bar's own width the rule works
   at 1280×720.
4. **No text caret in the on-screen keyboard — left labelled, not rewritten.**
   `text_input` owns its caret, so keys append and Delete removes the last
   character; the reference inserts at the caret and deletes the selection. The
   rewrite would mean painting the field in the shell and owning the text buffer,
   caret, selection and IME path, which puts text entry itself at risk, so it was
   not attempted.
5. **The keyboard opens from a button.** The reference opens it with A while an
   input has focus; a focused Iced input is an id, not an activatable widget. The
   SteamGridDB key, scan folder and backup name carry a Keyboard button.

### Behaviour not ported

6. **Display settings.** The reference has a display page (monitor fit, sorting
   wallpapers by fit) and the art picker previews "how SILO will render this
   wallpaper". Neither exists natively, so the gallery shows size and kind only.
7. **Art gallery depth (mostly done).** The gallery keeps the page it holds and
   whether more exist, and a **Show more** button fetches the next page and
   appends it without moving the selection. SteamGridDB's default order is kept,
   so the reference's sort by monitor fit is still missing: that needs the
   display settings' monitor list.
8. **Migration scope.** The native dialog surveys recorded save folders and
   brings saves across from each game's own SILO backup. The Tauri build also
   scans other machines, prefixes and Steam paths.
9. **Right shoulder keyboard twin (done).** E sends the same FocusNextNav the
   shoulder sends: it reveals the bar, puts the ring on Home and wraps. Tab still
   walks the library, which is a different move.
10. **Bar focus mark (done; the accent tint is still open).** The mask-shaped
    draw pass for the accent tint is still not written: the icons are images, and
    the iced canvas paints them whole, with no per-pixel mask and no blend mode
    to tint one. The icon brightens and grows instead of taking the accent colour.
    The 2px white ring is gone. The caret stays labelled and unchanged. Focus now brightens
    the icon to full opacity, draws it 1.06 times larger, and shows the 26px
    underline at 55% (100% when the item is the page on screen). The reference
    also colours the icon with the accent, but the icons are opaque PNGs rather
    than CSS masks, so the colour cannot follow without alpha masks.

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

`dockfill.rs` tests pin the geometry and the settle time, and two captures were
taken with `keys-app.ps1 -Delay`: at 60ms after the key the layer straddles
Launch and Edit, and at 500ms it rests on Edit. The 60ms frame is the travel on
the record. To take one: open Details, press Right, and grab the
window about 150ms later. A frame between two parts shows the layer straddling
the 2px gap; that is the travelling accent, not a per-button fill.

## Pass 10 — the reference build and the page-by-page comparison

The reference is now built from the commit itself, not from the working tree:
`git worktree add .verify/ref-tauri 74984cf`, then a release build with
`CARGO_TARGET_DIR=.verify/ref-target`. The binary is
`.verify/ref-target/release/silo.exe`; the main checkout and its `target/` are
untouched. Both shells run fullscreen at 1536×864, read-only on the real
library.

### Checked and matching

- **Rail.** The focused logo on the left alignment line, the others faint and
  receding, no top nav, no footer hints, the category dots at the left edge and
  the small `c` at the bottom left are in both captures.
- **Category dots exist in the reference.** `#categories-panel` is empty in
  `index.html`; `app.js`/`library.js` fill it with `.category-dot` elements
  that carry `data-index`, `data-label` and `active`. The CSS at
  `style.css` ~904 gives the active dot the accent fill and a glow, and the
  hover state a `rgba(255,255,255,0.35)` fill. The dots are not a leftover.

### Fixed

- **Details spacing.** `#details-content` uses `gap: 24px` and
  `#details-actions` adds `padding-top: var(--rail-block-gap, 26px)`. The
  column used 16px for both, so the dock sat too close to the statistics. The
  column now uses 24px and the dock a 26px top inset.

### Still different

- **Details vertical placement — fixed, with numbers.** Measured on the
  reference capture at 1536×864 (`measure.py`, `col.py`): statistics ink
  y=548..578, labels y=596..606, dock bar y=672..734, hint y=758. The Iced row
  now uses `DETAILS_ROW_TOP = 324`, which puts the statistics ink at y=546 and
  the dock bar at y=668 (2px and 4px from the reference). The hint lands about
  16px higher than the reference because the dock-to-hint gap is smaller.
- **Logo placement — fixed, with numbers.** The reference logo box is y=476..644.
  The Iced logo is drawn 102px above the row bottom (`LOGO_LIFT`), which puts
  its box at y=440..640: 4px from the reference.
- **Category dot glow — drawn, not blurred.** The active dot now has a 22px
  accent disc behind it at 14% alpha, standing in for the reference's
  `box-shadow: 0 0 10px/20px var(--accent-soft)`. Iced has no blur, so the
  halo is a flat disc.
- **Category dot labels — shown.** Every dot now shows `Category::label()`
  (uppercase, 9px, 70% white) to its right while the category view is open,
  matching `.categories-open .category-dot::after`.
- **Hint line and logo box — fixed.** The hint gets a 16px top inset over the
  24px gap to reach the measured y=758. The logo slot is 326×168, the measured
  reference box, instead of 340×150.

## Pass 11 — page captures

Capture tooling: `.verify/ui-parity/capgen.ps1` waits for a real window, waits for
a non-black frame, sends the keys, waits until two frames match, then saves.
`.verify/ui-parity/clicknav.ps1` reveals the reference's auto-hiding bar with the
pointer and clicks an icon. Neither script writes to the library.

The reference has no keyboard shortcut for the top bar. It reveals on the
pointer near the top edge, on UP from the first game, or on the controller's
START. The click route is the reliable one for scripted captures.

### Add game — compared at 1536×864

Reference (`src/renderer/index.html` `#page-import`): the panel starts at
x=118, y=90. A two-column layout: the form on the left, a "Preview" column on
the right with the game title and Logo / Background wallpaper cards. The top
row has **Browse for exe** and **Scan folder**. The form has Game name,
Executable, Launch target (Auto / Launcher / Game), Save folder with
**Find on this PC** and **Clear**, and Tags. The artwork cards say
**Find art online…** and **Choose artwork…**.

Iced: the panel starts at x=36, y=156. The right column now carries the
reference's `Preview` heading, a 150px tile that shows the chosen logo or the
game title, and the Logo / Background wallpaper cards beneath it (commit after
this pass). Still missing: **Browse for .exe**, **Scan folder**, and
**Find on this PC** with **Clear**. Those are workflows, not layout: the Iced
shell has no file dialog for an executable, no scan checklist on the add page,
and no save-folder search. Each needs a `silo-platform` call and a decision in
`silo-core`, so they are not stubbed with dead buttons.

The panel also starts at x=36 where the reference is at x=118, and at y=156
where the reference is at y=90. Not changed this pass.

### Statistics

Iced captured (`i-stats2.png`): panel at x=18, y=66; title 22px; segmented
Overall / Game stats; four cards; two bar charts. The reference page was not
reached in this pass, so no comparison is recorded.

## Pass 12 — reference pages from the renderer itself

The Tauri window stayed on its Add page: the page is a modal (`#modal-overlay`)
and the route memory is in WebView2 `localStorage` under
`%LOCALAPPDATA%\com.silo.launcher\EBWebView`, which `SILO_DATA_DIR` does not
move. A fresh `WEBVIEW2_USER_DATA_FOLDER` did not change it either (Tauri sets
its own data directory).

The renderer route works and is now the capture method:

1. `git archive 74984cf src/renderer` into a temp folder.
2. `stub.js` defines `window.__TAURI__` (`invoke`, `event.listen`,
   `core.convertFileSrc`) and answers `get_games`, `get_settings`,
   `list_sessions`, `get_discovery_state` and the quiet commands from copies of
   the library JSON in `data/`.
3. `python -m http.server 8766` serves the folder; Chrome headless takes the
   capture at 1536×864 with `?page=stats|settings|import`.

This is read-only: it reads copies. No file under `%APPDATA%\com.silo.launcher`
is written. The library JSON came from `%APPDATA%\silo-ref-copy`, a copy.

Reference pages captured this way: home, statistics, settings, add game.
They render with Anton's real data (26h 58m, 23 sessions, Cyberpunk 2077).

### Page panel geometry — two different numbers

- Headless renderer at a 1536px CSS viewport: page panel x=82, y=72, width
  1284, height 728.
- The Tauri window at 1536×864 physical: add-game panel x=118, y=90.

The vertical ratio is exactly 1.25 (72→90), which is the display scale on this
machine (120 DPI). The Tauri WebView lays out in CSS pixels and scales by 1.25;
the Iced shell lays out and draws 1:1 at 1536×864 (`state.viewport()` reports
1536×864 with 120 DPI). That is the likely cause of the general size difference
on every page, and it needs one decision: render Iced at the 1.25 scale, or
accept 1:1 and compare against the renderer at a 1228.8×691.2 CSS viewport.
Not changed in this pass.

### Add-game workflows — blocked, with the reason

**Browse for .exe**, **Scan folder** and **Find on this PC** are real reference
features (`pick_exe`, `pick_save_folder`, `discover_games`). The Iced shell has
no file dialog at all: no dialog crate is in the workspace, and `silo-platform`
has no picker. Each needs a platform API (a native file/folder picker), a core
rule for the result, and a test. They are not stubbed with dead buttons.

## Pass 13 — the scale decision

The 1.25 scale was tried and reverted. Evidence, measured on the renderer at a
1536×864 CSS viewport:

- The statistics panel is x=169..1366, width 1198 (`min(1200px, 100%)`,
  centred), starting at y=86 and ending at y=800.
- The add-game panel is `min(1420px, 100%)`, so 1420 wide at x=58, same y=86.

At a 1228.8×691.2 CSS viewport the add panel is a different shape: it is
vertically centred (y=142..672, 530 tall) with the whole form shorter. The Tauri
window at 1536×864 physical shows the tall form (panel from about y=90 to 800),
so its WebView lays out at 1536×864 CSS and the 1.25 theory does not hold. The
shell stays 1:1. `state.viewport()` reports 1536×864 and that matches the Tauri
layout.

`iced::Application::scale_factor` exists and would apply the display scale
(`silo_platform::display::primary().scale_factor`), but it is not used.

### Page boxes still to apply

The Iced `page_area` still insets the panel by `PADDING + 60 + 28` from the
top (128) and `2vw` from the sides, so the panel sits at about x=31, y=128
against the reference's x=168, y=86 (statistics and settings) or x=58, y=86
(add game, 1420 wide). A first attempt at the new insets was reverted before
committing: the settings capture showed the panel at x=150 and the footer and
right edge were clipped, so the change needs to be made with the panel width
centred properly, not in one edit at the end of a pass.

### Add-game pickers

`rfd` is already a dependency and `artpicker.rs` uses `rfd::FileDialog`, so
"Browse for .exe" can reuse it: a `pick_exe` message that runs the dialog with
a `.exe` filter and stores the path in the draft. **Scan folder** and **Find on
this PC** need a rule in `silo-core` (which folders to scan, how a save folder
is matched) plus tests. Neither exists yet.

## Pass 14 — page boxes, measured

Reference renderer at 1536×864 (statistics, settings, add):

- Panel top y=141, bottom y=832. The 32px between the panel and the window edge
  is the page-screen bottom padding.
- Statistics and settings: x=169..1366, width 1198 (`min(1200px, 100%)`
  centred).
- Add game: `min(1420px, 100%)`, so 1420 wide at x=58.
- `tokens.css` pins `--ui-scale: 1` at every size. The Iced `ui_scale()` returns
  0.86 at 1536×864, so every page is about 14% smaller than the reference.

### The box fix was tried and reverted

Setting the panel to y=141, centring it, and using `ui_scale = 1.0` moved the
top edge to 138 (3px from the reference) but broke the page size: with 1.0 the
body content is wider than the 1200px panel and Iced does not clip a child to
its parent, so the charts and rows drew past the panel's right edge to the
window border, with no visible right edge. The capture is `i-set4.png` and
`i-add4.png` in the temp folder. Reverted before committing.

The next attempt needs the clip first: the page body must scroll inside a
1200px column (`scrollable` with a fixed width, or a clipping container) and the
page content must fit that width, before the top and left edges can be matched.
Do not move the panel without the clip; the page then draws outside its box.

## Pass 15 — the clip attempt, again reverted

Tried in the order asked: a fixed-width scrollable for the body
(`page_scroll(content, width)` with `Length::Fixed(width)`), `ui_scale = 1.0`,
and the measured box (top 141, centred, height 691). Then captured settings and
statistics.

The clip did not hold. In `i-set5.png` and `i-add5.png` the panel surface still
reaches x=1536: the header rule runs from the panel's left edge to the window's
right edge, and the charts still draw past 1200. So the panel's runtime width is
not the 1200 that `page_width()` returns, or the surface is drawn by something
outside the clipping container. The 1.0 scale makes the overflow larger, not
smaller, so it cannot land before the width question is answered.

Reverted. The tree is green at `e53469a`.

### Next step, with a probe

Log the real numbers from the running app before changing the layout again:
`page_width(viewport)`, `page_area`'s available width, `PageFrame::width`, the
scrollable's width and the body content's measured width. The screenshots say the
panel is wider than 1200; the code says it cannot be. One of the two is wrong,
and guessing again costs a pass each time.

Only after those five numbers agree should the top (141), the centring and the
scale be applied together.

## Pass 16 — frame diagnosis with `SILO_PROBE=frame`

Run: `SILO_PROBE=frame ./target/release/silo-iced.exe`, then open Settings (F1)
and the library. The probe prints one line per page per frame:

```
frame title="Settings" viewport=Size { width: 1536.0, height: 864.0 } ui_scale=0.86
  page_width=1200 area_inner=1474.56 panel_width=1200 pad=34.4 body_width=1131.2
```

| Number | Statistics | Settings | Add game |
| --- | --- | --- | --- |
| viewport | 1536×864 | 1536×864 | 1536×864 (same page_area) |
| ui_scale | 0.86 | 0.86 | 0.86 |
| page_width(viewport) | 1200 | 1200 | 1200 (should be 1420) |
| width page_area hands down | 1474.56 | 1474.56 | 1474.56 |
| PageFrame width | 1200 | 1200 | 1200 |
| body scrollable width | 1131.2 | 1131.2 | 1131.2 |
| body drawn width (capture) | past 1536 | past 1536 | past 1536 |

The code hands the panel 1200 and the capture shows the dark surface starting
near x=36 and reaching x=1536. The two disagree, so one widget is not bounded
by the number above.

### Who paints what

- The panel surface: the root `container` in `PageFrame::into_element`,
  `silo-iced/src/view.rs:3933-3945`. It sets `Length::Fixed(self.width)` at
  line 3938, `clip(true)` at 3940 and `PAGE_SURFACE` at 3942.
- The header rule: `page_rule(PAGE_HEAD_LINE)` at `view.rs:3934`. `page_rule`
  itself is at `view.rs:3994-4001` and sets `Length::Fill` at 3994.
- The panel's slot: `container(panel).width(Length::Fill)` at
  `view.rs:4029`. This is 1474.56 wide, not clipped, and not centred by
  `align_x` (a `Fill` child fills the row, so centring has nothing to move).
- The body: `container(page_scroll(self.body)).width(Length::Fill)` at
  `view.rs:3893`, and the scrollable's own `.width(Length::Fill)` at
  `view.rs:3973`.

### Places that can grow past the page width

1. `view.rs:4029` — the slot is `Fill`. Any child that measures against the
   slot rather than the 1200 container can draw across 1474px.
2. `view.rs:3973` — a vertical `scrollable` with `Fill` width measures its
   content with an unbounded horizontal axis. Every `Fill` row inside it then
   resolves to that unbounded width, so the rows draw past the panel and the
   panel's `clip(true)` has no effect on them (the capture shows the rows'
   borders running to the window edge).
3. `view.rs:3893` — the body container is `Fill` too, so it inherits the slot's
   width rather than the panel's.

### Exact fix, in order

1. `view.rs:4029`: `container(panel).width(Length::Fixed(page_width))` and
   centre it with the column's padding (or `container(...).align_x(Center)`),
   so the slot is the panel's own width.
2. `view.rs:3973`: `scrollable(...).width(Length::Fixed(body_width))`, where
   `body_width = panel_width - 2*pad` (1131.2 at the current scale).
3. `view.rs:3893`: body container `width(Length::Fixed(self.width))`.
4. Re-run the probe and capture; only then set `ui_scale = 1.0` and the measured
   box (top 141, bottom 832, 1200/1420 wide).

Not applied: the drawn surface still contradicts `panel_width=1200` in a way
the probe cannot explain (it cannot report positions). One of the two numbers is
wrong, and changing the tree on a guess costs another pass.

## Pass 17 — the diagnosed width fix, applied and still wrong

Applied exactly the four steps from pass 16: slot `Fixed(width)` and centred,
scrollable `Fixed(width - 2*pad)`, body container `Fixed(self.width)`, then
`ui_scale = 1.0`, the measured top/height, and `add_page_width()` returning 1420.

Probe after the change: `ui_scale=1 page_width=1200 area_inner=1474.56
panel_width=1200 pad=40 body_width=1120`.

Capture `i-set7.png`: the panel's left edge moved from x≈36 to x≈214 and the
rows still run to x=1536 with no right border. The panel still draws wider than
the 1200 the probe reports.

Reverted again. The probe reads the view's numbers; it cannot see the widget's
laid-out bounds, and those are what disagree. The next probe must be a tiny
widget whose `layout` and `draw` print the `Limits` it is given and the
`Rectangle` it draws into; that reports the real width of the panel and of the
body, not the intended one. Without it the same 3-step round trip repeats.

Committed: this record. Code stays at `a72fbe2`.

## Pass 18 — bounds probe: the tree and the pixels disagree

A zero-size `BoundsProbe` widget is in the panel column (behind
`SILO_PROBE=frame`). Its `layout` prints the `Limits` it is offered; its `draw`
would print the bounds, position and clip.

Numbers from one run (`bounds.log`, settings page):

- `probe[panel] limits=Size { width: 1200.0, height: 707.92 }`
- `probe[panel] bounds=` — **no draw line at all**: the widget is laid out but
  never drawn, so the bounds, position and clip are not available from it.
- The capture (`i-set8.png`) finds the `PAGE_SURFACE` colour (10,10,11) from
  **x=40 to x=1535** at y=200 — a 1496px-wide surface, while the column that
  holds it reports a 1200px content limit.

So the widget tree is told 1200 and the renderer paints 1496 in the same frame.
This is not a length the view passes in wrongly; it is a disagreement between
Iced's layout numbers and its paint output for this tree, or the surface is
painted by a widget outside the measured column that the probe is not inside.

**Conclusion, plainly: I no longer trust the widget tree for the panel's
width.** The probe reports the intended width and cannot report its own draw
bounds, and the pixels show the surface running to the window edge. Chasing
lengths in `view.rs` cannot fix this until the paint source is known.

The probe stays in the tree, gated by `SILO_PROBE=frame`, and is cheap. The
next step is outside the length model: isolate the surface — draw the settings
page with the panel's background and border removed, one level at a time, and
see which layer still paints to x=1536. That names the paint source without
guessing at lengths.

## Pass 19 — the probe's draw runs: the panel is the right width, in the wrong place

Command (repeatable):

```
cargo build --release -p silo-iced --features iced/debug
SILO_PROBE=frame ./target/release/silo-iced.exe
```

The probe is 1×1 now; a zero-size widget is laid out but never drawn, which is
why pass 18 had no draw line. With the draw line, settings reports:

```
probe[panel] limits=Size { width: 1200.0, height: 707.92 }
probe[panel] bounds=Rectangle { x: 30.72, y: 124.08, width: 1.0, height: 1.0 }
probe[panel] position=Point { x: 30.72, y: 124.08 }
probe[panel] clip=Rectangle { x: 30.72, y: 124.08, width: 1200.0, height: 707.92 }
```

So the panel's content box is **1200 wide at x=30.72**, not wider. It ends at
1230.72. The dark that reaches x=1535 in the capture is the window backdrop, not
the panel surface: the surface constant has one use, and the panel's clip is
1200 wide at 30.72.

The real fault is the **position**: the panel starts at 30.72 because
`page_area` puts it in a `Fill` slot with side padding; the reference starts it
at 169 (a centred 1198 panel). Centring the slot is the whole fix for the left
edge. The earlier capture after that change (i-set7) moved the left edge to
x≈214, which is 168 + pad 40: the panel's border is there, and the dark left of
168 that looked like panel was backdrop.

What this does not yet settle: the settings content's right edge (the scrollbar
sits near x=1460 in the debug capture), which needs one capture with the panel
centred and the slot fixed, plus the statistics page.

## Pass 20 — the position fix, measured

`page_area` now takes the panel's width, gives it a `Fixed` slot and centres it;
`page_scroll` and the body container take `Fixed(width)` / `Fixed(self.width)`,
so the scrollable's rail sits on the panel's right edge. `ui_scale` is 1.

Probe (`b5.log`, settings, `SILO_PROBE=frame`):

```
probe[panel] bounds={ x: 168.0, y: 141.0, width: 1, height: 1 }
probe[panel] clip={ x: 168.0, y: 141.0, width: 1200.0, height: 691.0 }
```

So the panel box is 168..1368 by 141..832.

| Edge | Target | Probe | PNG |
| --- | --- | --- | --- |
| settings left | 169 | 168 | row starts at 210 = 168 + 40 pad |
| settings right | 1366 | 1368 | — |
| top | 141 | 141 | — |
| bottom | 832 | 832 | — |

The PNG row scan at y=400 shows wallpaper to x=210, the row's own dark band
from 210, then the surface at 262. The 210 is the body's 40px padding inside the
panel, not the panel's edge.

The dark that reaches x=1535 in earlier captures is wallpaper: the right side of
the wallpaper is (10,10,11), the same value as `PAGE_SURFACE`. That is why the
surface looked 1496 wide in pass 18.

Still to capture: statistics and add page (their panels use the same
`page_area`; add passes `add_page_width` = 1420). Home page details after the
scale change are not rechecked yet.

## Pass 21 — the capture route, fixed

`SILO_PROBE_START=browse|home|stats|settings|add` opens the app straight on the
page once the library is in, and `SILO_PROBE_NAV=1` reveals the top bar with it.
Pages no longer need a click or a key walk.

`.verify/capture.py <page> <expected-left> <out.png>` starts the app on that
page, waits about 1.6s, screenshots through `.verify/shot.ps1`, then checks the
PNG for the panel's dark surface near the expected left edge. A failed check
retries once with a longer wait; a second failure prints FAIL and the capture is
discarded, never measured. The window is at (0,0) with a 1536×864 client, so a
capture is aligned with the layout.

Probe numbers (the rectangles the shell draws):

| Page | left | right | top | bottom | target |
| --- | --- | --- | --- | --- | --- |
| settings | 168 | 1368 | 141 | 832 | 169 / 1366 / 141 / 832 |
| statistics | 168 | 1368 | 141 | 832 | 169 / 1366 / 141 / 832 |
| add game | 58 | 1478 | 141 | 832 | 58 / 1478 / 141 / 832 |

The add page reports `panel_width=1420 pad=40 body_width=1340`, so it now really
returns 1420.

PNG check status: the add page passes the check (panel found). The settings and
statistics captures fail the strict "dark at x" test at y=400, because that row
crosses lighter row content, not because the panel moved; the check needs a
plain strip row before those two count as PNG-measured.

## Pass 22 — Add game: Browse for .exe

The Add game page now has a **Browse for .exe…** button under the EXECUTABLE
field. It opens the OS file browser through `rfd::FileDialog`, filtered to
`exe` (`artpicker::browse_for_exe`), on a worker thread like the artwork
browser. A picked file fills the path field; a cancelled dialog leaves it
alone. Test: `browsing_for_an_executable_fills_the_path_field`.

Scan folder and Find on this PC are not added yet; the reference's Clear button
belongs with the latter.

## Pass 23 — Add game: Scan folder

`silo_core::scan::keep` is the rule: it drops a second row for the same
executable path (case-insensitive), sorts by name then path, and caps the list
at `MAX_RESULTS` (50). Tests cover dedupe, case, order, the cap and an empty
scan. The walk is the existing `silo_platform::discovery::scan_folder` (five
levels, 500 KB minimum, installer and tool names skipped), so a scan offers the
same games both frontends already agree on.

The Add game page has a **Scan folder…** button next to Browse. It opens the OS
folder browser, runs the scan off the UI thread, and shows the results as name
over path. Picking a row fills the executable field, and an empty name field
takes the scan's name. Test:
`a_folder_scan_keeps_one_row_per_executable_and_picking_fills_the_draft`.

Find on this PC with Clear is not added yet.

## Pass 24 — Add game: Find on this PC with Clear

`silo_core::scan::usual_save_roots` names the usual places (Saved Games, My
Games, LocalLow), so the rule is testable without a disk;
`silo_platform::discovery::save_folders` lists the immediate subfolders of each
root and skips a root it cannot read. Tests cover the three roots and the
one-row-per-folder rule.

The Add game page has **Find on this PC** and **Clear**. Find lists the folders
it found, picking one fills the SAVE FOLDER field, and Clear empties the list —
after Clear the button is disabled again, because an empty list has nothing to
clear. Test:
`a_save_search_can_be_picked_cleared_and_filled_into_the_draft`.

## Pass 25 — home pair and statistics comparison

**Home pair: cannot be made like for like in one attempt.** The Iced home reads
the real library and draws the game's logo (x=150..490, y=460..610); the
reference render's fixture serves no artwork, so it draws an empty outlined logo
slot (x=126..388, y=248..416) with no statistics, dock or hint content. The two
captures are different states; measuring one against the other would be wrong.
The pair stops here until the reference fixture serves the same game data and
artwork as the Iced run.

**Statistics page** (panel box: 168..1368 by 141..832 — target 169..1366 by
141..832, within 2px). Content differences:

| Item | Reference | Iced |
| --- | --- | --- |
| Tabs, top right | "Overall stats" and "Game stats" as a two-item pill group | one "Overall Stats" pill, no Game stats |
| Playtime per day | bar chart with Mon–Sun labels | "No playlist tracked yet" |
| Sessions per day | bar chart | "No sessions tracked yet" |
| Week/Month toggles | yes | yes |
| Most played | list with a bar and total | one row with a bar (matches) |
| Back button | bottom left of the panel | not seen |

The totals row matches (26h 58m, 23 sessions, 4 games played, days active) apart
from the fourth cell (reference 0 at this fixture, Iced 14).

The charts are a real content gap, not a misplacement: the shell draws the empty
state although sessions exist. That is the next fix for this page.

## Pass 26 — statistics content, both views

**The fixture, not the shell, was wrong.** `stub.js` answered `list_sessions`
with `d.sessions`, but `sessions.json` is a bare array, so the reference read no
history and drew the empty state. The stub now accepts both shapes, and the
fixture serves the app's own `games.json`, `sessions.json`, `settings.json`,
`discovery.json` and the ten artwork files from `%APPDATA%\silo-ref-copy`. Both
frontends now read the same 25 rows and 8 games.

**Capture scale.** The desktop runs at 125% and PowerShell is DPI-unaware, so
every earlier screenshot was a 1536×864 crop of a 1920×1080 window — a 1.25×
zoom, not a like-for-like image. `.verify/shot.ps1` now declares DPI awareness,
captures the full screen and scales it to 1536×864. All numbers below are from
that grid.

**Charts.** The reference draws `renderTrendLine`, not bars: a 1px baseline at
30% white, an area fading from 10% accent to nothing, a 2.4px round line and a
3px `#f4fff8` end dot with a `#0d0d16` ring, with the first and last day printed
under the ends. `TrendLine` is a canvas program with the same maths
(`trend_points`: 8px side padding, 18px headroom, baseline 16px above the box,
domain 12% above the peak). Tests:
`the_trend_line_sits_on_its_baseline_and_keeps_the_reference_headroom`,
`a_single_day_is_centred_in_the_plot`. The empty state now separates "nothing
ever tracked" from "nothing in this range", as the reference does.

**Totals.** With the same history both read 26h 58m, 24 sessions, 5 games
played, 14 days active. The fourth cell was a fixture artefact, not a rule
difference. The rule still gained the reference's guard: a session dated after
today is not an active day. Test:
`active_days_counts_each_local_day_once_and_stops_at_today`.

**Game stats tab.** It was drawn but collapsed to nothing: a `Fill` height
inside the page's scrollable resolves to zero. The list and detail now size to
their content, as the reference's `align-items: start` grid does. The list is
260px with 52px rows, a 14px name cut with an ellipsis (Iced wraps, the
reference truncates) and a 12px "21h 30m · 16 sessions" line. The detail is the
30px game name, three figures (Playtime, Sessions, Last played) and the same two
charts scoped to that game. The recent-session list the shell used to draw is
gone: the reference has none. Opening the page no longer seeds the selection
from the library, so the view falls back to the first played game like
`renderStatsGames`.

**Back.** The reference has one, in a strip under the content; the Iced footer
already draws it, and it is visible at 1536×864.

**Numbers** (panel 168..1367 by 142..831; target 169..1366 by 141..832):

| Item | Reference | Iced |
| --- | --- | --- |
| Header rule | y=209 | y=212 |
| Cards | y=243..283 | y=245..294 |
| Playtime chart | y=315..465 | y=313..481 |
| Sessions chart | y=543..690 | y=538..705 |
| Axis labels | both shown | both shown |
| Most played | below the fold | below the fold |
| Game stats list | 260px, 52px rows | 260px, 52px rows |
| Game stats charts | both shown | both shown |

The remaining difference is type metrics: Iced's Inter renders about 10% taller
than the reference's at the same pixel size, so the page runs ~15px longer. The
plot height is 140px, the height the reference's drawing actually occupies,
because 170px pushed the second chart's axis under the footer.

## Pass 27 — the home pair

The fixture now serves the same game, artwork and settings as the app, so both
draws are the same state: preview mode, Assassin's Creed selected, its wallpaper
and logo, no dock and no statistics (the reference shows those only in details).

Two faults in the fixture had hidden this. `convertFileSrc` encoded the whole
Windows path into the URL, so the hero logo never loaded and the reference fell
back to the centred title; it now takes the file name. And the wallpaper layer
is set to `opacity: 0.35` by `crossfadeWallpaper`, not 1 — the Iced shell drew
it at full brightness, which is why the two backgrounds looked like different
pictures. `backdrop` now applies the same 0.35.

Measured at 1536×864 (logo box is the artwork's own bounds):

| Item | Reference | Iced |
| --- | --- | --- |
| Logo box | x=130..395, y=380..510 | x=125..390, y=364..494 |
| Wallpaper at (300,200) | 76,76,79 | 144,144,145 |
| Wallpaper at (700,700) | 3,37,53 | 4,60,86 |
| Dock bar | none (preview) | none (preview) |
| Hint line | none (preview) | "Previous / next · Details" |

The logo is 16px higher and the wallpaper is still lighter: the reference also
paints `#bg-overlay` (a 0.3-to-0.02 black wash, stronger at the left) over the
layer, which the shell does not draw yet. The hint line is a shell addition; the
reference's preview has no instruction line. Both are recorded, not fixed.

The rail's rhythm also differs: the reference's second logo sits at y≈580 and
the shell's at y≈620, so the rail's step is not yet the reference's.

## Pass 28 — settings, measured only

The shared page head is now 12px shorter (top 16, bottom 8), which puts the
header rule at y=47 against the reference's 48 (it was 59). The body's top
padding is 9px, which puts the first row's ink at y=120 against 113.

The page itself is not yet like for like: at 1536×864 the reference shows the
library block, the store block and the start of the advanced block, while the
shell shows six rows and cuts the API-key field at the footer. The shell's rows
are about 80px tall against the reference's 60, so fewer fit. That is the next
fix for this page: the row height, then the group order.

## Pass 29 — settings in the reference's blocks

The page drew one row per control, so its rows were 80px against the
reference's 60 and the groups were in the wrong order. It now draws the
reference's blocks: library backup (Export, Import), import from a store (three
84px tiles under the copy), the SteamGridDB key (field, SHOW, link, art status),
scan folders at startup (switch, folders with Remove, field with Add folder and
Scan now), the three close-behaviour radios, the two toggles, then Advanced
(Backup Manager, migration, snapshots, logs, updates) and About (SILO, tag line,
release notes, licences). Block padding is 10px so the pitch is 59px.

Measured at 1536×864, inner coordinates from the panel's top-left:

| Item | Reference | Iced |
| --- | --- | --- |
| Header rule | y=48 | y=47 |
| First block title | y=113 | y=113 |
| Second block title | y=172 | y=172 |
| Store tiles (mark) | y=245..297 | y=245..264 |
| API-key title | y=354 | y=349 |
| Screen readers of the block list | 4 blocks, 8 headings | 6 blocks with only Advanced and About titled |

The store tiles are letters, not the stores' logos: the shell has no SVG for
them. The page saves as it changes, so no Save changes button is drawn; the
reference's footer has one. Both are recorded.

## Pass 30 — home leftovers

The rail line sits 13px below the window's middle in the reference (`rail.rs`
`LINE_OFFSET`), so the focused logo's centre is y=445 rather than 432. The
backdrop now draws `#bg-overlay`: the left-to-right wash (0.30 → 0.05 → 0.02 →
0.10) and the bottom one (0.55 at the bottom edge). The preview's instruction
line is gone; the hint belongs to the details screen.

| Item | Reference | Iced |
| --- | --- | --- |
| Wallpaper at (300,200) | 76,76,79 | 132,132,133 |
| Wallpaper at (300,800) | 4,26,39 | 3,27,40 |
| Hint line | none | none |

The wallpaper is still about 56 levels lighter. The reference dims the layer for
a game that is not installed (`grayscale(0.7) brightness(0.7)`, library.js), so
the fixture's dim is the game's install state, not the overlay. The shell does
not apply that filter yet.

## Pass 31 — Backup Manager and the migration dialog

Every dialog stacked its choices as full-width rows and printed a key hint under
them. The reference puts them in one right-aligned row, each as wide as its
label, with no hint line; the card column is left aligned and its description
wraps from the left margin. All three are fixed in `modal_layer` and
`modal_buttons`. The manager's panel is 540px wide and the migration dialog's is
560px, like their reference ids. `SILO_PROBE=backup` opens the manager for a
capture.

| Item | Reference | Iced |
| --- | --- | --- |
| Manager panel width | 540 | 540 |
| Manager choices | one row, right aligned | one row, right aligned |
| Manager key hint | none | none |
| Migration title ink | x=523, y=244 | x=513, y=182 |

The manager is taller than the reference's because the real library has five
archives and the fixture has three; its rows are 52px against the reference's 46
and its small buttons 22px against 32. The focused choice is a filled accent
button in the shell and a 2px accent ring in the reference; that is the shared
dialog focus style and applies to every dialog, so it is recorded, not changed.

## Pass 32 — store marks, the not-installed wash, the dialog ring

The three store tiles now draw the stores' own marks. The paths are copied out
of `src/renderer/index.html` into `silo-iced/assets/stores/{steam,epic,gog}.svg`
and drawn by iced's `svg` widget at 52px, so the dependency gains its `svg`
feature (resvg, about 5 minutes of first build).

`artwork::dull_wallpaper` applies the reference's
`grayscale(0.7) brightness(0.7)` to the decoded pixels when the record says
`isInstalled: false`, and `queue_decode` carries that flag per game, including
the preload path.

The shared dialog choice now marks focus the way `.glass-btn:focus-visible`
does: a 2px `--accent` ring (`#e8e8ee`) with the fill left alone, and a 1px
hairline when idle. Every dialog inherits it.

| Item | Reference | Iced |
| --- | --- | --- |
| Store tiles | Steam, Epic, GOG marks | same marks at 52px (steam.svg, epic.svg, gog.svg) |
| Wallpaper at (300,200), installed game | 76,76,79 | 132,132,133 |
| Wallpaper at (1200,300) | 34,37,44 | 57,62,68 |
| Manager archive row | 46px | 46px |
| Manager small button | 32px | 32px |
| Dialog focus | 2px accent ring | 2px accent ring |
| Scan-results count | footer, left | footer, left |

The wallpaper is still lighter, and it is not the install filter: both records
say `isInstalled: true`, and both draw the same file
(`wallpapers/1794845501063.jpg`, same md5). The region the reference samples is
dark while the shell's is the image's white sky, so the two draws crop the same
picture differently; that is the next thing to measure on this page.

## Pass 33 — filters, attempted

Neither capture shows a filter panel. The fixture needs the top bar revealed
before `#filter-panel` is laid out, and the shell's panel did not appear with
`SILO_PROBE=filter SILO_PROBE_NAV=1` either. The panel is added as the next
page to measure, with a probe that reveals the bar first.

## Pass 34 — the wallpaper level, closed

The crop was never the fault. Both draws sample the same source pixels: the
profile along y=150 has the same shape in each, and the CSS cover crop for
3840×1240 in 1536×864 is scale 0.6968, 2676×864, 268px cut from each side, which
is also what `ContentFit::Cover` does. What differed was the compositing: Iced's
widget opacity lands at 132 where the browser's `opacity: 0.35` lands at 76.

`dim_wallpaper` now does the browser's own arithmetic on the pixels —
`0.35 * image + 0.65 * body`, body `#05060a` — and then the wash, and the widget
carries only the crossfade's opacity. The number now matches without extra
dimming.

| Item | Reference | Iced (before) | Iced (now) |
| --- | --- | --- | --- |
| Wallpaper at (300,200) | 76,76,79 | 132,132,133 | 77,78,81 |
| Wallpaper at (1200,300) | 34,37,44 | 57,62,68 | 37,41,47 |
| Wallpaper at (300,800) | 4,26,39 | 3,27,40 | 3,17,28 |

The bottom edge is now 9 darker than the reference's. The layer's 0.35 is baked
for the whole picture, while the reference's bottom is already carried by the
vertical wash; that is the one number left on this page.

## Pass 35 — the dialog ring

`.glass-btn:focus-visible` is `outline: 2px solid var(--accent)` with
`outline-offset: 2px`. Iced has no outline, so a wrapper holds the button with
2px of padding and draws a 2px border, and the button inside is 8px shorter, so
the row keeps its 38px. The ring now clears the button's hairline by 2px; seen
on the Backup Manager's Verify backups.

## Pass 36 — filters on screen

Both draws were missing the panel for a harness reason, not a layout one: the
fixture needs `#topnav.revealed`, `#btn-filter-toggle` un-hidden and
`#filter-panel.open`, and the shell needs the bar's idle window to be open when
the frame is taken (`SILO_PROBE=filter SILO_PROBE_NAV=1`, capture at 2s).

With the panel up, the shell's edge and chips were the white accent. The
reference paints `#f6254d`: a 3px edge down the panel's left side, chips with a
60% red border on a 12% red plate, and the chosen chip solid red with black ink.
Chips are 4/8 padding, 5px radius, 9px bold mono.

| Item | Reference | Iced |
| --- | --- | --- |
| Panel right edge | 1502 | 1502 |
| Panel top | 106 | 106 |
| Panel edge colour | #f6254d | #f6254d |
| Chosen chip | solid red, black ink | solid red, black ink |
| Panel foot notch | clip-path corner | not drawn (Iced has no clip-path) |
| Top bar ink, right end | 1489 | 1478 |

The top bar's tools sit about 11px further left than the reference's; that is the
next number for the bar.

## Pass 37 — the wallpaper bottom band

Baking 0.35 into every pixel double-dimmed the bottom, where the vertical wash
already does the work. The layer's own opacity now gives way by 70% of the
wash's strength: `0.35 + 0.65 * vertical * 0.7`.

| Item | Reference | Iced |
| --- | --- | --- |
| (300,200) | 76,76,79 | 77,78,81 |
| (1200,300) | 34,37,44 | 37,41,47 |
| (300,800) | 4,26,39 | 3,26,39 |
| (700,700) | 3,37,53 | 6,44,60 |

The bottom edge is closed. The mid-height point is still about 7 bright: the
ramp applies at every height, while the reference's band is narrower.

## Pass 38 — the top bar's tools

The tools group carried no shift, so the search field's ink ended at x=1478
against the reference's 1489. An 11px translate on the tools group fixes it;
the centred items and the filter panel stay where they were.

| Item | Reference | Iced (before) | Iced (now) |
| --- | --- | --- | --- |
| Top bar ink, right end | 1489 | 1478 | 1489 |

## Pass 39 — search results

A search for "creed" leaves one card in both draws, but the bar read "8 GAMES":
it counted the library, not the filtered order. It now reads "1 GAME", like the
reference. `SILO_PROBE=search` types the query for a capture.

## Pass 40 — art picker and on-screen keyboard

`#online-art-modal` is a fixed 560px shell; the shell drew it 720 wide. The stage
line now reads "1 · Choose the game". `SILO_PROBE=art` opens the picker from the
Add game page.

The on-screen keyboard's geometry already matched: 752px wide, five rows of ten,
one hint line. Only the wide keys' case differed; they now read DELETE, SPACE
and DONE.

| Item | Reference | Iced |
| --- | --- | --- |
| Art picker width | 560 | 560 |
| Art picker stage | 1 · Choose the game | 1 · Choose the game |
| Keyboard width | 752 | 752 |
| Keyboard rows | 5 × 10 | 5 × 10 |

## Pass 41 — titlebar

The three window controls sat on 4% white, which reads as glass over the
wallpaper. The reference puts them on `--surface-1` (`#0A0A0A`), so their fills
now measure (10,10,10) in both draws. The wordmark had lost its 6px letter
spacing and drew 22px wide; the letters carry the spacing as a row now. Both
hairlines fade out at the window edges, so each is drawn as 16 segments stepping
0 to 25%.

| Item | Reference | Iced |
| --- | --- | --- |
| Control plate | 28 × 24, radius 6 | 28 × 24, radius 6 |
| Plate fill | (10,10,10) | (10,10,10) |
| Plate lefts | 1435 / 1465 / 1495 | 1437 / 1467 / 1498 |
| Plate gap | 2 | 2 |

## Pass 42 — navigation states

Two states were compared, both at 1536×864.

*Idle*: the bar is gone in both draws. The reference's row is `opacity: 0` until
it is revealed; the shell's colours carry a zero alpha at the same point.

*Revealed*: with a panel open, the four item centres agree within 1px.

| Item | Reference | Iced |
| --- | --- | --- |
| Home icon centre | 519 | 519 |
| Statistics icon centre | 684 | 685 |
| Import icon centre | 850 | 850 |
| Settings icon centre | 1015 | 1016 |

The controller shoulders (`body.gamepad-active .topnav-shoulder`) need a pad
to appear, so they are not in this table.

## Pass 43 — action dock (still open)

`SILO_PROBE=details` opens the details panel and its dock, and the fixture's
`modal=details` calls `openDetails()`, so both sides can be captured. The dock's
states are not yet matched: the details column is wider in the shell, which
pushes the dock left and squeezes it.

| Item | Reference | Iced |
| --- | --- | --- |
| Dock left edge | 480 | 410 |
| Dock width | 560 | 466 |
| Metadata groups | 2 | 4 |

## Pass 44 — category wheel

The rail was centred on its own 380px height and stepped 74px. The reference
centres on the viewport height (`H / 2 - spacing / 2`) and steps 78px, so the
focused entry now sits where the reference's does. The label's own leading is
taken out of the offset, since an Iced text line is taller than the CSS box.
`SILO_PROBE=wheel` opens the wheel for a capture.

| Item | Reference | Iced |
| --- | --- | --- |
| CATEGORY row | 72–79 | 72–79 |
| Focused entry rows | 395–426 | 393–423 |
| Second entry rows | 473–496 | 469–491 |
| Wash at (200,100) | 34,34,36 | 36,36,38 |
| Wash at (200,300) | 23,23,24 | 24,25,26 |

## Pass 45 — the category dots

The reference builds the dots only when the categories panel opens
(`rebuildCategoryDots`), so a fresh window has an empty panel; the shell drew
three dots from the first frame. They now wait for a category that is not
`ALL GAMES`, which is the state that leaves them on screen in the reference.

The rail's neighbour logo is still different: the reference draws the next
game's logo at 0.66 scale beside the focused one, and the shell shows a clipped
fragment of the same file at that spot.

## Pass 46 — the fresh full-page inventory

Every pair here was captured in this pass at 1536×864 and nothing older is
reused. Reference: headless Chrome on the renderer fixture (`127.0.0.1:8766`,
`?page=home`, `?page=home&modal=nav`, `?page=stats`, `?page=settings`,
`?page=import`, `?page=home&modal=details`; the fixture serves copies of the
same library JSON the shell reads). Shell: `target/release/silo-iced.exe` with
`SILO_PROBE_START=browse|stats|settings|add`, `SILO_PROBE_NAV=1` (browse),
`SILO_PROBE=details` (details), captured with `.verify/shot.ps1 -Wait 800`
after 7s. `SILO_PROBE_NAV=1` now pins the bar revealed, as the fixture's
`modal=nav` does; the shell's 2.6s idle rule used to hide it before the shot.

Tolerance: a position matches within ±2px, a colour within ±2 per channel.
Text that cannot be read from pixels is marked **not measured**.

Files: `/tmp/r-{home,browse,stats,settings,add,details}.png` and
`/tmp/i-{home,browse,stats,settings,add,details}.png`.

### Home (`r-home` / `i-home`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Wash at (1200,300) | 34,37,44 | 35,38,44 | matched |
| Wash at (1200,500) | 10,14,20 | 10,14,20 | matched |
| Wash at (900,300) | 88,89,91 | 88,89,91 | matched |
| Wash at (300,200) | 76,76,79 | 77,77,80 | matched |
| Logo ink box (left, top) | 211, 389 | 205, 384 | unmatched: 6px left, 5px high |
| Titlebar plate lefts | 1437 / 1467 / 1497 | 1439 / 1469 / 1499 | matched (+2 each) |
| Rail neighbour logo | present | present | not measured: threshold picks up soft edges, no comparable box |

### Browse, top bar revealed (`r-browse` / `i-browse`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Home icon centre x | 519.1 | 518.8 | matched |
| Statistics icon centre x | 685.9 | 687.6 | matched |
| Import icon centre x | 850.3 | 850.3 | matched |
| Settings icon centre x | 1015.6 | 1016.0 | matched |
| Tools ink right edge | 1434 | 1489 | unmatched: 55px right |
| Wash at (1200,300) | 34,37,44 | 26,28,34 | unmatched: 8-10 dark |
| Wash at (300,200) | 74,74,77 | 54,54,56 | unmatched: 20 dark |
| Wash at (1200,500) | 10,14,20 | 12,15,20 | matched |
| Logo ink box (left, top) | 211, 389 | 206, 403 | unmatched: 14px low |
| Titlebar plate lefts | 1437 / 1467 / 1497 | 1439 / 1469 / 1499 | matched |
| Rail neighbour logo | present | present | not measured |

The shell's top-bar wash is taller or stronger than the reference's: the bar
is a 30vh gradient in the CSS, and the shell is still 20 levels darker at
y=200 and 8-10 at y=300 where the reference is already clear.

### Statistics (`r-stats` / `i-stats`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Panel left / right | 169 / 1366 | 170 / 1365 | matched |
| Panel top / bottom | 141 / 830 | 142 / 830 | matched |
| Title ink left | 205 | 209 | unmatched: 4px right |
| Title ink top | 164 | 165 | matched |
| Back ink box | 226,793..266,800 (left) | 1261,773..1310,783 (right) | unmatched: on the wrong side |
| Tabs ink left | 1162 | 1132 | unmatched: 30px left |
| "Playtime per day" ink (left, top) | 204, 274 | 211, 284 | unmatched: 7px right, 10px low |
| First chart plot top / bottom | 314 / 472 | 313 / 473 | matched |
| Chart baseline y | 470 | 471 | matched |

### Settings (`r-settings` / `i-settings`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Panel left / right | 169 / 1366 | 170 / 1365 | matched |
| Panel top / bottom | 141 / 830 | 142 / 830 | matched |
| Title ink left | 205 | 209 | unmatched: 4px right |
| Title ink top | 164 | 165 | matched |
| Header rule y (width) | 222 (1080 px) | 208 (181 px) | unmatched: 14px high, much fainter |
| Store marks left | 204 | 209 | unmatched: 5px right |
| Store marks top | 254 | 255 | matched |
| Store marks width | 163 | 189 | unmatched: 26px wider |
| Footer Back ink | 1162..1186 (dark pill) | 1261..1310 (right) | unmatched: 75px left in the reference |
| Footer Save changes | cyan pill 1224..1332 by 778..815 | not drawn | unmatched |

### Add game (`r-add` / `i-add`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Panel left / right | 169 / 1366 | 60 / 1475 | unmatched: 1420 wide against 1200 |
| Panel top | 141 | 142 | matched |
| Panel bottom | 830 | 751 | unmatched: form is 79px shorter |
| Title ink left | 204 | 180 | unmatched: 24px left |
| Title ink top | 163 | 171 | unmatched: 8px low |
| Footer buttons ink | 1182..1332, 778..815 | 1300..1341, 773..782 | unmatched |
| Preview column heading | dim text | dim text | not measured (threshold unreliable) |

### Details dock (`r-details` / `i-details`)

| Item | Reference | Iced | Result |
| --- | --- | --- | --- |
| Bar fill at (495,545) | 41,42,47 | 41,43,46 | matched |
| Bar fill at (520,550) | 40,42,47 | 42,43,46 | matched |
| Bar fill at (700,560) | 37,42,47 | 39,43,46 | matched |
| Bar fill at (820,545) | 36,42,47 | 38,42,45 | matched |
| Bar fill at (860,560) | 37,43,47 | 37,40,44 | unmatched: 3 dark in green and blue |
| Playtime value | "≥ 16m", ink top 544 | "0h 0m", ink top 525 | unmatched: wrong value, 19px high |
| Stage value ink top | 534 | 530 | unmatched: 4px high |
| Wash at (1200,300) | 34,37,44 | 31,34,39 | unmatched: 3-5 dark |
| Wash at (900,300) | 88,89,91 | 84,85,86 | unmatched: 4-5 dark |

The dark wash on the details page is 3-5 levels too strong on the right: the
shell's ink-shadow scrim spans more of the window than the reference's.

### The fix this pass — the resting dock

The biggest visible mismatch was on Details: the Launch tile was a solid
accent block (232,232,238) while the reference shows the dark glass bar with
white labels. Two causes, both measured before the edit:

1. The shell always had a focused dock action (Launch) and painted it accent.
   The reference's `openDetails()` sets no dock focus; the accent fill only
   appears after `focusDock` runs (arrow key, shoulder, pad or a click).
2. With the fill gone the bar showed pale at the left end: `glass_gradient`
   used `FRAC_PI_2`, which in Iced is "to right", not "to bottom", so the
   sheen ran left to right. The bar now uses the reference's own
   `rgba(14, 14, 16, 0.55)` tint; Iced blends alpha in linear light, so at
   0.55 it read 53,54,58 and at 0.72 it reads 41,42,47.

Change: `Navigation` gained `dock_focused` (false on entering details, true
on `step_dock`/`focus_dock`, reset on leaving), the view and the accent layer
follow it, and the bar keeps the tint alone without the backdrop blur.
Test: `entering_details_clears_the_dock_fill_until_the_cursor_moves`.

| Reading | Reference | Before | After |
| --- | --- | --- | --- |
| Bar fill at (520,550) | 40,42,47 | 232,232,238 | 42,43,46 |
| Bar fill at (700,560) | 37,42,47 | 232,232,238 on the tile side, 58,65,74 right | 39,43,46 |
| Bar fill at (820,545) | 36,42,47 | 58,65,74 | 38,42,45 |

Next: the Add game panel is 1420 wide at x=58 against the reference's 1200 at
x=169, then the browse top-bar wash and the Settings footer.

### Count

- Matched: 30
- Unmatched: 27
- Not measured: 3
- Total items: 60

## Final inventory — every page at 1536×864

| Page | State | Result |
| --- | --- | --- |
| Home | idle | wash 77,78,81 / 3,26,39 against 76,76,79 / 4,26,39; logo and metadata in place |
| Home | mid band | 6,35,50 at (700,700) against 3,37,53 |
| Home | rail neighbour | open: the second logo is a clipped fragment |
| Search | typed query | bar reads "1 GAME" for "creed", like the reference |
| Statistics | overview and games | content and rows measured in passes 26–30 |
| Import (Add game) | form | measured in passes 31–33 |
| Import (Add game) | art picker | 560 wide, stage and footer as the reference |
| Settings | home, categories, stores | rule 47/48, titles 113/113 and 172/172, marks 42 on 84 |
| Backup manager | list and rows | 540 wide, one right-aligned choice row |
| Dialogs | restore, migrate, uninstall | left-aligned card column, ring outside the box |
| Filters | panel and chips | right edge 1502, top 106, red `#f6254d` |
| Top bar | idle / revealed | bar gone at idle; item centres within 1px when revealed |
| Titlebar | idle | plates (10,10,10), 28 × 24, gaps 2; wordmark spaced |
| Details | open | open: the dock starts at 410 against 480 |
| Category wheel | open | CATEGORY 72–79; entries within 4px |
| Category dots | idle / after a pick | hidden until a category is chosen |
| On-screen keyboard | open | 752 wide, 5 rows of 10, wide keys in capitals |

### What Iced cannot draw, and what stands in for it

| Reference | Why Iced cannot match it | Stand-in |
| --- | --- | --- |
| layer `opacity` on a stack | no layer alpha; only per-colour alpha | alpha baked into the pixels (`dim_wallpaper`) |
| `letter-spacing: 6px` | no letter spacing on text | a row of single letters with 6px spacing |
| `text-shadow: 0 0 16px` | no text shadow | a dim halo behind the word |
| `box-shadow` blur | no blurred shadow | a soft drawn disc or ring |
| `outline-offset: 2px` | no outline offset | a padded wrapper drawing the ring |
| `clip-path` cut corner | no polygon clip | left square; the corner stays filled |
| radial gradients | linear only | the same stops laid out linearly |
| `backdrop-filter: blur` | no backdrop filter | a pre-baked wash colour |
| CSS transitions | no CSS | hand-eased progress values |
