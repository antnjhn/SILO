# SILO — native migration audit (Phase 1)

Audit of the repository at version 0.5.5, taken before any migration work in this
session. Every number below was read from the tree, not from documentation.

Last updated: 2026-11-29.

---

## 0. The finding that changes the plan

**The migration is already under way, and not with Slint.**

The repository contains a second, native frontend — `silo-iced` — plus two shared
Rust crates extracted from the Tauri backend:

| Crate | Lines (Rust) | Role |
| --- | --- | --- |
| `silo-core` | ~9,000 across 16 modules | Domain: `Game`, library JSON + schema migration, write path, session history and recovery, settings, launch planning, discovery rules, SaveGuard rules, library archive/import/export, removal rules |
| `silo-platform` | ~7,000 across 11 modules | OS: executable discovery, process spawn + identity, sessions/ledger, atomic file replace + cross-process lock, SaveGuard archive I/O, uninstaller process handling, window decision |
| `silo-iced` | ~15,000 across 15 modules | A working Iced 0.14 native shell: library, details, dock, modals, controller input, artwork cache, statistics, settings, launch, persistence, removal |
| `src-tauri` | ~15,000 | The shipping Tauri 2 application |

`docs/iced-migration-status.md` (1,623 lines) records eight completed native
milestones with test counts and screenshot passes. `docs/ui-parity-matrix.md`
records a Tauri-vs-Iced visual comparison.

So the correct starting point is **not** "audit a web app and design a Rust app".
It is: **the domain and OS layers are already native and tested; the open
question is which UI toolkit the native shell should use.**

That question is answered in §5, and the answer is Slint — but the existing Iced
shell is kept intact as the reference implementation, exactly as the shipping
Tauri application is.

---

## 1. What the shipping application is

| Layer | Implementation | Size |
| --- | --- | --- |
| Shell | Tauri 2.11 (`src-tauri`), WebView2 on Windows, WebKitGTK on Linux | — |
| UI | HTML + CSS + ES modules, no framework, no bundler | `index.html` 71 KB, `style.css` 242 KB, 24 JS modules, 12,872 lines |
| Backend | Rust commands invoked over IPC | 67 `#[tauri::command]` functions |
| Events | Rust → UI push | 4 event names |
| Persistence | JSON files in `%APPDATA%\com.silo.launcher` | schema-versioned |
| Build | npm + cargo (Tauri CLI) | `package.json` scripts |

Command counts per file:

| File | Commands |
| --- | --- |
| `commands.rs` | 43 |
| `discovery.rs` | 8 |
| `metadata.rs` | 8 |
| `library_import.rs` | 3 |
| `settings.rs` | 2 |
| `uninstaller.rs` | 2 |
| `display.rs` | 1 |

Emitted events: `art-updated`, `close-confirm-requested`, `playtime-updated`,
`saveguard-not-found`.

Renderer modules and their responsibilities:

| Module | Lines | Responsibility |
| --- | --- | --- |
| `app.js` (root) | 3,478 | Boot, library render, rail, details, discovery, onboarding orchestration |
| `js/library.js` | 2,618 | Library state, selection, rail, details, dock focus, filtering |
| `js/modals.js` | 826 | Add/Edit/Delete/Import/Export modals and field binding |
| `js/stats.js` | 793 | Statistics screen and charts |
| `js/gamepad.js` | 650 | Gamepad polling, mapping, repeat, hold |
| `js/artpicker.js` | 642 | SteamGridDB artwork selection |
| `js/app.js` | 589 | Page router and shared app shell |
| `js/settings.js` | 530 | Settings screen, OSK, import/export |
| `js/nav.js` | 393 | Top navigation, shoulder hints |
| `js/onboarding.js` | 348 | First-run flow |
| `js/dockfill.js` | 268 | The single shared dock accent layer (spring) |
| `js/discovery.js` | 260 | Scan results, decisions |
| `js/migrate.js` | 235 | Legacy data import |
| `js/utils.js` | 219 | Formatting, escaping |
| `js/backups.js` | 218 | Backup manager |
| `js/navigation.js` | 206 | Back stack and focus scopes |
| `js/osk.js` | 168 | On-screen keyboard |
| `js/pages.js` | 127 | Page visibility |
| `js/display.js` | 98 | Window/display helpers |
| `js/api.js` | 83 | `invoke` wrapper |
| `js/uistate.js` | 63 | Shared UI flags |
| `js/state.js` | 33 | Shared mutable state |
| `js/background.js` | 27 | Wallpaper element |

