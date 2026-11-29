# SILO native (Iced) migration — status

Persistent record for the migration from Tauri + WebView2 to a native Rust
desktop application. Update after every meaningful milestone so a later session
can resume without reconstructing history.

Last updated: 2026-11-22 (SaveGuard backup and restore in both applications).

## Original architecture

Windows desktop game-library manager. Rust backend behind a Tauri 2 boundary
(~50 commands, several emitted events), UI in HTML/CSS/JavaScript with
imperative DOM updates and a shared mutable state module. Persistence is JSON
files in the platform application-data directory:

| Artifact | Purpose |
| --- | --- |
| `games.json` | Library index (schema-versioned) |
| `settings.json` | Settings |
| `sessions.json` | Completed play sessions |
| `discovery.json` | Discovery folders and decisions |
| `art-failures.json` | SteamGridDB titles that did not match (7-day cooldown) |
| `wallpapers/` | Per-game artwork (`<id>.<ext>`, `logo_<id>.<ext>`) |
| `backups/<game>/` | SaveGuard snapshots |
| `saves/<game>/` | Save archives read by `verify_save_backups` |
| `library-backups/` | Rolling `games.json` copies |
| logs | `tauri-plugin-log` log directory |

Design references live in `src/renderer/tokens.css`, `style.css`, `index.html`
and `src/renderer/js/`.

## Approved target architecture

```
silo_core      domain models, repositories, game management, backups, restore,
               import/export, metadata, playtime, errors
silo_platform  Windows integration, process/window management, native dialogs,
               system integration
silo_iced      Iced application, library UI, navigation, focus, modal stack,
               controller and keyboard input, rendering
silo_native    application composition root
```

This is the destination. Extraction happens incrementally and only where there
is an architectural reason; the existing JSON formats and storage layout are
preserved and no game-data migration is required.

## Toolchain

- Minimum supported Rust: **1.88**, required by Iced 0.14 (`silo-iced` is edition
  2024; `src-tauri` stays edition 2021 and only raised `rust-version` from
  1.77.2 to 1.88).
- `rust-toolchain.toml` selects **stable** rather than pinning 1.88.0, so
  contributors and release builds use a current compiler. The floor is guarded by
  an explicit `1.88.0` CI job instead of by the default toolchain.
- Iced **0.14.0**, workspace `resolver = "3"`.

## State of the working tree at the start (historical)

Superseded by the milestone sections below; kept as the record of what was found.

The handoff described work from a previous session that **is not present in this
repository**. Verified on 2026-11-21:

- no root `Cargo.toml`, `rust-toolchain.toml`, `silo-iced/`, `scripts/`, or
  `artifacts/`;
- no `src-tauri/src/data_paths.rs`, and no occurrence of `SILO_DATA_DIR`
  anywhere in the tree;
- `src-tauri/Cargo.toml` was still at `rust-version = "1.77.2"` with no
  workspace;
- `git status` was clean except untracked `.demo/*.jpg` UI screenshots;
- `git log` contains only the original application history.

Consequences, recorded rather than papered over:

- **The recorded Tauri baseline is not recoverable.** The benchmark artifact
  (`artifacts/benchmarks/tauri-20261120-231828/measurements.json`) and
  `scripts/benchmark-tauri.ps1` do not exist here. The numbers quoted in the
  handoff (7 processes, 619–637 MiB working set, 369–388 MiB private/commit,
  185 ms hidden-launch protocol timing, GPU unavailable) are therefore
  **unverified in this tree** and must be re-measured before any Iced comparison
  is made. No Iced memory claim has been made or implied.
- Nothing from that session could be preserved because nothing was there. The
  foundation was rebuilt, not overwritten.

## What this session changed

Created:

- `Cargo.toml` — workspace (`members = ["src-tauri", "silo-iced"]`,
  `resolver = "3"`).
- `rust-toolchain.toml` — stable channel, minimal profile.
- `src-tauri/src/data_paths.rs` — the single resolver for every SILO-owned
  path, plus `DataPaths`, `env_override`, `resolve_with`, `resolve`,
  `app_data_dir`, `data_paths`, `logs_dir`. Pure parts take no Tauri types so
  `silo_core` can reuse them.
- `src-tauri/tests/data_paths_isolation.rs` — four isolation tests in their own
  test binary.
- `silo-iced/` — `Cargo.toml`, `src/main.rs`, `src/lib.rs`, `src/action.rs`,
  `src/app.rs`, `src/view.rs`.
- `docs/iced-migration-status.md` — this file.

Modified:

- `src-tauri/Cargo.toml` — `rust-version = "1.88"` (edition unchanged).
- `src-tauri/src/lib.rs` — exports `data_paths`; the file logger follows
  `SILO_DATA_DIR` via `log_targets()` (`TargetKind::Folder` under `<root>/logs`)
  and keeps `TargetKind::LogDir` when no override is set.
- Every SILO-owned path site now goes through the resolver:
  `commands.rs` (games, wallpapers, backups, saves, sessions, library snapshots,
  library backup/restore roots, logs, gaming-session app data),
  `discovery.rs` (store path and the self-exclusion directory list),
  `metadata.rs` (art failures), `saveguard.rs` (save archives),
  `settings.rs` (settings file).
- `.gitignore` — ignores both `/target/` and `/src-tauri/target/`.
- `.github/workflows/ci.yml` — the existing checks now run from the workspace
  root against `-p silo`; two jobs were added: `native-iced` (fmt, clippy, test,
  build for `silo-iced` on Windows) and `msrv` (`cargo check` for both packages at
  Rust 1.88.0, using `RUSTUP_TOOLCHAIN` because `rust-toolchain.toml` otherwise
  wins over a rustup override).

Deliberately **not** redirected: `saveguard`'s save-discovery roots
(`local_data_dir`, `data_dir`, `config_dir`, `Documents`, `Saved Games`). Those
describe the user's machine, not SILO's storage, and redirecting them would make
SaveGuard watch a fixture directory instead of real saves.

## Isolation behaviour

- No `SILO_DATA_DIR`: the platform application-data directory is used exactly as
  before. Existing libraries, settings, sessions and backups are untouched.
- `SILO_DATA_DIR=<dir>`: games, settings, sessions, discovery, art-failure
  memory, artwork, save backups, save archives, library snapshots and logs are
  all read from and written under `<dir>`. An empty value is treated as unset.
- Resolving a path creates nothing; each writer still creates its own parent, so
  a fixture run starts from an empty library.

## Verification performed (2026-11-21, Windows, Rust 1.99.1 stable)

| Check | Result |
| --- | --- |
| `cargo metadata --no-deps` | workspace members `silo` and `silo-iced` resolve |
| `cargo check -p silo-iced` | passed, no warnings |
| `cargo test -p silo-iced` | **11 passed**, 0 failed (action mapping and state machine) |
| `cargo build -p silo-iced` | passed (debug) |
| `cargo check -p silo` | passed; one unused-import warning introduced by the path change, then fixed |
| `cargo test -p silo` | **262 tests: 261 passed, 1 ignored, 0 failed** |
| `cargo test -p silo --test data_paths_isolation -- --list` | lists 4 tests, confirming discovery |
| `cargo test -p silo --test data_paths_isolation` | **4 passed**, 0 failed |
| `cargo build -p silo` | passed (debug) — the Tauri target still links after the workspace change |
| `cargo fmt -p silo-iced --check` | clean |
| `cargo clippy -p silo-iced --all-targets -- -D warnings` | clean |
| `cargo clippy -p silo --all-targets -- -D warnings` | **fails on 6 pre-existing lints, none in changed code** (see below) |
| `npm test` (renderer) | **45 passed**, 0 failed |
| `silo-iced.exe` launch | process started and was still alive after 6 s, then terminated |

The three `C:\Users\anthn` canonicalisation failures reported by the previous
session did **not** reproduce: all 262 tests passed, so they were environmental
and are not outstanding regressions.

Not yet run: the Rust **1.88.0** compatibility check (only stable 1.99.1 is
installed locally) and release builds.

The six clippy errors under `-D warnings` are all pre-existing and outside this
session's changes: `commands.rs:2723`, `:2727`, `:5390` and
`game_launch.rs:168`, `:172`, `:177` (`map_or` simplifications, a length-to-zero
comparison, three `repeat().take()` calls). They come from newer clippy lints on
the current stable toolchain, so that CI step was already red before this work.
They were left alone deliberately: fixing them is unrelated refactoring of
committed code in files this milestone did not need to touch.

## Current Iced foundation

`silo-iced` is a real Iced 0.14 application, not a placeholder:

- `action.rs` — `LibraryMode { Browsing, Details }` and `UiAction`
  (`NavigateLeft/Right/Up/Down`, `Select`, `Back`, `BeginDeleteHold`,
  `CancelDeleteHold`, `ConfirmDelete`, `Quit`). Keyboard events translate to
  actions in one function, `action_for_key`, so controller input can later join
  the same vocabulary instead of adding a second focus model.
- `app.rs` — `Silo` state, `Message`, `update`, `apply`, and a subscription that
  listens for keyboard events. Selection is a single `focus: Option<usize>`; the
  details view is **derived** from the focus, so switching games cannot leave the
  previous game's state on screen.
- `view.rs` — dark shell using the existing palette (`#060608`-scale backdrop,
  one accent), with Browsing and Details bodies.
- 1152×648 logical, resizable (minimum 880×520), dark theme.

Behaviours implemented: Right opens details; Left or Escape returns to browsing;
Up/Down move with wrapping; Enter/Space open details; Ctrl+Q quits.

## Milestone: native library integration

`silo_iced` now runs against SILO's real library instead of a placeholder shell.
Nothing on disk changed: no field, file name or default was touched, and the
repository that reads them is read-only.

### `silo_core` (new crate) — one source of truth

| Module | Contents |
| --- | --- |
| `game.rs` | The canonical `Game` (all 22 stored fields, exact serde renames/defaults) |
| `library.rs` | `LIBRARY_SCHEMA_VERSION = 1`, schema-0 migration, typed parse errors, leading-UTF-8-BOM tolerance |
| `paths.rs` | `DataPaths`, `SILO_DATA_DIR` override, `APP_IDENTIFIER`; no Tauri, Iced or Windows types |
| `repository.rs` | `LibraryRepository::{load, load_with_recovery, get, artwork}`, `Recovery`, `Artwork` |
| `error.rs` | One error enum shared by the frontends |

