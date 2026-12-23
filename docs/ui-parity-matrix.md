# SILO — UI parity matrix (Tauri reference vs native Iced)

Reference build: `target/debug/silo.exe` (Tauri 2 shell around `src/renderer`, built from the current working tree).
Native build: `target/debug/silo-iced.exe`.
Both were launched with `SILO_DATA_DIR` pointing at the isolated fixture `.verify/ui-parity/data-single`
(one game, "Assassin's Creed", with its real artwork), on the same 1536×864 display at 125% scaling,
with the same wallpaper and selected game. Captures use `.verify/ui-parity/capture.ps1`
(`PrintWindow` returns black for Iced's wgpu swap chain, so the placed window rectangle is copied from the screen).

Screenshots: `.verify/ui-parity/{tauri,iced}/*.png`, downscaled previews in `.verify/ui-parity/comparisons/`.
Only the library browsing and library details states were captured in both applications during this pass.

| Category | Tauri reference | Iced implementation | Difference |
|---|---|---|---|
| Window | `tauri.conf.json`: 1280×720, maximized, fullscreen, `decorations: false`; observed 1536×864 borderless | was 1152×648 windowed with native title bar | Fixed: 1280×720 `fullscreen: true`, `decorations: false`. Same visible surface as the reference. |
| Background | Wallpaper `cover`/`center`; `#bg-overlay` horizontal wash (`rgba(6,6,12,.30)` left → `.05` 40% → `.02` 70% → `.10` right) plus `::after` bottom gradient (`.55` → `.10` 25% → transparent 50%) | `image` + `ContentFit::Cover`; only a flat wash | Fixed over-zoom: the backdrop was a `Fill` child of a `Stack`, measured against unbounded space, so `Cover` scaled the image far past the window; layers are now pinned to the viewport. Remaining: the two gradient washes render flat (the wgpu backend did not paint gradient quads in this build), and the wallpaper is dimmed through image opacity (0.62) instead of overlaid gradients — brightness still reads lighter than the reference. |
| Logo | `#details-logo-img` max `min(28vw,430px)` × `min(42vh,330px)`, left edge on the 60px panel gutter, baseline with the stats/dock column | `LOGO_WIDTH 340` × `metrics.logo_height`, left aligned | Close; measured width difference only. Not changed in this pass. |
| Typography | Inter (`--font-ui`) 400/500/600, JetBrains Mono 500 for labels | Iced default system font, no bundled faces | Fixed: Inter 400/500/600 and JetBrains Mono 500 are bundled as TTF (converted from the renderer's WOFF2) and registered; Inter is the default font. |
| Statistics | `#details-stats` gap 56px; `.stat-value` 27px/500/tabular, white; `.stat-label` mono 10.5px, `0.14em`, 8px margin-top, muted | 24px default weight, 11px sans label, 6px gap, 16px column gap | Fixed: 27px/500 white values, mono 10px labels, 8px label gap, 56px column gap. Label letter-spacing has no Iced equivalent and is not reproduced. |
| Dock | One 56px bar (`--surface-1`, 14px radius, hairline), 44px buttons at 10px radius / `0 14px` padding / 13.5px 600, 2px gaps; focus is an accent fill with ink text, no border and no resize | 40px equal-width buttons in a translucent bar with 12px radius, 13px labels, no icons | Fixed geometry and colours: 56px bar, 44px buttons, 14/10px radii, `--surface-1`, `--surface-3` hover, accent focus fill, semibold labels, content-width bar. Remaining: the dock's SVG icons have no Iced image/SVG widget, so buttons are text-only (Launch carries an arrow glyph); Iced's dock also contains Export/Import, which the reference keeps in the top navigation. |
| Focus | Accent fill on the focused action; neighbours never move | Accent fill, transparent 0-width border | Matches in mechanism; not visually re-verified after the change. |
| Header | Centered four-icon navigation row (home, stats, add, settings) on a hairline | Centered "SILO" wordmark + a "Settings" text button | Not migrated in this pass: the icon set cannot be drawn without an SVG widget. Recorded as a remaining difference. |
| Hints | `← BACK` in browsing; controller/keyboard hint row in details, only when that input is active | Always-on hint row, sometimes with tofu glyphs before the font was bundled | Partially improved by the bundled font; contextual hiding not changed. |
| Dialogs | 420–560px cards, overlay scrim, 14px radius, stacked modals | `MODAL_MAX_WIDTH 560`, own card metrics, native modal stack | Not re-captured in this pass; existing implementation preserved. |
| Animations | 150–200ms UI transitions; 350ms details in/out; 600ms wallpaper crossfade | wallpaper fade + existing transitions | Not changed. |
| Artwork | `cover`, centered, crossfade 0.6s, bounded cache | `cover`, centered, `ArtworkCache` 128 MiB LRU | Cache and decode path unchanged; no per-frame re-decode. |

## Root causes found

1. **Backdrop over-zoom** — `container(backdrop(state)).width(Fill).height(Fill)` inside a `Stack` is measured against unbounded space; `ContentFit::Cover` therefore scaled the image to the unbounded size. Fixed by pinning every stack layer to `viewport` (`Fixed`).
2. **Layered overlay not reproduced** — Tauri's two CSS gradient layers were replaced by a single flat scrim. Gradient quads did not paint in this wgpu build; the wash is now applied as wallpaper opacity against the black backdrop.
3. **Typography substitution** — no fonts were registered, so every text ran in Iced's default face, which changed measured widths, label legibility and glyph coverage (the `←`/`→` tofu). Fixed by bundling and registering Inter and JetBrains Mono.
4. **Dock metrics** — smaller buttons, equal-width distribution, translucent surface, no icons; the reference bar is a 56px `--surface-1` bar with 44px content-width buttons.
5. **Statistics metrics** — value/label sizes and the 56px column gap were not carried over.
6. **Window mode** — the native window was windowed with a title bar while the reference is borderless fullscreen, so the two surfaces were never the same rectangle.

## Not compared / not implemented

- Settings, discovery, edit, backup, restore, delete, import and export screens: present in both, but not captured in this pass (`Settings` exists natively; the artwork picker does not).
- Top navigation icon row, dock SVG icons, label letter-spacing, wallpaper gradient falloff.
- Controller interaction (no physical controller attached; synthetic events only).

## Second pass (final refinement)

Added in this pass:

- Wallpaper overlays are now composited into the decoded pixels
  (`artwork::dim_wallpaper`) using the exact `#bg-overlay` stops
  (`.30/.05/.02/.10` horizontal) and `::after` stops (`.55` → `.10` at 25% →
  transparent at 50%), once per decode, so no extra per-frame quad or texture is
  used and the bounded cache is unchanged.
- Top navigation reproduced from `.topnav-row` / `.topnav-item`: 60px hit areas,
  30px icons, hairline dividers, 26px gaps, centred. Icons are the shipping
  `nav-home`, `nav-import`, `nav-settings` PNGs (repainted white from their alpha
  mask). Statistics is omitted because no native Statistics page exists.
- Dock icons restored from the reference's inline SVG paths (launch, edit,
  restore, backup, favourite), rasterised once into `silo-iced/assets/icons` and
  drawn at 18px with an 8px gap before the label; the Launch arrow is the
  reference's filled arrow rather than a text glyph.
- Hint line no longer uses arrow characters (tofu with the bundled faces); it
  spells the keys as the reference does.

Measured after this pass (mean luminance of the full frame, 256×144 downsample):
Tauri 65.5, Iced 184.4 — the wallpaper still renders undimmed in the captured
build even though the pixels are dimmed at decode, so the treatment is **not yet
at parity**. Investigation outstanding: the handle rendered for the wallpaper does
not appear to pass through `queue_decode`'s wallpaper branch.

Details capture: foreground ownership is now verified (`foreground=True` via
`AttachThreadInput` before injection), but the enter key still produced no
browsing → Details transition in the fullscreen build, so the post-change Details
composition remains unverified. Screens still uncaptured: dock focus, top-nav
focus, Edit, Backup, Restore, Delete options/confirmation, Import, Export,
Settings, Discovery.

## Third pass (Statistics page)

The reference's Statistics page (`src/renderer/js/stats.js` plus the `.stats-*`
rules in `style.css`) is now implemented natively. This supersedes the second-pass
note that the Statistics top-nav item was omitted "because no native Statistics
page exists".

