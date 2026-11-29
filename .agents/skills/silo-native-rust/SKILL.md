---
name: silo-native-rust
description: Port SILO functionality from the Tauri application to native Rust without changing on-disk formats. Use when moving a command, module or screen out of src-tauri, when deciding whether code belongs in silo-core or silo-platform, or when checking feature-parity status.
---

# Porting SILO to native Rust

## Where the logic goes

| Kind of work | Crate | Test style |
| --- | --- | --- |
| A decision (which exe to launch, which backups to keep, whether a folder is a save) | `silo-core` | pure unit tests, no I/O |
| A side effect (spawn, read, write, lock, archive) | `silo-platform` | integration test against a temp dir or a throwaway process |
| Screen state and projection | `apps/silo-desktop` | unit tests over `App::apply` |
| Presentation only | `ui/*.slint` | captured PNG |

If a function both decides and acts, split it: the decision goes to core, the
actor to platform. That split is why the two frontends cannot disagree.

## Porting a Tauri command

1. Find it in `src-tauri/src/commands.rs` (or `discovery.rs`, `metadata.rs`,
   `library_import.rs`, `settings.rs`, `uninstaller.rs`).
2. List what it takes from `AppHandle`: paths, window, emitter, plugin. Paths come
   from `silo_core::paths::DataPaths`; everything else is a platform service.
3. Move the rules to `silo-core` with the command's *historical strings* intact —
   error text is part of the UI.
4. Move the effect to `silo-platform`, taking resolved paths and returning a typed
   result.
5. Make the Tauri command delegate to the shared code. Both applications now run
   one implementation; the Tauri behaviour must not change.
6. Call it from the native shell through a service, never from a scene.
7. Add tests, then update the inventory row in
   `docs/native-migration-audit.md` with the real status.

## Data rules

- Never rename a JSON field, file or directory. `silo-core` tests compare literal
  JSON; a field rename fails them on purpose.
- Reading must not repair. `LibraryRepository` never writes `isInstalled` or
  rotates backups.
- Writes go through `LibraryStore` (typed `GamePatch`, one lock) or
  `write_atomic`; never `fs::write` over a document a user owns.
- Newer fields are tolerated (`#[serde(default)]`); a newer build must be able to
  read an older library and vice versa.

## Honesty rules

- An action with no service behind it says so. Never show a control as working
  when it cannot work.
- Do not claim parity from a compilation. Parity means the inventory row is
  verified by a test or a capture.
- Report what was not verified (no controller attached, no Linux build, screen not
  visually reviewed).