The Tauri application now re-exports the model (`pub(crate) use
silo_core::game::Game`) and the library/schema symbols, with a thin
`parse_library_json` wrapper that maps typed errors back to the original
`String` messages, so its ~50 commands and all 255 tests behave exactly as
before. `DataPaths` moved to core; `src-tauri/src/data_paths.rs` is now a facade
that adds only the Tauri-specific `app_data_dir`/`data_paths`/`logs_dir`. Core
takes a resolved root and never decides where that root is, so the platform
default lives in the frontend (`silo-iced/src/app_paths.rs`).

### Artwork

Roles are resolved from the stored `wallpaper`/`logoPath`, falling back to
`wallpapers/<id>.<ext>` and `logo_<id>.<ext>`; there is no separate cover/poster
field and none was invented. Decoding happens on an executor thread with the
`image` crate, then the `Handle` is inserted into an explicit LRU
(128 MiB budget, 2560 px wallpapers, 1024 px logos): the renderer's own image
cache cannot be bounded. Keys are canonical paths, invalidated by a
size+modified-time fingerprint. Only the visible game plus one ahead is decoded;
the whole library is never preloaded.

### UI

- Browsing shows the background and the logo only, plus a hint line.
- Right opens details: playtime, sessions, last played, stage, and the dock.
  The dock's five buttons are equal width, focus is an accent fill with no border
  and no size change, and the dock steps with Up/Down and wraps.
- Left or Escape returns to browsing; the game rail steps with Up/Down while
  browsing (Tab and Shift+Tab walk the library from either layer).
- Details and the dock close back to the logo, not to the bottom of the screen.
- Unconnected dock actions report `… is not connected …` / `… still Tauri-only`
instead of pretending to act; nothing writes to `games.json`.

### Layout notes (why it looks the way it does)

`Stack` lays its children out with unbounded space, so `Fill` inside it resolves
against infinity: chains of `Fill` spacers drew the interface past the right and
bottom edges. Layout is therefore a function of the window's viewport — the
content is sized to it explicitly, statistics and dock buttons divide their row
with `FillPortion`, and the vertical offset is a fixed spacer clamped by the room
left for the row, the hint line and the bottom inset.

The window is 1152×648 logical. 1280×720 logical needs 1600×900 physical pixels
at 125% scaling and is clamped by the OS, while Iced keeps laying out for the
larger size — the interface then overflowed on exactly the display used for
verification (1536×864).

### Verification for this milestone (Windows, Rust 1.99.1 stable)

| Check | Result |
| --- | --- |
| `cargo check --workspace` | passed |
| `cargo build --workspace` | passed (Tauri target still links) |
| `cargo test --workspace` | Tauri **255 passed, 1 ignored**; `data_paths_isolation` 4; `gaming_*` 5; `silo-core` 25 unit + 6 integration; `silo-iced` 27 unit + 11 integration; 0 failed |
| `cargo fmt -p silo-core -p silo-iced --check` | clean |
| `cargo clippy -p silo-core -p silo-iced --all-targets -- -D warnings` | clean |
| `npm test` | 45 passed |
| Visual run (`.verify/verify.ps1`) | see below |

The harness writes a three-game fixture (real PNG wallpapers and logos, one game
without a logo) into `.verify/fixture`, points `SILO_DATA_DIR` at it, launches
`target/debug/silo-iced.exe`, drives it with real keystrokes and captures the
screen in nine states: browsing, details, dock focus on the third and last
buttons, another game reached with Tab while details stay open, a resized
window with browsing and details, and the game with no logo.

Judged from those captures: artwork and logos render from the fixture, no game
data is invented, the statistics and the dock are fully inside the window, all
five dock buttons are the same size, the focused button is an accent fill with
no white border and no resize, switching games while details are open changes the
statistics and the picture together, a resize keeps everything inside the window,
and a game without a logo falls back to its name instead of an empty gap.

Earlier captures in this milestone were misleading twice and both causes are
fixed in the harness: `SendKeys` went to whatever held the foreground (a RIGHT
press opened the Windows task view, so the details state never appeared), and
`CopyFromScreen` cropped a window whose frame starts off-screen. The harness now
verifies `GetForegroundWindow` before every key and captures the whole screen.

### Limits

- Read-only: launch, edit, restore, backup and favourite are not connected, and
  the milestone forbids writing to `games.json` from this shell.
- No controller input yet (`gilrs`); keyboard covers the same action vocabulary.
- The accent is a fixed ivory token, not sampled from the artwork.
- The Tauri benchmark still has to be re-measured before any memory comparison.

## Milestone: native controller input

Controller navigation is live and shares the keyboard's action vocabulary. No
second focus index, no controller-specific rendering and no second set of
navigation rules were introduced: a d-pad right and `ArrowRight` both arrive as
`UiAction::NavigateRight` and run the same `Silo::apply`.

### Dependency

