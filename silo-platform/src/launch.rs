//! Starting an executable, and nothing else.
//!
//! The Windows adapter creates exactly one process with the plan's executable,
//! working directory and arguments, and retains the handle that proves which
//! process it is. It knows nothing about the library, the UI, Tauri or Iced —
//! those hand it a [`LaunchPlan`] and receive an identity.
//!
//! Elevation is preserved from the shipping launcher: when `CreateProcessW`
//! reports `ERROR_ELEVATION_REQUIRED` and elevation was requested, the launch is
//! retried through `ShellExecuteExW` with the `runas` verb, which shows the
//! normal UAC prompt.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use silo_core::launch::LaunchPlan;

use crate::process::{ProcessIdentity, UnknownReason};

/// The result of a direct spawn, before any identity policy is applied.
#[derive(Debug)]
pub enum DirectSpawnOutcome {
    Tracked(crate::process::TrackedProcess),
    LaunchedButTrackingUncertain {
        pid: Option<u32>,
        reason: UnknownReason,
    },
}

#[derive(Debug)]
pub enum DirectSpawnError {
    Unsupported,
    Spawn(std::io::Error),
}

/// Why a planned launch did not produce a trackable process.
///
/// Every variant means the interface must **not** report success: either nothing
/// started, or something started that SILO cannot follow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchError {
    /// The plan could not be used at all.
    InvalidPlan(String),
    /// The executable is not a file that exists.
    ExecutableMissing(String),
    /// The directory the game should run in does not exist.
    InvalidWorkingDirectory(String),
    /// A process was created but could not be identified, so its lifetime cannot
    /// be followed.
    TrackingUncertain(String),
    /// `CreateProcessW` (or the elevation retry) failed.
    Spawn(String),
    /// Process creation is not implemented on this platform.
    Unsupported,
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::InvalidPlan(reason) => write!(formatter, "Invalid launch: {reason}"),
            LaunchError::ExecutableMissing(path) => {
                write!(formatter, "The game executable was not found: {path}")
            }
            LaunchError::InvalidWorkingDirectory(path) => write!(
                formatter,
                "The game's installation folder does not exist: {path}"
            ),
            LaunchError::TrackingUncertain(reason) => write!(
                formatter,
                "The game started, but SILO could not identify its process ({reason}), so this session cannot be tracked."
            ),
            LaunchError::Spawn(reason) => write!(formatter, "The game could not be started: {reason}"),
            LaunchError::Unsupported => {
                formatter.write_str("Starting games is not implemented on this platform.")
            }
        }
    }
}

impl std::error::Error for LaunchError {}

/// Starts `plan` and returns the identity of the process it created.
///
/// Validation happens before anything is created: a missing executable or a
/// vanished install folder becomes a named error rather than a numeric
/// `CreateProcessW` failure.
pub fn launch(plan: &LaunchPlan, elevate: bool) -> Result<ProcessIdentity, LaunchError> {
    if !plan.executable.is_file() {
        return Err(LaunchError::ExecutableMissing(plan.display_executable()));
    }
    if !plan.working_directory.is_dir() {
        return Err(LaunchError::InvalidWorkingDirectory(
            plan.working_directory.to_string_lossy().into_owned(),
        ));
    }
    match spawn_plan(plan, elevate) {
        Ok(DirectSpawnOutcome::Tracked(process)) => Ok(process.identity),
        Ok(DirectSpawnOutcome::LaunchedButTrackingUncertain { pid, reason }) => {
            Err(LaunchError::TrackingUncertain(match pid {
                Some(pid) => format!("pid {pid}: {reason:?}"),
                None => format!("{reason:?}"),
            }))
        }
        Err(DirectSpawnError::Unsupported) => Err(LaunchError::Unsupported),
        Err(DirectSpawnError::Spawn(error)) => Err(LaunchError::Spawn(error.to_string())),
    }
}

/// Starts exactly what `plan` describes.
///
/// This is the shared execution point: the Tauri command layer and the native
/// launcher both call it, so arguments, quoting and working directory cannot
/// drift between the two applications.
pub fn spawn_plan(
    plan: &LaunchPlan,
    elevate: bool,
) -> Result<DirectSpawnOutcome, DirectSpawnError> {
    spawn_direct_game(
        &plan.executable,
        &plan.working_directory,
        &plan.arguments,
        elevate,
    )
}