---

## 2. Migration inventory

Status values:

- **Shared** — implemented in `silo-core`/`silo-platform`, used by both frontends.
- **Tauri-only** — still behind an `AppHandle`; must be ported.
- **Native (Iced)** — working in `silo-iced`.
- **Slint (M1)** — implemented or proven in this session's Slint shell.

| # | Feature | Current implementation | Current dependencies | Replacement | Status | Verification |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | Game record and `games.json` format | `silo-core::game`, `library` | serde | same crate | Shared | `cargo test -p silo-core` pins literal JSON |
| 2 | Data-root resolution + `SILO_DATA_DIR` | `silo-core::paths` | none | same crate | Shared | unit tests both branches |
| 3 | Library read with `.bak` recovery | `silo-core::repository` | std fs | same crate | Shared | 7 tests incl. "read never rewrites" |
| 4 | Library writes, patches, favourite | `silo-core::library_write` | `DataBackend` | same crate | Shared | 8 tests, two-writer test in platform |
| 5 | Atomic replace + cross-process lock | `silo-platform::storage` | Win32 `ReplaceFileW`, `LockFileEx` | same crate; Linux impl pending | Shared (Windows) | contention tests |
| 6 | Session history, playtime, checkpoints, recovery | `silo-core::session` | serde | same crate | Shared | decision-table tests |
| 7 | Settings model + atomic save | `silo-core::settings` | serde | same crate | Shared | round-trip + migration test |
| 8 | Launch planning (launcher/game/auto) | `silo-core::launch` | none | same crate | Shared | classification tests |
| 9 | Executable discovery + scoring | `silo-platform::executable` | walkdir | same crate | Shared | discovery tests |
| 10 | Process spawn (+ elevation retry) | `silo-platform::launch` | Win32 `CreateProcessW`, `ShellExecuteExW` | same crate | Shared (Windows) | real-process integration tests |
| 11 | Process identity, liveness, exit code | `silo-platform::process` | Win32 | same crate | Shared (Windows) | 3 integration tests |
| 12 | Session start/end state machine + ledger | `silo-platform::session` | none | same crate | Shared | unit + integration |
| 13 | SaveGuard naming, plans, path safety | `silo-core::saveguard` | none | same crate | Shared | parser/plan tests |
| 14 | SaveGuard archive I/O | `silo-platform::saveguard` | zip | same crate | Shared | round-trip archive tests |
| 15 | Backup manager listing/delete | `src-tauri/src/commands.rs`, `saveguard.rs` | Tauri, events | `silo-saveguard` service | Tauri-only | — |
| 16 | Save folder detection/relinking | `commands.rs` (`survey_save_folders`, `propose_save_folder`, `relink_save_folders`, `bring_saves_across`) | Tauri, filesystem probes | `silo-saveguard` | Tauri-only | — |
| 17 | Steam import | `commands.rs` (registry + libraryfolders.vdf) | Tauri, `winreg` | `silo-discovery` | Tauri-only | — |
| 18 | Heroic (Epic/GOG) import | `commands.rs`, `discovery.rs` | Tauri, filesystem | `silo-discovery` | Tauri-only | — |
| 19 | Folder scan + candidate review | `discovery.rs`, `silo-core::discovery` | Tauri events | `silo-discovery` | Partly shared (rules), Tauri-only (scan command) | `discovery` tests |
| 20 | Install verification | `commands.rs` (`verify_library_installs`) | Tauri | `silo-discovery` | Tauri-only | — |
| 21 | SteamGridDB search/fetch | `metadata.rs`, `silo-platform::metadata` | reqwest, Tauri | `silo-metadata` | Partly shared (HTTP), Tauri-only (commands/events) | — |
| 22 | Artwork selection/picker/caching | `js/artpicker.js`, `commands.rs` | Tauri, HTTP | `silo-metadata` + UI | Tauri-only | — |
| 23 | Uninstaller discovery + execution | `uninstaller.rs`, `silo-platform::removal` | Win32 registry, Tauri | `silo-removal` | Partly shared | removal tests |
| 24 | Library archive import/export | `library_import.rs`, `silo-core::library_archive`, `silo-platform::library_archive` | Tauri, zip | `silo-library` | Partly shared | archive round-trip tests |
| 25 | Library snapshots (`library-backups/`) | `commands.rs` | Tauri | `silo-library` | Tauri-only | — |
| 26 | Window lifecycle (minimise/restore/release) | `window_lifecycle.rs`, `silo-platform::window` | Tauri | Slint window API | Decision shared; mechanics Tauri-only | window tests |
| 27 | System tray | `tray.rs` | Tauri tray | `tray-icon` crate | Tauri-only | — |
| 28 | Single instance | `tauri-plugin-single-instance` | plugin | `interprocess`/named mutex | Tauri-only | — |
| 29 | File/folder pickers | Tauri dialog plugin | plugin | `rfd` | Tauri-only | — |
| 30 | Open logs / external URL | `commands.rs` | Tauri shell | `open` crate | Tauri-only | — |
| 31 | Updater | Tauri updater plugin | plugin | `self_update`/custom | Tauri-only | — |
| 32 | Logging | `tauri-plugin-log` | plugin | `tracing` + file appender | Tauri-only | — |
| 33 | Display/font enumeration | `display.rs` | Tauri | `font-kit`/native | Tauri-only | — |
| 34 | First-run onboarding | `js/onboarding.js` | DOM | Slint screen | Not started | — |
| 35 | Statistics screen | `js/stats.js`, `silo-iced::stats` | DOM / Iced | Slint screen | Not started (Iced has it) | — |
| 36 | Settings screen | `js/settings.js`, `silo-iced::settings` | DOM / Iced | Slint screen | Not started (Iced has it) | — |
| 37 | Add/Edit game panels | `js/modals.js`, `silo-iced::persistence` | DOM / Iced | Slint screen | Not started | — |
| 38 | Discovery UI | `js/discovery.js` | DOM | Slint screen | Not started | — |
| 39 | Backup manager / restore dialogs | `js/backups.js` | DOM | Slint screen | Not started | — |
| 40 | Uninstaller dialogs | `index.html`, `library.js` | DOM | Slint screen | Not started | — |
| 41 | Search / filter / category wheel | `library.js`, `navigation.js` | DOM | Slint screen | Not started | — |
| 42 | Library + details + dock UI | `index.html`, `style.css`, `library.js` | DOM | Slint scene | **Slint (M1)** | build + 23 tests + launch |
| 43 | Shared oversized dock accent fill | `js/dockfill.js` (spring) | DOM | One `Rectangle` with `animate` | **Slint (M1)** | scene compiled; not visually reviewed |
| 44 | Keyboard navigation | `navigation.js`, `gamepad.js` | DOM | `FocusScope` → one action enum | **Slint (M1)** | action-mapping tests |
| 45 | Controller input | `js/gamepad.js`, `silo-iced::controller` | gilrs | `silo-controller` (to extract) | **Slint (M1)** minimal | mapping tests; no pad attached |
| 46 | Hold-to-delete (5 s / 900 ms) | `gamepad.js`, `silo-iced::controller` | gilrs, DOM | `silo-controller` + Slint timer | Not started | Iced: tested synthetically |
| 47 | Artwork decode + cache | `silo-iced::artwork` (LRU 128 MiB) | `image` | Slint image cache / reuse | Partial | Iced only |
| 48 | Wallpaper accent extraction | `app.js` (canvas) | Canvas | Rust sampler | Not started | — |
| 49 | Wallpaper crossfade / blur | CSS | CSS | Slint transitions / custom renderer | Not proven | — |
| 50 | OSK | `js/osk.js` | DOM | Slint screen | Not started | — |

