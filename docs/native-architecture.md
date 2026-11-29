# SILO — native architecture (Phase 2)

How the native application is put together, why the boundaries are where they are,
and what a new screen or service is expected to look like. This describes the
tree as it exists; it is not a wish list.

Last updated: 2026-11-29.

---

## 1. Layers

```text
apps/silo-desktop        Slint scenes + composition root + view model
        │  (calls services, reads state)
        ▼
silo-core                domain rules and on-disk formats. No OS calls, no UI.
silo-platform            OS integrations: processes, files, locks, archives.
        ▲
        │  (both frontends use these two)
        │
silo-iced                the reference native shell (kept, not deleted)
src-tauri                the shipping application (kept until parity)
```

Dependency rule, enforced by the crates themselves:

| Crate | May depend on | Must never depend on |
| --- | --- | --- |
| `silo-core` | serde, std | Tauri, Slint, Iced, Windows |
| `silo-platform` | `silo-core`, walkdir, `windows`, zip | Tauri, Slint, Iced |
| `apps/silo-desktop` | Slint, gilrs, `silo-core`, `silo-platform` | `src-tauri` |
| `silo-iced` | Iced, gilrs, `silo-core`, `silo-platform` | `src-tauri` |
| `src-tauri` | Tauri, `silo-core`, `silo-platform` | the native shells |

The two frontends never call each other. `silo-core` decides *what* should
happen; `silo-platform` performs *side effects*; the shell decides *what is on
screen*.

### Deviation from the proposed layout

The brief proposed `crates/silo-core`, `crates/silo-platform`, etc. They stay at
the repository root (`silo-core/`, `silo-platform/`, `silo-iced/`) because that
is where the existing workspace, CI jobs and `src-tauri` relative paths already
point. Moving them would rewrite every `path = "../silo-core"` for no functional
gain. New crates (`silo-library`, `silo-discovery`, `silo-saveguard`,
`silo-metadata`, `silo-controller`) will be created only when a module actually
needs to be shared by more than one frontend; splitting a crate before there is a
second consumer buys nothing but churn.

`apps/silo-desktop` is new and holds the Slint shell.

---

## 2. Application state

There is exactly one navigation state per window, and it is a plain Rust struct
(`apps/silo-desktop/src/app.rs`):

```rust
pub struct App {
    games: Vec<Game>,
    selected: usize,
    pub details: bool,
    pub dock: usize,        // 0..=5
    pub notice: String,
    pub warning: Option<String>,
}
```

Everything visible is derived from it. The scene holds no state of its own beyond
the focused index and a few presentation flags, so a redraw cannot disagree with
the model.

`App::apply(Action) -> Effect` is the only mutator for navigation. `Effect`
(`None` / `View` / `Selection`) tells the view how much work to do, which is what
keeps a dock move from re-decoding a wallpaper.

### Actions, not input events

```text
keyboard ─┐
pointer  ─┼─► Action ─► App::apply ─► Effect ─► View::sync ─► Slint properties
gamepad  ─┘
```

`Action` (`input.rs`) has one definition. The keyboard maps Slint key text to it;
the gamepad maps gilrs buttons to it. No scene and no view knows which device
produced a navigation step, so there is no possibility of two focus systems
drifting apart.

---

## 3. Threading

| Work | Thread | Rule |
| --- | --- | --- |
| Scene mutation | render thread | only `View::sync` touches properties |
| Gamepad polling | `silo-controller` OS thread | sends `Action`s over a channel |
| Channel drain | render thread, 16 ms `Timer` | `try_recv` only, never blocks |
| Artwork decode | render thread (Slint cache) | once per selection change |
| Future I/O (launch, backups, scans) | worker thread + `invoke_from_event_loop` | UI thread never awaits disk or network |

The device queue is never read on the render thread, and the render thread never
blocks on the device queue.

---

## 4. Rendering model

Slint compiles the scenes into the binary (`build.rs` → `slint-build`). There is
no markup, stylesheet or script at runtime, and a scene syntax error fails the
build rather than a browser console.