| Item | Value |
| --- | --- |
| Crate | `gilrs` **0.11.2** (MSRV 1.84, below the workspace's 1.88 floor) |
| Windows backend | default `wgi` (Windows.Gaming.Input) only |
| Why not `xinput` too | both backends enumerate the same pad, so a controller would appear twice |

Face buttons are mapped by position (`South`/`East`), not by vendor label, and
pads whose d-pad is reported as axes (`Axis::DPadX/DPadY`) are handled as well
as those that report d-pad buttons.

### Architecture (`silo-iced/src/controller.rs`)

- `ControllerModel` — pure state machine. It consumes normalised `PadEvent`s
  with an explicit timestamp and returns `ControllerOutput`s. Everything below
  is testable without hardware.
- `PadId` — gilrs' `GamepadId` cannot be constructed outside gilrs, so the id is
  narrowed to `usize` at the boundary. All test fixtures use plain numbers.
- `subscription()` — one Iced `Subscription::run` keyed by its builder function,
  so UI updates never restart it. It spawns **one** named OS thread
  (`silo-controller`) that owns `Gilrs`; Iced's executor threads are never parked
  on a device queue. Output crosses back through a futures unbounded channel into
  `Message::Controller`. The thread ends when the application drops the
  receiver.
- Polling is 16 ms (≈60 Hz), not a spin loop: `next_event()` is drained, then
  timers tick, then the thread sleeps.

### Mapping

| Input | `UiAction` / output |
| --- | --- |
| D-pad Up / Down / Left / Right | `NavigateUp` / `NavigateDown` / `NavigateLeft` / `NavigateRight` |
| Left stick | same four `Navigate*` actions |
| A (`South`) | `Select` |
| B (`East`) | `Back`; cancels an in-flight delete hold first |
| X (`West`) | hold-to-delete: started / progress / completed / cancelled |
| LB (`LeftTrigger`) | `PreviousGame` (Shift+Tab) |
| RB (`RightTrigger`) | `NextGame` (Tab) |
| `Start`, `Select`, `North`, sticks' other axes | unbound |

### Analog behaviour

| Setting | Default |
| --- | --- |
| Dead zone | `0.35` on the dominant axis |
| Release hysteresis | keeps a direction until the axis falls to `0.7 × dead zone` |
| D-pad-as-axes threshold | `0.5` |
| Repeat delay | `320 ms` |
| Repeat interval | `140 ms` |
| Delete hold | `900 ms`, progress reported every 5% |

D-pad buttons and stick movement are tracked per origin. A direction that is
already driving navigation (stick pushed the same way the d-pad is held) does not
navigate a second time, and releasing one origin hands over to the other without
an extra step. Direction changes are immediate and restart the repeat delay.
Repeat and hold are driven by elapsed time, never by frames or event counts, so
they behave identically at any refresh rate.

### Lifecycle

- Pads already present at start-up are seeded from `gilrs.gamepads()`;
  `Connected`/`Disconnected` events are also handled, so hotplug works.
- The first connected pad is active and stays active while connected — a second
  pad on the desk cannot steal the focus. When it disconnects the next connected
  pad takes over.
- A disconnect clears held directions, stick state, pressed buttons and any
  in-flight hold (reported as cancelled), so no repeat timer or half-finished
  gesture survives. The library selection is untouched.
- `Active(Some(name))` / `Active(None)` only chooses which hint line is drawn;
  navigation is identical with or without a controller.

### Delete hold

X down starts the gesture and shows progress in the details layer's hint strip.
Releasing early, pressing B, leaving details or losing the pad cancels it.
Completing it emits `UiAction::ConfirmDelete`, which reports *"Hold complete —
deleting is not connected to the native services yet."* and changes nothing on
disk. The gesture is not offered while browsing.

### Instructions

`view.rs` picks the hint vocabulary from the presence of a controller:

- Browsing: `D-pad  Navigate   A  Details   LB / RB  Previous / next`
- Details: `D-pad  Navigate   A  Select   B  Back   X  Hold to delete`
- No controller: the existing `↑ ↓ / → / Esc / Tab` lines.

The hold progress line replaces the static dock notice, so starting a hold cannot
push the layout.

### Tests

`cargo test -p silo-iced` — **52 unit tests** (was 27) and 11 integration tests,
0 failed. New controller coverage:

- button → `UiAction` mapping, d-pad buttons → directions;
- d-pad press/release, repeat delay, repeat interval;
- direction change restarts the delay; release hands over without navigating;
- stick dead zone, configurable dead zone, release hysteresis, no axis stream;
- d-pad reported as axes;
- the same direction from d-pad and stick navigates once;
- X hold: start, progress, completion at 900 ms, once only;
- release cancels; B cancels before backing out;
- disconnect cancels the hold and promotes the next pad; non-active pads ignored;
- active pad reported and cleared; unbound buttons/axes ignored.

App-level coverage (shared state, not just the mapping): keyboard and controller
sequences produce identical mode/focus/dock, dock navigation and wrap, hold
progress and completion notice, hold ignored while browsing, leaving details
clears a hold, connect/disconnect only changes hints, disconnect-cancelled hold
does not report completion.

### Physical verification status

**Not performed.** A gilrs probe was run on this machine (enumeration plus five
seconds of events) and reported **no connected controller**, so no real-button
walkthrough was possible. Everything above is verified by synthetic events and by
the application starting with no pad attached; physical pad behaviour — vendor
mapping quirks, hotplug timing on real hardware, stick feel at 0.35 — remains
unverified.

### Limits

- Dock actions are still unconnected, so A on the dock only explains why.
- Delete confirmation has no service behind it; the hold is a UI gesture only.
- Input while a modal is open was unexercised at that point; the next milestone
  added the modal stack and made dialogs the focus scope.
- No `xinput` fallback: a controller that Windows.Gaming.Input does not
  enumerate will not appear.

## Milestone: navigation model, modal stack and action boundary

The interface now has one navigation state, one back operation and reusable
dialogs. Nothing destructive is connected: every game command still reports that
its service is absent.

### Navigation model (`silo-iced/src/navigation.rs`)

| Type | Meaning |
| --- | --- |
| `Route` | `Library` (the only screen so far) and `Settings` (next route, already part of back navigation) |
| `LibraryMode` | `Browsing` / `Details`, unchanged |
| `Navigation` | One value holding `route`, `mode`, the focused `DockAction` and the modal stack |
| `ModalState` | One dialog: which `Modal`, which button has focus, and the `FocusOrigin` that opened it |
| `FocusTarget` | `Library`, `Dock(action)` or `Modal { depth, button }` — the single answer to "what has focus?" |
| `FocusOrigin` | `Dock(action)` or `ModalButton(index)`: the record used for restoration |

`Navigation::focus()` derives the focus target from the route, layer and stack.
There is no second focus index: the previous `mode: LibraryMode` and `dock: usize`
fields were removed and replaced by this value, and `Silo` exposes the same
`mode()` / `dock_action()` / `dock_index()` accessors as before.

Modal history is the stack itself — `modals()` returns every open level, and a
level's `origin()` records where focus came from, so nesting restores level by
level without a parallel "previous focus" variable.

### Back navigation

`Silo::apply(UiAction::Back)` and controller `B` call `Silo::back()`. Keyboard
`Escape` produces `Back` through `action_for_key`; the controller produces it
through the same `UiAction`. Priority:

1. an active hold is cancelled (the controller model already turns B into
   `CancelDeleteHold` while holding, so B never closes a dialog mid-gesture);
2. the topmost dialog closes — only that one;
3. details return to browsing;
4. any other route returns to the library.

A nested dialog therefore needs two backs: the confirmation closes first and
focus returns to the option that opened it; the underlying options stay open.

### Modal system (`view::modal_layer`)

- Five dialogs: Edit, Restore, Backup, Delete options and Delete confirmation.
  `Modal::from_dock` maps the dock buttons that have a dialog; Launch and
  Favourite answer with an explanation instead.
- Every dialog has a title, a description, a read-only body, one status line,
  full-width action buttons and an input hint line.
- The card is sized from the viewport: width `clamp(width - 96, 300, 560)`,
  height derived from its chrome plus a scrollable body, capped at
  `min(height - 96, 460)`. The body is a `scrollable` with an exact height, so
  long content scrolls inside the card instead of growing it.
- The overlay is pinned to the viewport with `Length::Fixed`. A `Stack` measures
  children against unbounded space, so a `Fill` overlay is laid out against
  infinity; the first capture pass showed exactly that and the overlay is now
  sized like the content underneath it.
- Focus is the same accent fill as the dock: no border, no size change, equal
  buttons. Dialog buttons use the shared `dock_style`, so a focused button cannot
  resize while it moves.
- While a dialog is open `apply` routes **every** navigation action into
  `modal_action`: arrows move the focused button (wrapping), Tab and Shift+Tab
  do the same, A/Enter activate, B/Escape close. The game rail, the dock and the
  selection cannot move. Dock click messages are ignored too.

### Focus restoration

Opening a dialog records its `FocusOrigin` and starts focus on the first choice.
Closing it:

- from a nested dialog, restores the button inside the dialog underneath;
- from the last dialog, returns the dock focus to the button that opened it,
  unless that action is no longer usable for the selected game — then focus
  falls back to the first usable dock button (never to a disabled one);
- clears the status line.

`Availability::is_focusable()` defines "usable": an action that is merely not
connected yet stays focusable because pressing it explains itself, while
`Unavailable` and `MissingInformation` do not.

### Input behaviour

| Input | Action | In a dialog |
| --- | --- | --- |
| Arrow keys / D-pad / stick | `Navigate*` | move the focused button |
| Enter, Space / A | `Select` | activate the focused choice |
| Escape / B | `Back` | close the topmost dialog |
| Tab, Shift+Tab / RB, LB | `NextGame`, `PreviousGame` | move focus forward / backward inside the dialog |

No modal-specific input listener exists: the controller still emits actions
through `ControllerModel`, and the modal is a focus scope that `apply` enforces.

### Action availability (`silo-iced/src/game_actions.rs`)

`Availability` has four states: `Available`, `Unavailable(reason)`,
`MissingInformation(reason)` and `NotImplemented(reason)`. `availability(intent,
game)` is the only decision point and does no I/O. For this build:

| Dock action | State | Why |
| --- | --- | --- |
| Launch | `MissingInformation` without `exePath`, else `NotImplemented` | no native launcher yet |
| Edit | `NotImplemented` | no shared write path |
| Restore / Backup | `MissingInformation` without `savePath`, else `NotImplemented` | SaveGuard is Tauri-only |
| Favourite | `NotImplemented` | same write path |

Dock buttons dim by state (`FAINT` for missing information, `MUTED` for not
connected) while keeping their exact dimensions; the hint strip under the dock
shows the focused button's reason. No action is ever presented as working.

### Service boundary

`GameIntent` names every request the interface can make (Launch, Edit, Restore,
Backup, ToggleFavourite, RemoveFromLibrary, Uninstall) and records the Tauri
command that performs it today (`game_actions.rs` module docs also carry the
audit table). All five dock actions and every dialog choice reach the backend
through one method, `Silo::request`, which today answers from `availability` and
performs **no** filesystem or process work. When a service is ported its body
becomes a `Task::perform` running off the UI thread; no view or `apply` branch
changes. Nothing was migrated in this milestone.

Audit result (all in `src-tauri/src`): `commands::launch_game`,
`commands::update_game` (used for both Edit and Favourite),
`commands::restore_backup`, `commands::backup_game_now`,
`commands::delete_game`, `uninstaller::discover_uninstallers` /
`run_uninstaller_candidate`. Every one takes a Tauri `AppHandle`, and the launch,
backup, restore and uninstall paths also touch windows, processes or the gaming
session, so none is reusable as a plain Rust service yet. The first extractable
pieces are the record patch for Edit/Favourite, the SaveGuard snapshot listing
and the uninstaller discovery filter.

### Deletion safety

The 900 ms X hold is unchanged (controller model, tested). Completion now opens
`Modal::DeleteOptions` instead of writing a notice; the two destructive options
push `Modal::DeleteConfirmation`. Confirming reports *"This needs the shared
write path, which does not exist yet."* and leaves the dialog open. No filesystem
deletion exists anywhere in `silo-iced`.

### Tests

`cargo test -p silo-iced` — **86 unit tests** (was 52) and 11 integration tests,
0 failed. New coverage:

- navigation model: fresh focus, entering details, opening/closing a dialog,
  nested close restoring the parent's focus, focus wrapping and clamping, stale
  stack replacement, every dialog ending in Cancel;
- availability: all four states, blank paths, no selection, which states are
  focusable, intent-to-Tauri-command mapping;
- app: dialog opening and origin recording, Escape closing one level, the full
  back priority, nested dialogs, focus restoration and fallback, Tab/arrow
  containment, Tab still switching games without a dialog, dock clicks blocked
  under a dialog, hold cancelling before any layer, keyboard/controller
  equivalence inside a dialog, disabled actions explaining themselves, Cancel
  closing, and removal confirmation not deleting anything.

### Visual verification (Windows, real application, isolated fixture)

Two capture passes against `.verify/fixture` (`SILO_DATA_DIR`), 14 screenshots
inspected:

| Capture | State |
| --- | --- |
| `10-browsing` | library, artwork and logo intact |
| `11-details-dock-launch` | details with the dock |
| `12-dock-edit` | dock focus on Edit, availability line under the dock |
| `13-modal-edit` | Edit dialog, keyboard hints |
| `14-modal-edit-cancel-focused` | focus moved to Cancel; identical button sizes |
| `15-modal-service-state` | primary activated: the dialog explains the missing service |
| `16-focus-restored` | Escape closed it; focus is back on Edit |
| `17-modal-backup` | Backup dialog |
| `18-modal-resized` | Backup dialog on a resized window |
| `19-focus-fallback` | Escape closed it; focus fell back off the disabled Backup |
| `20-delete-hold-progress` | "Delete hold 42% — release to cancel" in the hint strip |
| `21-delete-options` | removal options, three buttons |
| `22-delete-confirmation-nested` | nested confirmation over the options |
| `23-modal-controller-hints` | dialog with controller hints (`A Select  B Close`) |

Judged from the captures: every card is fully inside the window at 1152×648 and
after resizing, titles/descriptions/fields/buttons/hints are complete, no content
overflows, focused vs unfocused buttons are the same size, and the background
library stays visible and dimmed behind the scrim.

The controller-labelled dialog and the delete-flow states cannot be produced with
a keyboard alone. They were captured with a temporary example binary that preseeded
the real view (state only, no fake files); it has been deleted. That verifies the
rendering, **not** physical input. No controller was attached to this machine, so
controller-driven dialog navigation is still only covered by synthetic events.

One layout bug was found this way and fixed: the overlay was measured against
unbounded `Stack` space, and a taller dialog could be pushed past the bottom
edge. The overlay is now pinned to the viewport.

### Limits

- `Route::Settings` exists and back-navigation handles it, but there is no
  Settings screen yet.
- Import / Export dialogs and a modal stack for them are not implemented.
- Edit, Restore, Backup, Favourite, removal and uninstall remain unconnected;
  the dialogs are inert previews. (Launch was connected by the next milestone.)
- Scrollable dialog bodies draw a scrollbar rail even when the content fits.
- Physical controller verification is still outstanding.

## Milestone: silo-platform, launch planning and a working Launch action

A vertical slice: one operation — launching a game — was made real in both
applications, and the OS work under it was extracted. Nothing else in the dock
changed.

### What was extracted

`crates`: the workspace now has three shared crates besides the Tauri package.

- `silo-core::launch` (new module) — **decisions only**, no OS calls:
  - `LaunchPlan` (`game_id`, executable, working directory, arguments, target)
    and `LaunchPlan::for_game`, which preserves the shipping selection rules
    (launcher → configured exe; game → resolved or configured; auto → resolved
    only when *confident*);
  - `LaunchPlanError` (`MissingExecutable` keeps the frontend's historical
    string `No executable set`; `InvalidExecutablePath` rejects a directory-shaped
    value instead of letting `CreateProcessW` return a number);
  - the Gaming Mode classification (`LaunchTarget`, `LaunchClassification`,
    `TargetExpectation`, `classify_launch`, `find_target_descendant`) moved here
    verbatim from `src-tauri/src/game_launch.rs`, with its tests;
  - `is_launcher_like` and `normalize_key`, now the single definition used by
    launch planning, executable discovery and SaveGuard's name keys.
- `silo-platform` (new crate, **no Tauri, no Iced**; only `silo-core`, `walkdir`
  and, on Windows, `windows`):
  - `executable` — launcher-aware discovery (`resolve_game_executable`), the exe
    blacklist and the candidate scoring, moved from `commands.rs` with their
    tests;
  - `launch` — `spawn_direct_game` (CreateProcessW with the elevation retry via
    `ShellExecuteExW runas`), the argv quoting, and `launch(&plan)` /
    `spawn_plan(&plan)`, which is now the one execution point;
  - `process` — process identity (PID **and** creation time), `TrackedProcess`,
    liveness, exit codes, persisted-identity comparison, `target_outcome`;
  - `session` — `Session` (begin, poll, `observe(status)`), `SessionReport`
    (elapsed, exit code, `playtime_minutes()` with the shipping ceiling rule) and
    `SessionLedger`, which refuses a duplicate start or a duplicate end for the
    same identity;
  - `window` — the explicit window decision: `Surface::WebView` gives the Tauri
    behaviours (`ReleaseSurface` when opted in, `Hide` otherwise), `Surface::Native`
    gives `Minimize`, and `exit_session()` is always `Restore`.

`src-tauri/src/game_launch.rs` and `src-tauri/src/process_monitor.rs` are now
re-export shims, so every existing Tauri call site keeps its path and behaviour.
`commands.rs` delegates discovery, the blacklist, scoring and name folding to the
shared crates; the duplicated bodies are gone.

### Launch architecture

```text
Launch selected game
        |
        v
silo-iced::launch::request  (Task, off the UI thread)
        |  resolve_game_executable        (silo-platform)
        |  LaunchPlan::for_game           (silo-core)
        v
silo-platform::launch::launch
        |  CreateProcessW / elevation retry
        v
ProcessIdentity (pid + creation time)
        |
        v
Message::LaunchSpawned { launch, game_id, identity }
        |
        v
Session + SessionLedger, then one poll per 2.5 s: poll -> observe
        |
        v
Message::LaunchEnded / Uncertain -> status line, window restore
```

Tauri performs the same two calls (`resolve_game_executable`, `LaunchPlan`,
`spawn_plan`) inside its existing `launch_game` closure; everything after the
spawn (SaveGuard folder watching, playtime aggregation, session history, event
emission) is unchanged. The Gaming Mode monitor still classifies with
`classify_launch` and spawns with `spawn_direct_game`, so that path is byte-for-byte
behaviourally identical; it simply calls the shared rules now.

### Iced integration

- `Message::LaunchSpawned`, `LaunchFailed`, `PollLaunch`, `Window`.
- `Silo::request(Launch)` records the request (`launch_counter`, `pending`) and
  returns a `Task`; it never claims success. `LaunchStatus::Starting` is replaced
  by `Playing { pid }` only by a real `ProcessIdentity`.
- Duplicate protection: a second press while `pending`/`active` explains itself
  instead of starting a second process, and the ledger refuses a second session
  for the same identity.
- Staleness: every result carries the launch id **and** the game id and is matched
  against the recorded request, so switching games mid-launch changes neither the
  selection nor the session's owner.
- Exit handling: `Session::observe` is the only state machine. A definite exit
  produces a report and a session record; an unobservable process is reported as
  untracked and records **no** playtime. A duplicated exit observation is ignored
  by the ledger.
- Window: the launcher minimises while a session runs and is restored on every
  outcome (exit, unknown identity, failed launch). It is never hidden or
  destroyed, so SILO cannot be lost when a game exits.
- The details hint strip shows the session status, and the dock's Launch button is
  now `Availability::Available` when the game has an executable path.

### Remaining `AppHandle` dependencies

The Tauri command layer is still the owner of: library writes (`update_game`,
`delete_game`), SaveGuard restore/backup and its events, session history
(`record_session`) and aggregate playtime writes, uninstaller discovery, window
lifecycle commands, tray, settings and updater. `silo-platform` has no `AppHandle`,
no `tauri` dependency and no path to application data: callers pass a `LaunchPlan`
and receive an identity.

### Gaming-mode lifecycle design

- Tauri keeps its WebView release/hide exactly as before: `session_window_action`
  now asks `silo_platform::window::enter_session(Surface::WebView, opted_in)`, which
  returns the same `Release`/`Hide` decision. The WebView destruction itself stays
  in `window_lifecycle.rs`; it is not platform-layer code.
- Iced uses `Surface::Native`: minimise while the session runs, restore afterwards.
  There is no renderer surface to release, and the native window is the
  application, so releasing it would strand the process. A windowless Iced gaming
  mode is **not** implemented.

### Verification performed (2026-11-22, Windows)

- `cargo test --workspace` — **all green**. New counts: `silo-platform` 21 unit +
  3 real-process integration tests; `silo-iced` 95 unit + 11 fixture integration;
  `silo-core` 41 unit + 6 compatibility. Tauri: 235 unit (1 ignored) + its
  integration suites, unchanged and passing.
- `cargo check --workspace`, `cargo build --workspace` — pass.
- `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` — pass.
- `cargo clippy -p silo-core -p silo-platform -p silo-iced --all-targets -- -D warnings`
  — pass. (The pre-existing Tauri lints remain untouched, as instructed.)
- `npm test` — 45 passed.
- Real Windows launch walkthrough with a harmless harness executable in
  `.verify/launch-fixture` (a 6-second sleeper; no game, save folder or library
  was touched). Captures `24-launch-browsing`, `25-launch-playing`,
  `26-launch-refused`, `27-session-ended`; the harness wrote its marker with the
  PID shown in the UI (`Harness Game is running (pid 19416)`), and after the exit
  the status read `Harness Game: session ended, 0h 1m played.`
- The integration tests launch only `cmd.exe /C exit` and a non-executable file;
  they never start a game.

### Limits

- (Superseded by the shared-write milestone below.) Iced does **not** persist
  playtime or session history yet. The service computes
  the report and the ledger records it for the running process, but writing
  `playtimeMinutes`/`sessionCount`/`lastPlayed`/`sessions.json` needs the shared
  write path that Edit/Favourite also need. Until then, relaunching from Iced
  shows the library's stored values; the status line reports the session that just
  ended. Tauri's own launch path still persists everything as before.
- Gaming Mode's journal/checkpoint/recovery behaviour stays Tauri-only; that was
  deliberately not retargeted in this slice.
- The Iced poll is a delayed task (Iced's `time::every` is behind its
  `smol`/`tokio` features, which this build does not enable); it sleeps on an
  executor worker, not on the render thread, and only while a session is active.
- Controller-driven launching is covered by synthetic events only; no physical pad
  is attached to this machine.

## Shared write architecture, session persistence and recovery (2026-11-22)

This milestone made writing a shared service instead of a Tauri implementation,
moved session history/playtime and the Gaming Mode journal into it, and connected
the native application to the same code. JSON formats and file names are
unchanged; no library migration is required.

### Storage interfaces (`silo-core`)

| Module | Responsibility |
| --- | --- |
| `persistence` | `DataBackend` port (`read`, `write`, `remove`, `lock`), `PersistenceError`, pretty-JSON helpers, `MemoryBackend` (tests and failure injection). |
| `library_write` | `load_games`/`save_games`, typed `GamePatch` (absent = leave alone, explicit `None` = clear) and `LibraryStore::update`/`toggle_favorite`/`mutate`/`replace`, all under one lock. |
| `session` | `GamingSessionJournal`, `HistoryRow`, `DurationKind`, `recovery_action`, idempotent `finalize`, `record_completed_session`, `start_session`, `checkpoint_session`, `finish_session`, `recover`. |
| `settings` | `Settings`, `CloseBehaviour`, tolerant `load_settings`, atomic `save_settings`. |

`settings.json`, `games.json` (`{schemaVersion:1, games:[…]}`, schema 0 still
read), `sessions.json`, `gaming-session.json` and the `.bak` siblings keep their
exact shapes. Library snapshots (`library-backups/`) are still rotated by Tauri.

### Atomic persistence and cross-process coordination (`silo-platform::storage`)

- `write_atomic`: unique temp file in the destination directory, `write`,
  `flush`, `sync_all`, then `ReplaceFileW` (which rotates the previous document
  into `<file>.bak`). A first creation is a same-volume rename. A failed write
  removes the temp file and leaves the existing document untouched.
- `DataBackend::lock`: an exclusive byte-range lock (`LockFileEx`) on
  `.silo-write.lock` under the data root, with a 10 s wait. Both applications take
  it around a read-modify-write, so one process cannot load a document and then
  save over an update the other made in between. An in-process mutex would not
  cover this: the writers are separate processes.
- Windows replacement and lock behaviour is tested directly, including
  contention between two independent handles and two concurrent
  `LibraryStore` updates that must both survive.

### Session persistence (Iced and Tauri)

Iced now writes the same records Tauri does:

1. Spawn pins the identity and writes `gaming-session.json` (`active`).
2. Every 15 s of session time a durable checkpoint records `elapsedSeconds` (a
   lower bound) off the UI thread.
3. A definite exit commits through `finish_session`: finalization payload →
   history upsert (by session id) → game totals → journal cleared. A crash at any
   stage is replayable without double-counting.
4. The UI shows `Saving…` after the exit and only switches to
   `session ended, X played` and the new totals when storage confirms. A failed
   write reports the reason and leaves the journal for recovery; playtime does
   not change.
5. If the start journal could not be written, the end still commits history and
   totals once, using the same session id for deduplication.

Tauri's normal launch exit now uses the same `record_completed_session` (one
locked operation for totals + history) and emits `playtime-updated` only after
the commit succeeded. Gaming Mode's monitor/tail keep their ordering and call the
shared journal functions through a thin facade.

