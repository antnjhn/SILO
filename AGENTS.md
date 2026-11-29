# SILO — working notes for agents

SILO is a controller-first game launcher. It is mid-migration from a Tauri +
WebView application to a native Rust application. Read
`docs/native-migration-audit.md` (what exists and what is missing) and
`docs/native-architecture.md` (how the pieces fit) before changing anything.

## The tree

| Path | What it is | Touch it? |
| --- | --- | --- |
| `src-tauri/` | the shipping Tauri 2 application (67 commands) | reference only unless a task says otherwise |
| `src/renderer/` | its HTML/CSS/ES-module UI | reference only |
| `silo-core/` | domain + on-disk formats, no OS or UI | shared; keep Tauri-free |
| `silo-platform/` | OS layer: processes, files, locks, archives | shared; keep Tauri- and Slint-free |
| `silo-iced/` | the native Iced reference shell | keep building; do not delete |
| `apps/silo-desktop/` | the native Slint shell | this is the migration target |
| `docs/` | migration records and architecture | update with real results |

## Non-negotiables

- **Do not delete the Tauri application or the Iced shell.** They are the
  reference implementations until the Slint shell passes feature parity. No
  destructive Git operations.
- **Do not change `games.json`, `settings.json`, `sessions.json`,
  `gaming-session.json`, the SaveGuard archive names or the data root** without a
  backward-compatible migration. `silo-core` tests pin the literal JSON.
- The Slint shell is **read-only** on user data. It reads `games.json` through
  `silo_core::repository` and never writes it.
- **No WebView.** No HTML, CSS, JavaScript, Tauri, Dioxus, npm or Node in the
  native path. `.slint` markup is the only UI declaration.
- Business rules live in `silo-core`. OS calls live in `silo-platform`. A scene
  never touches a file or a process; a view model never spawns anything either.

## Rust

- Edition 2021, MSRV **1.88** (Slint and Iced both require it). `rust-toolchain`
  selects stable.
- Run before finishing: `cargo fmt -p <crate>`, `cargo clippy -p <crate>
  --all-targets -- -D warnings`, `cargo test -p <crate>`.
- Tests belong next to the rule they cover. Anything with a decision (navigation,
  availability, name parsing, path resolution) needs a test with no window and no
  device.

## Slint

- Scenes: `apps/silo-desktop/ui/`. `build.rs` compiles them; a syntax error fails
  `cargo check`.
- Bind with explicit geometry derived from `root.width`/`root.height`. Do not put
  `Fill` inside `Stack`: it measures against infinity and draws off-screen.
- Bindings inside a nested conditional block lose the root scope. Bind in the
  window's own scope and toggle with `visible:` instead.
- `root` refers to the enclosing component; in an instantiation in another file it
  is the importing component. Keep imported components' inputs explicit.
- Do not name a property `enabled` — it is a built-in element property.
- Motion is `animate <property> { duration; easing; }`. There is no spring.

## Verification

```bash
cargo test -p silo-desktop                        # state, input, formatting
SLINT_BACKEND=winit-software \
  SILO_DATA_DIR="$PWD/.verify/fixture" \
  SILO_SNAPSHOT="$PWD/.verify/run/shot.png" \
  SILO_SNAPSHOT_DETAILS=1 \
  ./target/debug/silo-desktop.exe                 # renders one frame to PNG
```

The software backend is required for capture: the GL backend reads back a blank
(or alpha-0) buffer. Review the PNG itself — a compiled scene is not a verified
scene.

`npm test` covers the legacy renderer and must stay green while it ships.

## Data directories

`%APPDATA%\com.silo.launcher` is the real root. `SILO_DATA_DIR` overrides it for
fixtures and captures. Never point a test at the real root, and never delete the
contents of either.