Layout is **explicit geometry**, not nested layout containers:

- the launcher is a cinematic composition aligned to the artwork, not a form;
- `Stack`/`Fill` measure children against unbounded space, which is how the Iced
  shell once drew past the window edge;
- every measurement derives from `root.width` / `root.height`, so 960×640 through
  1920×1080 stay inside the window.

The details column is placed with:

```slint
content-x: max(pad, min(pad + logo-w + 40px, width - dock-w - pad))
```

which keeps the 858px dock fully visible at 1280px instead of letting the Remove
tile hang off the edge.

### The dock

One `Rectangle` is the selection indicator for all six actions:

```slint
x: focus-index == 5 ? 724px : 4px + focus-index * 140px;
animate x { duration: 240ms; easing: ease-out; }
```

Draw order is chrome → fill → icons and labels, so the fill covers the focused
button's hairline and no second ring can appear. This is the native equivalent of
`js/dockfill.js`, which needed a spring integrator in the renderer.

---

## 5. Data compatibility

Unchanged and asserted by tests:

| Artifact | Shape | Owner |
| --- | --- | --- |
| `games.json` | `{schemaVersion:1, games:[…]}`, schema 0 still read | `silo-core::library` |
| `settings.json` | `silo-core::settings::Settings` | `silo-core` |
| `sessions.json` | history rows | `silo-core::session` |
| `gaming-session.json` | journal + checkpoints | `silo-core::session` |
| `wallpapers/<id>.<ext>`, `logo_<id>.<ext>` | artwork | resolved by `silo-core::repository` |
| `backups/<game>/*.zip` | SaveGuard archives | `silo-core`/`silo-platform::saveguard` |
| `saves/<game>/` | save archives | `silo-platform::saveguard` |
| `library-backups/` | rolling `games.json` copies | `src-tauri` (to move) |

Root: `%APPDATA%\com.silo.launcher` (`silo_core::paths::APP_IDENTIFIER`), with
`SILO_DATA_DIR` as the isolation override. The Slint shell is **read-only**; it
cannot corrupt a library because it never writes one.

---

## 6. Adding a screen

1. Add a component in `ui/screens/<name>.slint`, exporting only properties and
   callbacks (no file or process access).
2. Add the state it needs to `App` and the transitions to `App::apply`, with tests.
3. Add a `Route` variant if it is a page rather than a layer, and handle it in
   `back()`.
4. Extend `View::sync` to project the state into the new properties.
5. Capture it: `SILO_SNAPSHOT=out.png SILO_SNAPSHOT_DETAILS=1` with
   `SLINT_BACKEND=winit-software` and review the PNG.

A screen must not open a file, spawn a process or call `silo-platform`. It asks
the view model, which asks a service.

---

## 7. Platform limitations to document per release

| Area | Windows | Linux |
| --- | --- | --- |
| Storage atomicity + lock | `ReplaceFileW` / `LockFileEx` implemented | needs a `rename`/`flock` backend |
| Process identity | PID + creation time | needs `/proc` start time |
| Executable discovery | implemented | needs the ELF/AppImage rules |
| Uninstaller | registry + Win32 | package-manager specific |
| Frameless fullscreen | winit decorations off | WM-dependent; some compositors ignore it |
| Tray / single instance | pending (`tray-icon`, named mutex) | pending |

---

## 8. Verification strategy

| Level | Tool | What it proves |
| --- | --- | --- |
| Domain | `cargo test -p silo-core` | JSON compatibility, decisions |
| OS | `cargo test -p silo-platform` | real processes, atomic replace, locks |
| State | `cargo test -p silo-desktop` | navigation, availability, formatting, key mapping |
| Scene | `SILO_SNAPSHOT` + `winit-software` | the pixels the window actually draws |
| Parity | `docs/native-migration-audit.md` inventory | nothing silently dropped |

Screenshots are captured from the running scene (`Window::take_snapshot`), not
reconstructed, so a layout regression is visible in a diff.