---

## 3. Tauri coupling map (what must be replaced)

Every one of these takes a `tauri::AppHandle` (or an event emitter) and cannot be
called as a plain function today:

| Area | Files | Coupling |
| --- | --- | --- |
| Library mutations | `commands.rs` (`add_game`, `update_game`, `delete_game`) | `AppHandle` for paths + snapshots |
| SaveGuard | `saveguard.rs` (949 lines) | events (`saveguard-not-found`) |
| Sessions | `gaming_session_persistence.rs`, `gaming_session_recovery.rs` | app data dir, events |
| Windows/display | `window_lifecycle.rs` (1,289), `gaming_window.rs` (470) | `WebviewWindow`, Win32 handles |
| Tray | `tray.rs` (315) | Tauri tray builder |
| Updater | `commands.rs` (`check_for_update`) | plugin |
| Dialogs | `commands.rs` (`pick_exe`, `pick_save_folder`, …) | plugin |
| Discovery | `discovery.rs` | emitter + scan progress |
| Metadata | `metadata.rs` (1,249) | emitter (`art-updated`) |

`src-tauri/src/lib.rs` wires all of them into `invoke_handler`.

Modules that are **already free of Tauri** and must not be rewritten:
`silo-core::*`, `silo-platform::*`, `src-tauri/src/game_launch.rs` and
`process_monitor.rs` (now re-export shims), and the decision half of
`gaming_session_*` / `saveguard` / `removal`.

