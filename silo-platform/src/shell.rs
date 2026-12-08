//! Opening the user's browser and their file manager.
//!
//! The reference's `open_external_url` and `open_logs_folder` commands did
//! exactly this, and the Settings page's About rows are just those two calls.
//! Only `http`/`https` links are accepted so a row can never hand the shell a
//! `file:` or `cmd:` URL, which is the same rule the Tauri command enforced.

use std::path::Path;
use std::process::Command;

/// Whether a string may be opened as a web link.
pub fn is_web_url(url: &str) -> bool {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://"))
        && !url.contains(char::is_whitespace)
}

/// Open a web link in the user's default browser.
pub fn open_url(url: &str) -> Result<(), String> {
    let target = url.trim();
    if !is_web_url(target) {
        return Err("Only web links can be opened.".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        // rundll32's protocol handler passes the URL through untouched, so a
        // query string with `&` is not split the way `cmd /C start` would.
        Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", target])
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Show a folder in the user's file manager.
pub fn open_folder(folder: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe")
            .arg(folder)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Command::new("xdg-open")
            .arg(folder)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_links_are_accepted() {
        assert!(is_web_url("https://github.com/antnjhn/SILO/releases"));
        assert!(is_web_url("http://example.com/"));
        assert!(!is_web_url("file:///C:/Windows/system32"));
        assert!(!is_web_url("cmd:calc"));
        assert!(!is_web_url("  "));
        assert!(!is_web_url("https://example.com/a b"));
    }

    #[test]
    fn a_refused_link_never_reaches_the_shell() {
        assert!(open_url("file:///C:/Windows/system32").is_err());
        assert!(open_url("calc.exe").is_err());
    }
}
