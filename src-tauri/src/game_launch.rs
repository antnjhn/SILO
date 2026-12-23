//! Launch classification and the Windows spawn adapter.
//!
//! Both live in extracted crates now:
//!
//! * classification and planning are pure decisions in `silo_core::launch`;
//! * spawning and process identity are OS work in `silo_platform`.
//!
//! The Tauri command layer keeps importing this module, so the shipping launch
//! path still calls exactly the same rules it always did — the native launcher
//! simply calls them too.

pub use silo_core::launch::{
    classify_launch, find_target_descendant, LaunchClassification, LaunchInputs, LaunchTarget, ProcessCandidate,
    TargetExpectation,
};
pub use silo_platform::launch::{spawn_direct_game, DirectSpawnError, DirectSpawnOutcome};