---

## 4. Behaviour that lives only in the frontend

Functionality that a Rust-only port would silently lose, and where it lives:

| Behaviour | Where |
| --- | --- |
| Rail scroll-into-view, keyboard/pointer parity | `library.js` |
| Dock focus cursor + the shared fill's spring and oversize | `library.js`, `dockfill.js` |
| `:focus-visible` vs pointer-hover distinction | `dockfill.js`, `style.css` |
| Page router and back stack | `js/app.js`, `navigation.js` |
| Shoulder hints that swap with input device | `nav.js` |
| Hold-to-delete progress ring | `gamepad.js`, `style.css` |
| Wallpaper accent extraction + ink contrast | `app.js` |
| Wallpaper crossfade (600 ms) and washed gradients | `style.css`, `background.js` |
| On-screen keyboard layout | `osk.js` |
| Artwork picker paging and previews | `artpicker.js` |
| Add/Edit validation and field binding | `modals.js` |
| Import/export dialogs, snapshot list | `settings.js`, `migrate.js` |
| Discovery review decisions | `discovery.js` |
| Statistics charts | `stats.js` |

---

## 5. Framework evaluation

Constraints that actually matter for SILO — not a generic list:

1. **Fullscreen frameless window, no OS chrome.**
2. **Artwork-led composition**: large images with covers, layered dimming.
3. **One shared animated accent fill** that moves between six dock actions and
   is *larger* than the focused control, with per-action ink colour changes.
4. **Dynamic accent colour** applied to many elements at once.
5. **Custom typography** (Inter, JetBrains Mono, plus ten title faces).
6. **Gamepad-first focus model** with one focus state shared with the keyboard.
7. **Thirteen screens**, several scrollable dialogs, a text-entry form.
8. **Windows + Linux**, no WebView.

