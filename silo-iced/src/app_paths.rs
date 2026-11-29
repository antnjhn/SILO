//! Where SILO keeps its data, resolved for the native frontend.
//!
//! `silo_core` owns the layout and the `SILO_DATA_DIR` override; this module only
//! answers "what is the platform default?" — the same answer Tauri gives through
//! its own path API, which is why `silo_core::paths::APP_IDENTIFIER` is guarded
//! against `tauri.conf.json` by a test in the Tauri crate.

use std::path::PathBuf;

/// The default application-data directory for this platform.
///
/// On Windows this is `%APPDATA%\<identifier>`, which is where the Tauri
/// application has always stored the library.
pub fn default_data_root() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(silo_core::paths::APP_IDENTIFIER)
}

/// The data root for this process: `SILO_DATA_DIR` when set, else the platform
/// default. The native frontend and the Tauri application therefore always agree.
pub fn data_root() -> PathBuf {
    silo_core::paths::resolve(default_data_root())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_root_ends_with_the_shared_identifier() {
        let root = default_data_root();
        assert!(
            root.ends_with(silo_core::paths::APP_IDENTIFIER),
            "{root:?} must end with the identifier both frontends use"
        );
    }

    #[test]
    fn an_override_replaces_the_platform_default() {
        let default = default_data_root();
        let isolated = PathBuf::from(r"D:\fixtures\silo");

        assert_eq!(
            silo_core::paths::resolve_with(default.clone(), None),
            default
        );
        assert_eq!(
            silo_core::paths::resolve_with(default, Some(isolated.clone())),
            isolated
        );
    }
}