| Reference | Native implementation |
| --- | --- |
| `#btn-stats` top-nav item | Fourth header icon, `nav-stats.png`, opens `Route::Statistics` |
| `renderStatsOverall` cards | Four 92px cards: 28px/600 value, mono 10.5px label, 20px padding, 8px radius |
| `renderStatsGames` | 210px game column (12px/600 name, 10px sub) beside a scrolling detail pane |
| `appendChartSection` / `renderChartBars` | WEEK/MONTH header, 140px plot, one bar per day, played-day sliver, 1/5 label interval |
| `stats-rank` | Position 24px, name 220px, proportional 4px track, tracked time 72px, 40px rows |
| `stats-recent` | Eight newest sessions, `≥` marker for lower-bound durations |
| `buildBuckets` / `hasActivityIn` | `stats::buckets` / `stats::has_activity`, local-day bucketing |
| `fmtTrackedTime`, `fmtDate`, `fmtSessionWhen` | `stats::tracked_time`, `relative_date`, `session_when` |

Deliberate difference: the charts are Iced bars, not an SVG area path. The Iced
stack in this build has no SVG widget and the canvas feature is not enabled, so the
reference's bar renderer was used instead of its trend-line renderer. The Statistics
page has not been captured or visually inspected yet.

## Fourth pass (compositor wallpaper wash)

The wallpaper treatment is now applied in the Iced compositor rather than baked
into decoded artwork. This keeps the cached source image reusable while every
crossfade layer receives the same treatment as the Tauri reference: a dark base
plate reproducing the reference's `opacity: .35`, the four-stop horizontal
`#bg-overlay`, and the bottom `::after` falloff. The not-installed grayscale /
brightness filter remains a decode-time operation because it is specific to the
artwork itself.

This closes the previous failure mode where a cache hit could render the
wallpaper at full brightness even though the dimmer had been requested during
decode. The isolated capture used while implementing this pass fell back to the
fixture's no-artwork state, so a fresh full-library walkthrough is still needed
for pixel-by-pixel sign-off.