| Capability | Slint 1.16 | Iced 0.14 (current shell) | egui |
| --- | --- | --- | --- |
| Frameless fullscreen | yes (`set_fullscreen`, winit accessor for decorations) | yes (window settings) | yes (viewport builder) |
| Declarative scene per screen | yes, `.slint` compiled in | no — views are Rust functions | no — immediate mode |
| Property animation | yes (`animate`, `states`, `transitions`) | manual / `animation` helper | manual lerp |
| Oversized animated focus fill | one `Rectangle` with animated `x` — implemented | manual quad, was implemented | manual |
| Gradients | native (`@linear-gradient`, radial, conic) | not painted in this build (recorded limitation) | custom mesh |
| Drop shadow | built-in (`drop-shadow-*`) | custom | custom |
| Backdrop blur (glass) | **no** built-in | **no** built-in | **no** |
| Runtime fonts | fontique (used here) or embed | bundled TTF, registered | bundled |
| Gamepad | external (gilrs) | external (gilrs) | external |
| Accessibility | built-in | partial | limited |
| Text input widget | built-in `LineEdit` | built-in | built-in |
| Binary size / startup | small, no GPU required (software renderer exists) | larger, wgpu | small |

**Decision: Slint for the UI layer.** Reasons grounded in this repo:

- The 13-screen surface is a *declarative* problem; Slint's component/state model
  expresses SILO's screens without a hand-rolled immediate-mode layout per frame.
- The dock requirement — one shared, oversized, animated fill — is a single
  animated rectangle in Slint. The Iced attempt needed manual geometry, and the
  CSS original needed a spring integrator.
- Gradients and shadows, which the Iced backend failed to paint, are native Slint
  features. That directly closes two recorded parity gaps.
- Slint has a software renderer, so a Linux box without a GPU still runs it.

**What Slint cannot do, and therefore what the design must work around:**

- **No backdrop blur.** SILO's CSS banner says "No glassmorphism: no
  backdrop-filter". The native design can keep the same flat, translucent-surface
  look without losing identity. If true glass is ever required, it needs a custom
  renderer, not a widget.
- No spring physics on a property; motion is `animate`/easing curves, or a custom
  `Timer`-driven value. The 4px-oversize fill survives the change; the ~2%
  overshoot does not.
- No DOM `:focus-visible`; pointer hover and keyboard focus must be modelled
  explicitly.

**Rejected:** Tauri and Dioxus (WebView — excluded by the brief), egui
(immediate-mode redraw of a cinematic full-screen scene, no declarative screens).

The existing Iced shell is **not deleted**. It stays as a second native
reference while Slint reaches parity, and its tested controller model, artwork
cache and settings screen are the source material for the equivalent Slint work.

---

## 6. Milestone 1 — what was built in this session

`apps/silo-desktop` — a real, running Slint application:

| Piece | File | Notes |
| --- | --- | --- |
| Window + composition | `ui/app.slint` | wallpaper cover, three-stop gradient wash, logo/title, statistics, dock, hints |
| Dock | `ui/components/Dock.slint` | six actions, one shared fill, 4px oversize, ink swap, 130×58 buttons, 22px remove gap |
| Action vocabulary | `src/input.rs` | keyboard text → `Action`; letters unbound |
| Navigation state | `src/app.rs` | selection, details, dock focus, availability, notices |
| Library services | `src/services.rs` | read-only `silo_core` library, artwork resolution, fonts, accent, formatting |
| Gamepad | `src/controller.rs` | gilrs on one OS thread, time-based repeat, channel to the UI |
| Composition root | `src/main.rs` | backend selection, frameless fullscreen, timer drain, view sync |

Deliberate limits of this milestone: the dock's actions report that their service
is not connected; no library writes; no settings/statistics/discovery screens; no
wallpaper crossfade; accent falls back to the stored title colour instead of a
wallpaper sample; no physical controller was available to test with.

### Verification actually performed (Windows, Rust 1.99.1 stable)

