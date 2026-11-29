//! Real Windows process work, against a harmless short-lived system process.
//!
//! Nothing here launches a game or touches a user's installation: the fixture is
//! `cmd.exe` running `exit`, which the OS starts and reaps immediately.

#![cfg(windows)]

use std::ffi::OsString;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use silo_core::launch::LaunchTarget;
use silo_platform::launch::{launch, LaunchError};
use silo_platform::process::ProcessStatus;
use silo_platform::session::{Session, SessionLedger, SessionObservation};

fn cmd() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = PathBuf::from(root).join("System32").join("cmd.exe");
    path.is_file().then_some(path)
}

fn plan(exe: PathBuf) -> silo_core::launch::LaunchPlan {
    silo_core::launch::LaunchPlan::from_executable("fixture-game", exe, LaunchTarget::Auto).unwrap()
}

#[test]
fn a_launched_process_is_identified_and_its_exit_is_observed() {
    let Some(cmd) = cmd() else {
        return;
    };
    let plan = plan(cmd).with_arguments([OsString::from("/C"), OsString::from("exit 3")]);

    let identity = launch(&plan, false).expect("cmd.exe must start");
    assert!(identity.pid > 0, "a PID must be reported");
    assert!(
        identity.creation_filetime > 0,
        "the creation time is what makes this identity stable"
    );
    assert!(
        identity
            .executable
            .as_deref()
            .is_some_and(|path| path.to_lowercase().ends_with("cmd.exe")),
        "the identity names the executable: {:?}",
        identity.executable
    );

    let session = Session::begin(identity);
    let deadline = Instant::now() + Duration::from_secs(15);
    let observation = loop {
        match session.observe(session.poll()) {
            SessionObservation::Running if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            observation => break observation,
        }
    };

    match observation {
        SessionObservation::Ended(report) => {
            assert_eq!(report.identity.pid, session.identity().pid);
            assert!(report.elapsed_secs < 15);
        }
        other => panic!("expected the process to end, got {other:?}"),
    }
}

#[test]
fn a_failed_process_creation_is_an_error_not_a_session() {
    let Some(_) = cmd() else {
        return;
    };
    // A real file that is not an executable: CreateProcessW refuses it. This is
    // the "invalid launch configuration" case rather than a missing path.
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    let plan = plan(manifest);

    assert!(
        matches!(launch(&plan, false), Err(LaunchError::Spawn(_))),
        "a non-executable file must fail to spawn"
    );
}

#[test]
fn the_ledger_refuses_a_duplicate_session_for_one_process() {
    let Some(cmd) = cmd() else {
        return;
    };
    let plan = plan(cmd).with_arguments([OsString::from("/C"), OsString::from("exit 0")]);
    let identity = launch(&plan, false).expect("cmd.exe must start");

    let mut ledger = SessionLedger::new();
    assert!(ledger.begin(&identity));
    assert!(
        !ledger.begin(&identity),
        "the same process may not start two sessions"
    );

    // Wait for the real exit, then end exactly once.
    let session = Session::begin(identity.clone());
    let deadline = Instant::now() + Duration::from_secs(15);
    let report = loop {
        match session.observe(session.poll()) {
            SessionObservation::Ended(report) => break report,
            SessionObservation::Running if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(50));
            }
            other => panic!("expected a definite exit, got {other:?}"),
        }
    };

    assert!(ledger.end(report.clone()).is_some());
    assert!(ledger.end(report).is_none(), "a second end is a duplicate");
    assert_eq!(ledger.records().len(), 1);
    assert!(matches!(
        Session::begin(identity.clone()).poll(),
        ProcessStatus::Exited | ProcessStatus::Unknown(_)
    ));
}