/// Starts the actual executable directly.
///
/// When `elevate` is true and `CreateProcessW` returns `ERROR_ELEVATION_REQUIRED`,
/// the launch is retried via `ShellExecuteExW` with the `runas` verb, which
/// triggers a UAC consent prompt. If the user accepts, the elevated process is
/// tracked.
#[cfg(windows)]
pub fn spawn_direct_game(
    executable: &Path,
    cwd: &Path,
    args: &[OsString],
    elevate: bool,
) -> Result<DirectSpawnOutcome, DirectSpawnError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        CreateProcessW, CREATE_NO_WINDOW, HIGH_PRIORITY_CLASS, PROCESS_INFORMATION, STARTUPINFOW,
    };

    let mut app: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let command_line = make_windows_command_line(executable.as_os_str(), args);
    let mut command_line: Vec<u16> = command_line.encode_wide().chain(Some(0)).collect();
    let mut dir: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // CREATE_NO_WINDOW suppresses console creation; HIGH_PRIORITY_CLASS preserves
    // legacy /HIGH at process creation, before the primary thread is resumed by
    // CreateProcessW.
    let result = unsafe {
        CreateProcessW(
            windows::core::PCWSTR(app.as_mut_ptr()),
            windows::core::PWSTR(command_line.as_mut_ptr()),
            None,
            None,
            false,
            CREATE_NO_WINDOW | HIGH_PRIORITY_CLASS,
            None,
            windows::core::PCWSTR(dir.as_mut_ptr()),
            &startup,
            &mut info,
        )
    };
    if let Err(error) = result {
        // ERROR_ELEVATION_REQUIRED: the executable demands administrator rights.
        // CreateProcessW cannot elevate, so retry via ShellExecuteExW with the
        // "runas" verb, which triggers a UAC consent prompt. If the user accepts,
        // the process launches elevated and we can track its handle.
        if elevate && error.code().0 as u32 == 0x800702E4 {
            return spawn_with_elevation(executable, cwd);
        }
        return Err(DirectSpawnError::Spawn(error.into()));
    }
    // The process handle comes from PROCESS_INFORMATION and ownership transfers
    // to TrackedProcess.
    let tracked =
        crate::process::TrackedProcess::from_owned_handle(info.dwProcessId, info.hProcess);
    // SAFETY: CreateProcessW returned a valid primary-thread handle; it is not retained.
    let _ = unsafe { CloseHandle(info.hThread) };
    match tracked {
        Ok(process) => Ok(DirectSpawnOutcome::Tracked(process)),
        Err(crate::process::ProcessStatus::Unknown(reason)) => {
            Ok(DirectSpawnOutcome::LaunchedButTrackingUncertain {
                pid: Some(info.dwProcessId),
                reason,
            })
        }
        Err(_) => Ok(DirectSpawnOutcome::LaunchedButTrackingUncertain {
            pid: Some(info.dwProcessId),
            reason: UnknownReason::AccessOrQueryFailure,
        }),
    }
}

#[cfg(windows)]
fn spawn_with_elevation(
    executable: &Path,
    cwd: &Path,
) -> Result<DirectSpawnOutcome, DirectSpawnError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::GetProcessId;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let file: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let dir: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let verb: Vec<u16> = "runas".encode_utf16().chain(Some(0)).collect();

    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = windows::core::PCWSTR(verb.as_ptr());
    info.lpFile = windows::core::PCWSTR(file.as_ptr());
    info.lpParameters = windows::core::PCWSTR::null();
    info.lpDirectory = windows::core::PCWSTR(dir.as_ptr());
    info.nShow = SW_SHOWNORMAL.0;

    let result = unsafe { ShellExecuteExW(&mut info) };
    if result.is_err() {
        return Err(DirectSpawnError::Spawn(std::io::Error::last_os_error()));
    }

    if info.hProcess == HANDLE::default() {
        return Err(DirectSpawnError::Spawn(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "elevated process handle missing",
        )));
    }
    let h_process = info.hProcess;
    let pid = unsafe { GetProcessId(h_process) };
    let tracked = crate::process::TrackedProcess::from_owned_handle(pid, h_process);
    match tracked {
        Ok(process) => Ok(DirectSpawnOutcome::Tracked(process)),
        Err(crate::process::ProcessStatus::Unknown(reason)) => {
            Ok(DirectSpawnOutcome::LaunchedButTrackingUncertain {
                pid: Some(pid),
                reason,
            })
        }
        Err(_) => Ok(DirectSpawnOutcome::LaunchedButTrackingUncertain {
            pid: Some(pid),
            reason: UnknownReason::AccessOrQueryFailure,
        }),
    }
}

