//! Process identity and liveness, extracted to `silo-platform`.
//!
//! The implementation moved out of this file unchanged so the native launcher
//! shares it; the Tauri modules keep importing `crate::process_monitor::*` and
//! therefore keep their existing behaviour and call sites.

pub use silo_platform::process::*;