| Check | Result |
| --- | --- |
| `cargo build -p silo-desktop` | pass — `target/debug/silo-desktop.exe`, 26 MB |
| `cargo test -p silo-desktop` | **23 passed**, 0 failed |
| `cargo clippy -p silo-desktop --all-targets -D warnings` | clean |
| `cargo fmt -p silo-desktop --check` | clean |
| `cargo test --workspace` | all suites pass: Tauri 217 (+1 ignored) and its 5/4/5 integration suites, `silo-core` 148 + 6, `silo-platform` 83 + 3, `silo-iced` 145 + 11, `silo-desktop` 23 |
| `npm test` (legacy renderer) | 57 passed |
| Scene captures | four PNGs rendered from the running scene, see below |

Captures are taken from the application itself (`Window::take_snapshot`, software
renderer) against `.verify/fixture` — three games, real PNG artwork:

| Capture | State | Judged |
| --- | --- | --- |
| `.verify/run/m1-browsing.png` | library, wallpaper + logo + hint | artwork and logo render, nothing overflows |
| `.verify/run/m1-details.png` | details, dock focus on Launch | statistics show `20h 34m / 42 / 2026-11-20`; dock fully inside the window; Launch, Restore and Backup dimmed because the fixture game has no executable or save path |
| `.verify/run/m1-dock-2.png` | dock focus on Restore | one fill, moved, no duplicate ring, no resize |
| `.verify/run/m1-dock-5.png` | dock focus on Remove | the fill crosses the 22px gap to the separate tile without touching Favourite |

Defects found and fixed by looking at those captures, not by compiling:

1. the statistics values were blank — bindings inside a nested conditional block
   silently resolved to the property default; the values are now bound in the
   window's own scope;
2. the Remove tile hung off the right edge at 1280px — the details column now
   computes `min(pad + logo + 40, width - dock - pad)`;
3. captures were fully transparent — the surface reads back with alpha 0, so the
   PNG is written as RGB.

### Changes outside the new crate

- Root `Cargo.toml`: added `apps/silo-desktop` as a workspace member.
- `assets/fonts/*.ttf`: the four TTF faces already used by the Iced shell, copied
  so the Slint shell embeds the same typography.
- `src-tauri/tests/process_lifecycle_windows.rs`: the fixture binary path was
  hard-coded to `src-tauri/target/debug/`, which stopped being the build
  directory when the repository became a workspace; it now uses Cargo's
  `CARGO_BIN_EXE_process_test_fixture`. The suite went from 4 failures to 5/5.
- The legacy `src-tauri/target/` directory (11.4 GB, unused since the workspace
  moved builds to the repository root) was deleted because the volume was full
  and the linker could not write; the rebuildable `target/debug/incremental`
  cache was cleared earlier for the same reason. No user data was touched.

---

## 7. Remaining work

| Milestone | Content | Blocked by |
| --- | --- | --- |
| 2 | Extract `silo-controller` (the tested Iced model) and `silo-artwork` from `silo-iced` | — |
| 3 | Native shell services: tray, single instance, dialogs (`rfd`), logs, updater, Linux storage backend | — |
| 4 | Details, statistics, settings, add/edit screens in Slint | M2 |
| 5 | Hold-to-delete, modal stack, focus restoration, search/filter | M2, M4 |
| 6 | SaveGuard, discovery, imports, backup manager UI | M3 |
| 7 | Packaging (NSIS/deb/AppImage), Windows registry, Linux desktop integration | M3 |
| 8 | Feature-parity matrix per screen, screenshot comparison against the Tauri build | M4–M7 |

Data compatibility is already satisfied for everything the shared crates touch:
the same `games.json` (`schemaVersion: 1`, schema 0 still read), `settings.json`,
`sessions.json`, `gaming-session.json`, `wallpapers/`, `backups/`, `saves/` and
`library-backups/`, at the same `%APPDATA%\com.silo.launcher` root, with
`SILO_DATA_DIR` as the isolation override. The Slint shell only reads.