/// Quotes one argument the way `CommandLineToArgvW` and the C runtime expect.
#[cfg(windows)]
fn make_windows_command_line(executable: &OsStr, args: &[OsString]) -> OsString {
    use std::os::windows::ffi::OsStringExt;
    let mut encoded = Vec::new();
    for value in std::iter::once(executable).chain(args.iter().map(OsStr::new)) {
        if !encoded.is_empty() {
            encoded.push(b' ' as u16);
        }
        encoded.extend(quote_windows_argument(value));
    }
    OsString::from_wide(&encoded)
}

#[cfg(windows)]
fn quote_windows_argument(value: &OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let chars: Vec<u16> = value.encode_wide().collect();
    if !chars.is_empty()
        && !chars
            .iter()
            .any(|c| matches!(*c, 0x20 | 0x09 | 0x0b | 0x0c | 0x22))
    {
        return chars;
    }
    let mut out = vec![b'"' as u16];
    let mut slashes = 0;
    for ch in chars {
        if ch == b'\\' as u16 {
            slashes += 1;
        } else if ch == b'"' as u16 {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2 + 1));
            out.push(ch);
            slashes = 0;
        } else {
            out.extend(std::iter::repeat_n(b'\\' as u16, slashes));
            out.push(ch);
            slashes = 0;
        }
    }
    out.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
    out.push(b'"' as u16);
    out
}

#[cfg(not(windows))]
pub fn spawn_direct_game(
    _executable: &Path,
    _cwd: &Path,
    _args: &[OsString],
    _elevate: bool,
) -> Result<DirectSpawnOutcome, DirectSpawnError> {
    Err(DirectSpawnError::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[cfg(windows)]
    #[test]
    fn windows_argument_quoting_preserves_spaces_quotes_and_trailing_slashes() {
        use std::os::windows::ffi::OsStrExt;
        let args = [
            OsStr::new("two words"),
            OsStr::new("embedded\"quote"),
            OsStr::new("末尾 路径\\"),
        ];
        let line = make_windows_command_line(
            OsStr::new("C:\\Program Files\\路径\\game.exe"),
            &args.iter().map(|s| s.to_os_string()).collect::<Vec<_>>(),
        );
        let actual = line.encode_wide().collect::<Vec<_>>();
        let expected = "\"C:\\Program Files\\路径\\game.exe\" \"two words\" \"embedded\\\"quote\" \"末尾 路径\\\\\"";
        assert_eq!(actual, expected.encode_utf16().collect::<Vec<_>>());
    }

    #[test]
    fn a_missing_executable_is_named_before_any_process_is_created() {
        let plan = LaunchPlan::from_executable(
            "g1",
            PathBuf::from("C:/SILO-does-not-exist/game.exe"),
            silo_core::launch::LaunchTarget::Auto,
        )
        .unwrap();

        assert_eq!(
            launch(&plan, false),
            Err(LaunchError::ExecutableMissing(
                "C:/SILO-does-not-exist/game.exe".to_string()
            ))
        );
        assert!(launch(&plan, false)
            .unwrap_err()
            .to_string()
            .contains("was not found"));
    }

    #[test]
    fn a_vanished_install_folder_is_named_as_such() {
        let temp = std::env::temp_dir().join(format!(
            "silo_platform_install_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp).unwrap();
        let executable = temp.join("game.exe");
        std::fs::write(&executable, b"not really an executable").unwrap();

        let mut plan =
            LaunchPlan::from_executable("g1", executable, silo_core::launch::LaunchTarget::Auto)
                .unwrap();
        plan.working_directory = temp.join("gone");
        assert!(matches!(
            launch(&plan, false),
            Err(LaunchError::InvalidWorkingDirectory(_))
        ));

        let _ = std::fs::remove_dir_all(&temp);
    }
}