### Recovery

`silo_core::session::recover` is the whole existing decision table:

| Journal state | Action |
| --- | --- |
| Committed finalization present | `RetryFinalization` (idempotent replay) |
| Pinned identity running | `KeepRunning` (Iced reattaches with a fresh `Session`) |
| Pinned identity exited, checkpoint present | `FinalizeInterrupted` → uncertain minutes + history row |
| Pinned identity exited, no checkpoint | `PreserveExitedUnresolved` |
| Unobservable / provisional journal | `PreserveUncertain` |

An inaccessible process is never treated as a definite exit. Recovery runs before
the Iced library load, so the first frame shows committed totals. Corrupt journal
bytes are preserved under `gaming-session.<uuid>.evidence` rather than dropped.

### Favourite and Edit

- Favourite toggles through `LibraryStore::toggle_favorite` and updates the
  visible record only after the write is confirmed.
- Edit opens a form from the stored record with name, executable, save folder,
  tags, backup count and launch target (Auto/Launcher/Game). Validation matches
  Tauri: non-empty name, backups 1–50, save folder must exist, be a directory and
  not be a drive root; the folder is canonicalised before saving. Empty optional
  fields clear the stored value. The dialog stays open with the reason if the
  write fails.
- Fonts, colours and artwork are not editable in Iced yet: choosing them needs
  the desktop application's file pickers. No new game fields were added.

### Tauri integration

- `update_game`, `add_game` and `delete_game` are locked read-modify-writes over
  `silo_core`; `add_game`'s duplicate check now happens inside the same lock as
  the insert.
- `save_games_atomic` (snapshot restore, artwork, import, discovery) keeps its
  rotating `library-backups/` copies and now replaces the document through the
  shared locked/atomic backend.
- `settings.rs` is the shared model plus the existing one-time
  `gamingModeReleaseWebview` migration.
- `SessionRecord` is `silo_core::session::HistoryRow`; `list_sessions` reads the
  shared history.
- `gaming_session_persistence.rs` and `gaming_session_recovery.rs` are adapters:
  observation stays in `silo-platform`/Tauri, decisions and commits are shared.

### Verification

- `cargo test --workspace` — pass: Tauri 223 lib + integration suites (5 + 4 + 5 +
  process lifecycle), `silo-core` 77 + 6, `silo-platform` 26 + 3, `silo-iced` 110 +
  11 fixture tests.
- `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` — pass.
- `cargo clippy -p silo-core -p silo-platform -p silo-iced --all-targets -- -D warnings`
  — pass.
- `cargo build --workspace` — pass.
- `npm test` — 45 passed.
- Isolated Windows walkthrough (`.verify/verify-persistence.ps1`, harmless
  harness executables, `SILO_DATA_DIR` fixture only): normal exit persisted
  `playtimeMinutes: 1`, one exact `sessions.json` row with a session id, journal
  cleared; Favourite persisted; the Edit form renamed the game and kept playtime;
  then SILO was force-killed 22 s into a 40 s session (checkpoint 15 s), the game
  was allowed to exit, and the next start committed one uncertain minute with
  exact playtime unchanged. Captures `28`–`33` in `.verify/`.

### Limits

- The Iced Edit form is keyboard-oriented: text fields need a keyboard; a
  controller can open and cancel it but cannot type. Save/Cancel are clickable.
- A reattached Iced session commits as uncertain, because the part before the
  restart was not observed. It never inflates exact playtime.
- Closing SILO during a session does not attempt a synchronous final write on the
  UI thread; the journal/checkpoints are what recovery uses.
- Whole-document Tauri operations (snapshot restore, import, artwork) replace the
  document under the lock but are not merges: they do not compute a diff against a
  concurrent native edit. Frequent user mutations (add/delete/edit/favourite/
  session commit) are locked read-modify-writes.
- Cross-process locking is verified with two independent Windows handles in one
  test process plus real two-thread writes; a simultaneous Tauri + Iced session
  was not driven end-to-end.
- SaveGuard restore/backup and Remove remain Tauri-only.

## SaveGuard backup and restore (2026-11-22)

SaveGuard's decisions moved to `silo-core` and its archive/filesystem work to
`silo-platform`. The format is unchanged: `backups/<game>/manual_<time>[_name].zip`,
`auto_<time>.zip`, legacy `backup_*.zip` still parse, and the Gaming Mode watcher
still writes `<root>/<relative path>` entries into `saves/<game>/`.

### Shared services

| Layer | Responsibility |
| --- | --- |
| `silo-core::saveguard` | `BackupSnapshot` + the exact name parser, `BackupPlan`, `RestorePlan`, manual/auto naming with URL-encoded custom labels, collision suffixes, the 1–50 backup limit, automatic-only retention planning, game-id/backup-name validation, and archive path safety (absolute/`..`/drive refusal, wrapper-folder stripping). |
| `silo-platform::saveguard` | Writes the zip through a `.silo-partial` sibling, reads every entry back, then publishes it by rename; lists, deletes and prunes; extracts into a staging folder while refusing zip-slip entries; snapshots the live save folder, swaps the staged folder in, and rolls back on failure. |

A failed write removes its partial file and leaves the previous archive and the
live save folder untouched. A restore validates the archive while extracting it
into a staging folder **before** the live folder is touched; the pre-restore
contents are then written to `manual_<time>_Before%20restore.zip`, so a mistaken
restore is itself undoable. Restore never replaces a folder whose name collides.

### Tauri

- `get_game_backups`, `get_all_backups`, `delete_backup`, `backup_game_now` and
  `delete_game_backups` delegate to the shared services; `parse_backup_snapshot`
  and `BackupSnapshot` are re-exports.
- `restore_backup` keeps its save-folder re-detection and `saveguard-path-detected`
  event, then calls the shared restore plan.
- The watcher's automatic archive now uses `create_archive_from_roots`, which
  keeps the `<root name>/<path>` shape and verifies before publishing.
- `verify_save_backups` uses the shared archive reader.

### Iced

- The Backup and Restore dock buttons open a real SaveGuard dialog: game, save
  folder, live file count, and the actual archives with type, date and size.
  The newest is selected; left/right (D-pad or arrow keys) chooses another,
  up/down moves the buttons, and rows are also clickable.
- **Create backup** runs off the UI thread and reports the archive name/size only
  after the store confirms it. **Restore selected backup** opens a nested
  confirmation showing the archive and current file count; **Restore now**
  performs the staged restore, reports files restored, and closes both dialogs.
  Failures leave the dialog open with the reason and the live saves unchanged.
- Closing the last dialog clears its game reference; a busy restore refuses
  B/Escape so it cannot be abandoned halfway, and an operation's result is
  ignored if the dialog is no longer open.
- Availability is `Available` when the game has a save path; a missing folder is
  shown as a problem in the dialog, and Create/Restore refuse instead of writing.

### Verification

- `cargo test --workspace` — pass: Tauri 223 + 14 integration, `silo-core` 85 + 6,
  `silo-platform` 36 + 3, `silo-iced` 114 + 11 fixture tests.
- `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` and
  `cargo clippy -p … --all-targets -- -D warnings` — pass. `npm test` — 45 pass.
- Platform tests use temporary directories: nested backup/restore round trip,
  zip-slip refusal, corrupt archive leaving the live saves untouched, older
  wrapper-folder archives, retention keeping manual copies, name traversal,
  collision suffixes, empty/missing folders, and a Windows share-locked file
  being skipped while the rest is backed up.
- Windows walkthrough (`.verify/verify-saveguard.ps1`, isolated data and fake
  saves): created a real backup through the Iced dialog, expanded the actual zip
  and verified `profile.sav` plus `nested/options.ini`; damaged the fake saves;
  restored through the confirmation; files returned exactly, and a
  `manual_…_Before%20restore.zip` safety snapshot was present (2 archives total).
  Captures `34`–`37` in `.verify/`.

### Limits

- Iced creates timestamped manual backups only; custom labels and automatic
  session backups remain Tauri-side (README: the watcher is still Tauri).
- Iced restores into the stored save folder. Unlike Tauri it does not re-discover
  a moved folder during restore; the dialog reports the missing folder and
  points at Edit instead.
- Progress is indeterminate ("Creating…"/"Restoring…"); no byte-level progress
  is exposed yet. Listing verifies names and sizes, not archive contents; the zip
  is fully verified during restore and by Tauri's Backup Manager check.
- Both apps can read/restore the same archives; no simultaneous-process SaveGuard
  stress test was run.

## Whole-library ZIP transfer (2026-11-23)

Queue Item 2 moved whole-library export and import into the shared crates and
made them operational in Iced. The defect this milestone fixes was that the old
library ZIP held game metadata and settings but none of the actual SaveGuard
backup archives, so importing it could not restore a single save.

### Audit of the existing format

The shipping Tauri commands wrote and read this layout, and it is preserved:

| Path | Meaning |
| --- | --- |
| `games.json` | The complete game library document, byte-for-byte. |
| `settings.json` | Application settings; exported with `sgdbApiKey` removed. |
| `sessions.json` | Play-session history. |
| `wallpapers/<game>.<ext>` | Artwork files, keyed by the game's name key. |
| `backups/<game>/<archive>.zip` | SaveGuard archives, unchanged ZIP bytes. |

Game identifiers are the existing `games.json` `id` values; the directory keys
under `wallpapers/` and `backups/` are the same name keys SaveGuard and artwork
already use. A backup belongs to the game whose key is its parent directory.
Archive paths are relative and forward-slash separated inside the ZIP.

Runtime state is deliberately not portable: `saves/`, `library-backups/`,
`logs/`, `discovery.json`, `art-failures.json`, `gaming-session.json`, `.bak`
files and other temporary files are never exported and are ignored if an older
archive contains them. The API key is never exported.

`silo-library.json` is added as a manifest. Legacy archives without it remain
importable; their schema version is treated as the legacy baseline.

### Shared export

`silo-core::library_archive` owns the inclusion policy, manifest models and
validation (entry limits, path rules, game/backup pairing, conflict planning,
merge, case-insensitive names). `silo-platform::library_archive` owns the
filesystem side: it takes a consistent snapshot of `games.json` bytes, streams
each selected file into a temporary ZIP with CRC32, verifies the finished
archive by reading its central directory and entries back, then renames it into
place. A failed export leaves no destination file and removes its temporary.
Nothing is buffered whole: entries are copied through a fixed buffer.

The manifest records the schema version, creation time, source application,
game count, backup count, and one entry per game (id, name, name key, artwork,
backup archive names and sizes). Export writes the exact `games.json` bytes it
planned against, so the manifest and the document cannot disagree.

### Import validation and transaction

Import never trusts the archive. Before extraction it checks ZIP readability,
manifest/schema support, required files, duplicate entries, checksums, game
identifiers, game/backup relationships and missing or corrupt archives. Every
entry path is rejected if it is absolute, has a drive or UNC prefix, contains
`..`, is an alternate-data-stream name (`:`), is a Windows device/reserved name,
is too deeply nested, or collides case-insensitively with another entry.
Limits cover entry count, per-entry and total uncompressed size, expansion
ratio, and nesting. Symlinks and special entries are rejected.

Validated entries are extracted into a staging directory outside the live
library, then re-checked (size + CRC32, and each SaveGuard archive must open and
pass its own integrity check). Only after review does commit run under the
shared cross-process library lock. Backups and artwork are written first,
settings only if selected, and `games.json` last. The old `games.json` is
snapshotted to `library-backups/import_<timestamp>.json`. A failure removes the
files and directories the transaction created, restores the old settings and
leaves the live library as it was.

### Conflicts

Existing games are kept by default; replacing their metadata requires an
explicit checkbox. Backups are always additive: an incoming archive whose name
already exists receives a case-insensitive suffix (`_2`, `_3`, …) and no
existing archive is overwritten. The review screen lists every game, marks it
`EXISTS · KEEP` or `NEW`, and shows its backup count before the user commits.

### Iced interface

The dock's Export and Import buttons open native dialogs built on the existing
modal/focus architecture. Both use a typed destination/path field (Iced has no
platform file picker), aggregate progress from background work, show validation
errors and a completion summary, and never block the UI thread. Export shows
included games, backup and file counts and estimated sizes. Import shows the
manifest summary, conflicts, the replace checkbox, and the commit result. `A`/
Enter confirms, `B`/Escape closes, and focus returns to the originating dock
action. A captured-Escape subscription was added because `text_input` captures
Escape before the window-level listener sees it.

### Tauri adapter

`restore_library` and `backup_library` in `src-tauri` now call the shared
`stage_archive`/`commit_import` and export services; the old duplicate archive
schema and validation code was deleted. Tauri keeps `Replace`/`import_settings`
semantics and its IPC shape. The Tauri package still builds and its tests pass.

### Tests and walkthrough

- `silo-core::library_archive`: 13 tests for paths, limits, manifest schema,
  game/backup pairing, conflict planning, merge and case-insensitive names.
- `silo-platform::library_archive`: 14 tests, including export → inspect →
  import → restore round trips, staging failure, commit rollback and nested save
  contents.
- The workspace suites and clippy/fmt results are recorded under Verification.
- Windows walkthrough `.verify/verify-library-archive.ps1` passes with
  `LIBRARY_ROUNDTRIP_WALKTHROUGH_OK`: it exports from the Iced dialog, inspects
  the ZIP (including nested backup contents and the absent API key), imports into
  a separate fixture, keeps the existing game, adds the imported backup as
  `manual_20260101_120000_2.zip`, and restores it through SaveGuard. Screenshots
  38–42 capture the export, import review, commit and restore dialogs; no row,
  button or status line clips, and the focused button label is dark on the
  accent fill.

### Limits

- Archive selection uses typed paths, not an OS file picker, until a native
  picker is added.
- The walkthrough drives the UI with synthetic keyboard input; it does not prove
  physical controller operation (no pad is attached to this machine).
- Export/import while both applications run is serialised by the shared lock,
  but the walkthrough itself uses one application at a time.

### Verification (2026-11-23, Windows)

All commands were run from the workspace root with exit status checked:

| Command | Result |
| --- | --- |
| `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` | exit 0 |
| `cargo clippy -p silo-core -p silo-platform -p silo-iced --all-targets -- -D warnings` | exit 0 |
| `cargo check --workspace` | exit 0 |
| `cargo build --workspace` | exit 0 |
| `cargo test --workspace` | exit 0: Tauri 223 lib passed (1 ignored) + 5 + 4 + 5; `silo-core` 98 + 6; `silo-platform` 50 + 3; `silo-iced` 114 + 11; doc-tests 0 |
| `npm test` | exit 0: 45 passed, 0 failed |
| `.verify/verify-library-archive.ps1` | `LIBRARY_ROUNDTRIP_WALKTHROUGH_OK` |

Rust 1.88 compatibility is still a CI-only check because 1.88 is not installed
on this machine; it was not executed locally.

## Native game removal, uninstaller execution and filesystem safety (2026-11-23)

This milestone replaces the Tauri-only deletion helpers with one shared service,
adds a real uninstaller flow, and connects all three outcomes in the native
application. It supersedes the earlier "Deletion safety" note, which described an
inert confirmation.

### Audit of the previous implementation

- `commands::delete_game` removed only the `games.json` record. Files, SaveGuard
  archives and artwork stayed, which is the correct behaviour for "remove from
  library" but was the only removal path either frontend had.
- `commands::delete_game_folder` re-derived the target from `exePath`, ran a set
  of lexical safety checks in Tauri, re-canonicalised, then called
  `fs::remove_dir_all`. The checks and the policy lived in the Tauri adapter and
  nowhere else, the executor could not report per-entry progress or a partial
  result, and it re-walked the tree without revalidating the directory identity.
- `uninstaller::run_uninstaller_candidate` spawned the candidate and forgot it:
  no exit status, no distinction between "started" and "uninstalled", and no
  refresh of installation state afterwards. Discovery itself was sound and is
  preserved.

### The three named operations

| Operation | Filesystem effect | Backups | Library record |
| --- | --- | --- | --- |
| Remove from SILO | none; installation, artwork and saves stay | kept | deleted |
| Run the Game Uninstaller | only whatever the vendor uninstaller does | kept | kept; installation state is re-detected when it exits |
| Delete the Game Folder | the verified installation folder and everything inside it | kept; they live under the data root, never inside the target | deleted only after the deletion completes |

None of the three can be reached by a quick tap: the 900 ms hold is still
required, and the uninstaller and permanent deletion each open their own
confirmation after the options dialog.

### Shared model (`silo-core::removal`)

The crate now owns the policy, so the Tauri and Iced frontends cannot drift:

- `RemovalAction`, `RemovalPlan` (game identity, canonical install root, target,
  action, file count and bytes, safety summary, SaveGuard note) and
  `RemovalError`, whose `Display` is the user-facing sentence.
- `SafetyPolicy` carries the protected roots the platform knows (system and
  program directories, the home profile, SILO's own data root and the running
  executable's directory). Filesystem volume roots are excluded from the named
  root list on purpose: protecting `C:\` as a "named root" would reject every
  game on the system, so roots are refused separately from named directories.
- `normalize_absolute`/`comparable` strip the Windows verbatim path prefix
  before comparison. Without this, canonical paths never matched the protected
  roots and app-data protection silently failed — found by the platform tests,
  not by inspection.
- Containment is component-based and case-insensitive on Windows, never a string
  prefix: `Games\Tunic` is not treated as an ancestor of `Games\Tunic 2`, and a
  stale path cannot pass because it happens to share a prefix.
- `validate_install_root` refuses an install root that is not absolute, is a
  volume root, is a protected root or beneath one, is SILO's data/backup root,
  is a shared ancestor of another registered game, or is a generic leaf name
  (`Games`, `SteamApps`, `Common`, `Program Files`, …).
- `validate_deletion_target` additionally requires the configured executable to
  live directly in the target, the target leaf to identify the game, and the
  target to be neither an ancestor nor a descendant of any other game's install
  root.
- `validate_process_root` is the looser policy for uninstallers: the executable
  must be absolute and outside protected roots, but shared containers are
  allowed, because an uninstaller legitimately lives in a game folder that may
  share a parent.

### Deletion execution (`silo-platform::removal`)

`plan_delete_installation` canonicalises the executable and target, applies the
core policy, opens the directory, records its `FileIdentity` (volume serial and
file index on Windows, device and inode elsewhere), scans the tree iteratively
and counts files, bytes and links. `delete_installation` then:

1. re-checks the plan action and the directory identity before touching anything;
2. walks the tree itself (no `remove_dir_all`) so each entry is reported and the
   run can stop cleanly;
3. removes a junction or symlink as a link, never following it into its target;
4. re-checks the root identity immediately before removing the root itself;
5. returns a `DeletionReport` with removed files, directories, links, bytes,
   the first failure and whether it was complete. A partial run reports exactly
   what went, and the caller keeps the library entry;
6. offers a cancellation flag and a progress callback. The native UI does not
   expose mid-delete cancel yet; the flag is used by the service tests.

The platform also verifies the ancestry rules against every registered game's
resolved install site, so a second library entry cannot be swallowed by editing
one path.

### Uninstaller service

Discovery is unchanged in behaviour: direct children of the canonical game root,
executable files only, name-filtered, excluding the game executable, returned as
stable-ordered offers. Launch is now a service:

- candidates are opaque single-use tokens (300 s TTL, 512 entries) and are
  consumed before validation, so a stale token cannot run anything later;
- the file is revalidated (containment, regular file, executable extension,
  size, mtime, identity, no reparse point) immediately before spawning;
- no arguments are passed and no shell is used;
- `launch_uninstaller` returns as soon as the process exists, so the UI is not
  blocked; `UninstallerProcess::wait` reports the exit status afterwards, and
  the caller re-checks installation presence to decide between "still installed"
  and "folder gone".

### Iced interface

`silo-iced/src/removal.rs` holds the off-thread task wrappers; `app.rs` owns the
state machine. The options dialog lists all three operations, each with a
separate confirmation modal; results arrive as messages tagged with the game id,
so a stale result for another game is ignored. Permanent deletion streams
progress into the dialog and only removes the metadata after the filesystem
result is complete. A failed or partial deletion keeps both the entry and the
dialog and shows the service's exact error.

The modal stack now closes back to browsing only on success, restores focus
otherwise, and the removal dialogs join the existing Tab/arrow containment.

Keyboard parity was added beyond the original specification: holding **Delete**
for the same shared `DELETE_HOLD` (900 ms) opens the options, driven by frame
ticks, and releasing early cancels. `ConfirmDelete` requires the completed hold,
so Enter or a synthetic key cannot delete without the gesture. This also gives
the walkthrough a real input path, because no physical controller is attached.

### Tauri integration

`delete_game` now calls the shared `remove_from_library`; `delete_game_folder`
plans and deletes through the shared service and logs a partial failure with the
real counts; `uninstaller.rs` is a thin adapter that spawns and returns instead of
waiting. The old duplicated path helpers and their tests were deleted and
replaced with two adapter tests asserting the Tauri commands reach the shared
services. The Tauri IPC signatures are unchanged.

### SaveGuard preservation

Backups live under the data root, which is a protected root and is refused as a
deletion target; nothing inside the target can therefore be a backup. The
platform suite asserts that a backup archive survives both permanent deletion
and library removal, and the walkthrough checks the archive bytes after the
deletion.

### Tests

- `silo-core::removal`: 21 tests — path normalisation, component containment,
  case-insensitivity, protected roots, generic leaves, drive roots, shared
  ancestors/descendants, app-data refusal, executable containment, plans and
  error messages.
- `silo-platform::removal`: 20 tests — fixture uninstaller compiled at test time
  (arguments stay empty, exit codes 0 and 3 are reported), junction-inside-target
  removal, junction-target refusal, stale identity, permission failure,
  cancellation, partial reports, backup preservation, idempotent library removal.
- `silo-iced`: 123 unit tests, including the new removal flow: options open only
  after a hold, a quick tap cancels, separate confirmations, success returns to
  browsing, partial failure keeps the entry, stale results are ignored, and both
  keyboard and controller holds share one duration.
- Tauri: 210 unit tests plus the integration suites; two adapter tests replace
  the deleted local policy tests.
- Workspace totals and exit codes are in the verification table below.

### Walkthrough (2026-11-23, Windows, isolated fixtures)

`.verify/verify-game-removal.ps1` builds two harmless games outside
`SILO_DATA_DIR`, plus a real SaveGuard ZIP and a neighbouring folder. It then:

1. enters details with Right, holds Delete for 1.4 s and captures the options
   dialog;
2. selects "Delete game folder", reviews the plan (game, canonical target,
   2 files / 35 B, "SaveGuard backups kept outside the folder") and confirms;
3. verifies the folder is gone, the neighbour and the backup archive survive, and
   `games.json` holds only the other game;
4. opens the remaining game, holds Delete, chooses "Remove from SILO" and
   confirms; verifies the installation and its data still exist and the library
   is empty;
5. hashes the real `%APPDATA%\com.silo.launcher\games.json` before and after and
   requires it to be unchanged.

Result: `REMOVAL_WALKTHROUGH_OK`. Screenshots 43–47 were inspected: all four
options, Cancel and the hint strip are fully visible, the target path is shown in
readable form, the confirmation names the exact folder, and the post-delete
screen returns to browsing with the surviving game. An earlier capture pass
showed the fourth option and Cancel clipped by the window edge; the card's
maximum height was reduced to 560 px (its body already scrolls) and the pass was
repeated.

### Limits

- Uninstaller discovery is still folder-based and name-filtered; Windows
  registry uninstall strings are not read. This preserves the shipped behaviour
  and the "no arguments" contract.
- The final launch is by pathname after identity verification, not by the held
  handle, and the last root removal is also pathname-based after an identity
  recheck. Both narrow but do not eliminate races inside a trusted game folder.
- Deletion is cancellable in the service, but the native UI keeps the
  confirmation busy until the operation finishes; there is no mid-delete cancel
  control yet.
- A partial deletion leaves the library entry in place and reports the files
  that remain; it does not attempt a rollback.
- No physical controller was available, so the controller hold is covered by
  synthetic-event tests; the keyboard hold was exercised in the real app.
- Junction/symlink and identity behaviour is tested on Windows only; the Unix
  path uses device/inode but has no walkthrough.

### Verification (2026-11-23, Windows)

| Command | Result |
| --- | --- |
| `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` | exit 0 |
| `cargo clippy -p silo-core -p silo-platform -p silo-iced --all-targets -- -D warnings` | exit 0 |
| `cargo check --workspace` | exit 0 |
| `cargo build --workspace` | exit 0 |
| `cargo test --workspace` | exit 0: Tauri 210 lib (1 ignored) + 5 + 4 + 5; `silo-core` 119 + 6; `silo-platform` 70 + 3; `silo-iced` 123 + 11 |
| `npm test` | exit 0: 45 passed, 0 failed |
| `.verify/verify-game-removal.ps1` | `REMOVAL_WALKTHROUGH_OK` |

Rust 1.88 remains a CI-only check; it is not installed on this machine.

## Native settings, game discovery and external integrations (Queue Item 4)

Queue Item 4 is the native application's independence for configuration, library
scanning and the metadata integration. It is recorded subphase by subphase; each
entry states what actually runs, not only which interface exists.

### Phase A — Settings and configuration

Audit: `settings.json` has exactly five fields (`sgdbApiKey`,
`checkUpdatesOnLaunch`, `showGameTitles`, `gamingModeReleaseWebview`,
`closeBehaviour`). No accent-colour, backup-count, library-path or controller
setting exists in the file, so no such control was invented.
`gamingModeReleaseWebview` is written by the Tauri migration only and stays
unexposed.

Shared model (`silo-core::settings`): the `Settings` struct, camelCase
serialisation, defaults, `normalize`/`validate`, `SettingsError`, a 256-character
API-key limit, and BOM-tolerant parsing. All writes go through
`update_settings`/`update_settings_waiting`, which take the data-directory write
lock and copy only the fields the caller names; a concurrent write to an
unexposed field survives. `silo-core::persistence::parse_json` is BOM-tolerant
too, so a settings file saved by a Windows editor still loads.

Iced: `Route::Settings` with Library/Discovery/Window/Artwork/Updates sections,
row and section navigation (arrows), Enter to change, Ctrl+S to save, Esc to
discard and return. The close policy is applied by intercepting
`window::close_requests`: Ask every time pushes the Close SILO? modal
(Minimise/Exit/Cancel), Minimise to tray calls `window::minimize`, Exit exits.

Walkthrough: `.verify/verify-settings.ps1` passes `SETTINGS_WALKTHROUGH_OK`
against an isolated `SILO_DATA_DIR` (save preserves the key and an unexposed
field, minimise keeps the process alive, Ask every time shows the dialog, Exit
closes). Screenshots were inspected at 1000×620 physical pixels (125% DPI).

### Phase B — Discovery and library scanning

Audit: folder scanning, `discovery.json` decisions, duplicate suppression and
the Steam/Epic/GOG importers live in `src-tauri/src/discovery.rs`,
`commands.rs` and `library_import.rs`.

Extracted to `silo-core::discovery`: the decision file (version, enabled,
folders, decisions), candidate identity (install folder + exe name), path
normalisation, launcher-self exclusion, duplicate filtering, pending decisions
and `import_candidates`, which adds selected candidates under the library lock
and never creates a second record for the same executable or name. 14 tests.

Extracted to `silo-platform::discovery`: the single folder scanner (`walkdir`,
500 KB minimum, blacklist, layout names, scoring) and `scan_candidates`, which
turns a scan into candidates. 8 tests. The Tauri commands now delegate to these
services, so there is exactly one scanner.

Iced: the Settings → Discovery section lists the stored switch, registered
folders, a typed folder field (validate + register), Scan now, the scan's
candidates with per-game include/exclude, Add selected games, and folder
removal. Scans and imports run in `Task::perform`, never on the UI thread; a
scan only writes pending decisions, and an import goes through
`import_candidates`, then the library is re-read and the artwork refresh runs.
Duplicate and already-imported games are reported, not silently added.

Limits: the Steam, Epic and GOG launcher importers are still Tauri-only; the
Iced discovery works from registered folders. There is no native folder-picker
dialog, so a folder is typed (the archive dialogs already work the same way).

### Phase C — Metadata and artwork

Audit: `src-tauri/src/metadata.rs` holds the Steam store search, the
SteamGridDB picker, automatic artwork, failure cooldowns and progress events.

Extracted to `silo-core::metadata`: the SGDB models (`SgdbGame`, `SgdbArt`,
`SgdbArtPage`), the typo/diacritic-tolerant similarity score, search ordering,
art-page and game-list parsing, art-kind validation, confident-title matching,
static-image selection, extension and artwork file naming. 9 tests.

Extracted to `silo-platform::metadata`: a blocking, pooled `SteamGridDb` client
(search, art pages, key validation, bounded download) and `store_artwork`, which
writes into the wallpapers folder under the same names the desktop application
uses. The blocking client is deliberate: Iced calls it from `Task::perform`,
Tauri from `spawn_blocking`, so neither frontend needs its own async runtime.
The API key is only ever placed in an `Authorization` header and is never part
of an error message or log line. 5 tests, including loopback fixtures for
success, rejection and pagination.

Tauri: `sgdb_search_games`, `sgdb_art` and `validate_sgdb_key` now call the
shared client; automatic artwork and the preview path use the shared parsing
and selection rules. `cargo test -p silo` passes.

The Iced artwork cache is intact and unchanged in behaviour: a bounded
(128 MiB) LRU over decoded RGBA, keyed by path and file fingerprint, so a
replaced image is decoded again rather than served stale, and an image larger
than the budget is never cached. Decoding honours the wallpaper/logo dimension
limits.

Not implemented: the native Iced artwork picker interface. The shared service
that would back it (search → choose game → list `heroes`/`logos` → download →
`store_artwork`) exists and is tested, but no Iced screen calls it yet, so
Phase C's interface requirement is **not** complete.

### Phase D — Updater and native integration

Window integration is native: close interception and the three close
behaviours above, minimise, and the existing window sizing/positioning code.
Logging continues through the shared paths.

Updater: the Tauri configuration's release feed is
`https://github.com/antnjhn/SILO/releases/latest/download/latest.json` and its
`pubkey` is empty. There is no signing key, no signature in the feed, and no
verification code. A native updater therefore cannot verify authenticity, and
installing an unverified downloaded binary is not acceptable. The required
infrastructure is documented instead of worked around:

1. generate a signing key pair and keep the private key in the release pipeline;
2. sign every release artifact and publish the signature in `latest.json`;
3. embed only the public key in the application;
4. implement check → download → verify → user consent → replace, with an
   integrity re-check before the binary is started.

Until then the Iced application exposes the "Check for updates on launch"
preference and states that the native updater is not installed; it never
downloads or runs an update.

### Tests and verification (2026-11-24, Windows)

- `cargo test -p silo-core discovery` — 11 passed.
- `cargo test -p silo-core metadata` — 9 passed.
- `cargo test -p silo-platform metadata` — 5 passed.
- `cargo test -p silo` — 217 passed, 1 ignored, plus the integration suites.
- `cargo test -p silo-iced` — 139 library tests and 11 integration tests.
- `cargo clippy -p silo-core -p silo-platform -p silo-iced --all-targets -- -D warnings` — clean.
- `cargo fmt -p silo-core -p silo-platform -p silo-iced --check` — clean.

Not run in this pass: a live Tauri walkthrough of the metadata picker (it needs
a real API key and network), a live Iced discovery scan against a real game
folder (fixtures only), and any update installation.

### Remaining Tauri dependencies

Launcher import (Steam/Epic/GOG), automatic artwork sweeps and their progress
events, the Tauri updater plugin, tray/notifications, and the renderer itself.
None of them is used by the Iced application.

## Outstanding issues

1. `src-tauri/Cargo.lock` still exists inside the member directory. Cargo ignores
   it now that the workspace root owns `Cargo.lock`; it should be removed in a
   cleanup commit rather than left to confuse readers.
2. The Tauri benchmark script and its baseline artifact must be recreated and
   re-measured before any comparison. Do not reuse the handoff's numbers as
   though they were measured here.
3. Rust 1.88.0 is not installed locally, so the MSRV check is CI-only for now.
4. Controller input is implemented (gilrs 0.11.2) but has **not** been exercised
   on physical hardware: no pad was attached to this machine. The synthetic
   mapping, repeat, dead-zone and hold tests pass; a real walkthrough is still
   owed.
5. `cargo clippy -p silo -- -D warnings` is red on six pre-existing lints (see
   Verification). Either fix them in a dedicated lint commit or drop `-D` for
   that package; do not fold them into migration work.
6. The macOS/Linux side of the existing CI job is untouched and still checks
   only the Tauri package; `silo-iced` is Windows-only in CI for now.

## Milestones

- [x] Recover the real state of the working tree and record the discrepancy.
- [x] Restore a root workspace with the Tauri app still building.
- [x] Centralise application-data paths behind `SILO_DATA_DIR` with tests that
      provably execute.
- [x] Stand up an independently buildable, runnable Iced shell with a real
      action/state architecture.
- [ ] Rebuild the Tauri benchmark harness and re-record the baseline.
- [ ] Rust 1.88 compatibility job and clippy in CI.
- [x] Extract path/service boundaries from `commands.rs` (`silo_core` seeding):
      game model, schema and migrations, paths, read-only repository.
- [x] Read `games.json` in `silo-iced` and render actual artwork.
- [x] Action dock, artwork LRU cache, statistics, details layer, resize support.
- [x] gilrs controller input mapped onto the shared `UiAction` vocabulary.
- [x] Centralised navigation, modal stack, focus restoration and the action
      availability boundary.
- [x] Extract `silo-platform`; make game launching operational in both
      applications through one launch plan and one spawn path.
- [x] Shared persistence in `silo-core` (locked `LibraryStore`, atomic backend,
      session journal/history/recovery, settings), Iced session persistence,
      Favourite and basic Edit.
- [x] SaveGuard in shared services; native backup, archive listing and
      confirmation-gated restore in Iced.
- [x] Full-library ZIP export/import through shared services, including the
      actual SaveGuard archives, with native Iced Transfer dialogs.
- [x] Native three-way game removal (remove from SILO, vendor uninstaller,
      permanent folder deletion) through shared core/platform services, with a
      verified Windows walkthrough.
- [ ] Accent sampled from artwork; Settings route and its screen.
- [ ] Gaming-mode lifecycle redesign for a native window beyond
      minimise-and-restore.
- [ ] Iced benchmark against the same 12-game / 24-artwork fixture.

## Next steps

1. Add the CI jobs described below and remove the stale member lockfile.
2. Migrate the remaining whole-document Tauri writers (snapshot restore, import,
   artwork) to locked read-modify-writes where they can conflict with a native
   edit; add a simultaneous-process stress test.
3. **Next queue item:** Queue Item 4, which may start now that removal is
   implemented, verified and documented.
4. Extend the Iced Edit dialog with artwork/font/colour pickers once a native
   picker exists, and add controller text entry or a documented keyboard-only
   path for the whole modal.
5. Physical controller walkthrough, including launching from the dock.

## UI parity milestone (Tauri reference vs native Iced)

The audit treats the running Tauri build (`target/debug/silo.exe`) as the source of
truth. Both applications were run from the same working tree, against the isolated
single-game fixture `.verify/ui-parity/data-single` (`SILO_DATA_DIR`), at 1536×864 /
125% scaling, and captured with `.verify/ui-parity/capture.ps1`.
Full measurements, root causes and remaining gaps: [`ui-parity-matrix.md`](ui-parity-matrix.md).
Screenshots: `.verify/ui-parity/{tauri,iced}` and downscaled comparisons in
`.verify/ui-parity/comparisons`.

Corrected in `silo-iced`:

- Window: 1280×720 logical, fullscreen, undecorated — the same surface the Tauri
  configuration produces, instead of a smaller windowed frame with an OS title bar.
- Background: every stack layer is pinned to the viewport, which removes the
  `ContentFit::Cover` over-zoom caused by `Fill` inside a `Stack`; the wallpaper is
  dimmed against the black backdrop to approximate `#bg-overlay`.
- Typography: Inter 400/500/600 and JetBrains Mono 500 bundled (`silo-iced/assets/fonts`,
  converted from the renderer's WOFF2) and registered, with Inter as the default.
- Statistics: 27px/500 values, mono labels, 8px label gap, 56px column gap.
- Dock: one 56px `--surface-1` bar with a 14px radius, 44px content-width buttons at
  10px radius, semibold labels, `--surface-3` hover and the accent focus fill.

Still different (documented, not claimed as parity): the reference's CSS gradient
falloff, the top navigation icon row and the dock's SVG icons (no SVG widget in the
Iced stack), label letter-spacing, and dialog screens that were not re-captured in
this pass. Controller verification remains synthetic only: no physical controller is
attached to this machine.

## Statistics page port (third pass)

`src/renderer/js/stats.js` and the `.stats-*` rules in `src/renderer/style.css` are
now implemented natively, in `silo-iced/src/stats.rs` (state, day buckets, ranges,
figures, reader) and `view::stats_screen` (layout).

- `Route::Statistics` is a full page, reachable from the fourth top-navigation icon
  (`nav-stats.png`, which the reference already ships). Home, Statistics, Import and
  Settings are now all drawn; the earlier note that Statistics was omitted is
  superseded.
- Overall view: TOTAL PLAYTIME / TOTAL SESSIONS / GAMES PLAYED / DAYS ACTIVE cards,
  a Playtime-per-Day chart, a Sessions-per-Day chart and the eight-game Most Played
  ranking with proportional tracks and tracked-time figures.
- Game view: the playtime-ordered game list (210px column), the selected game's
  three cards, both charts scoped to that game, and the eight most recent sessions
  with lower-bound markers for uncertain durations.
- Charts use the reference's own WEEK/MONTH ranges (defaulting to WEEK when the week
  has activity, otherwise MONTH) and its day buckets, with the played-day sliver and
  the 1/5 label interval from `renderChartBars`. They are drawn as Iced bars rather
  than an SVG `path`: the Iced stack has no SVG widget and the canvas backend is not
  part of this build.
- Input: Left/Right switch views, Up/Down walk the game list, Back/Esc returns to
  the library — the same priority order as the other routes.
- Data: `sessions.json` is read through `silo_core::session::read_history` on a
  background task; an unreadable file is reported instead of being shown as an
  empty history.

Checks run for this pass: `cargo test -p silo-iced` (145 unit + 11 integration,
including 5 new statistics tests), `cargo build -p silo-iced`,
`cargo clippy -p silo-iced --all-targets -- -D warnings` and
`cargo fmt -p silo-iced --check`. The page has not been captured or viewed on
screen yet, so its visual result is unverified.
