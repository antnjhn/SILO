//! A launch session's start, observation and end.
//!
//! A session is identified by the process identity of the game that was
//! pinned — PID plus creation time — and it ends exactly once. The state itself
//! is pure: give [`Session::observe`] a [`ProcessStatus`] and it says whether the
//! game is still running, has ended (with a report), or can no longer be
//! observed. That is what makes the same transitions testable with synthetic
//! statuses, without starting anything.
//!
//! [`SessionLedger`] is the single record of what SILO launched and what it has
//! already counted, so a duplicated lifecycle event (a repeated exit
//! observation, a retried poll) cannot create a second session or add playtime
//! twice.

use std::time::{Duration, Instant, SystemTime};

use crate::process::{reopen_persisted, ProcessIdentity, ProcessStatus, UnknownReason};

/// How often a running session is observed. Cheap enough to leave to the host:
/// a zero-timeout wait on a retained-or-reopened handle.
pub const POLL_INTERVAL: Duration = Duration::from_millis(2500);

/// A finished session, ready to be shown or committed by an adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionReport {
    pub identity: ProcessIdentity,
    pub started_at: SystemTime,
    pub ended_at: SystemTime,
    pub elapsed_secs: u64,
    pub exit_code: Option<u32>,
}

impl SessionReport {
    /// Playtime in whole minutes, rounded up, so a 20-second session is still
    /// recorded rather than silently discarded — the same rule the Tauri
    /// command layer uses for its aggregate.
    pub fn playtime_minutes(&self) -> u32 {
        if self.elapsed_secs == 0 {
            0
        } else {
            self.elapsed_secs.div_ceil(60).min(u32::MAX as u64) as u32
        }
    }
}

/// What one observation of a session means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionObservation {
    /// Still running; keep observing.
    Running,
    /// The game definitely exited; this is the session's one report.
    Ended(SessionReport),
    /// The process can no longer be observed. This is **not** reported as a
    /// session end, because SILO cannot prove the game stopped.
    Uncertain(UnknownReason),
}

/// One running session.
///
/// `Session` is a value: cloning it copies the identity and the start instant,
/// which lets a result carry it without holding a handle. Observation reopens
/// the process and re-verifies the creation time, so a reused PID is never
/// mistaken for the game.
#[derive(Clone, Debug)]
pub struct Session {
    identity: ProcessIdentity,
    started_at: SystemTime,
    started: Instant,
}

impl Session {
    /// Start the clock for a process SILO has just pinned.
    pub fn begin(identity: ProcessIdentity) -> Self {
        Self {
            identity,
            started_at: SystemTime::now(),
            started: Instant::now(),
        }
    }

    pub fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    pub fn started_at(&self) -> SystemTime {
        self.started_at
    }

    pub fn elapsed_secs(&self) -> u64 {
        self.started.elapsed().as_secs()
    }

    /// Observe the process this session belongs to.
    pub fn poll(&self) -> ProcessStatus {
        reopen_persisted(self.identity.pid, self.identity.creation_filetime).0
    }

    /// Interpret an observation.
    ///
    /// This is the whole session state machine: running sessions stay running,
    /// a definite exit produces the report, and anything else is uncertain. An
    /// unknown status never fabricates an end.
    pub fn observe(&self, status: ProcessStatus) -> SessionObservation {
        match status {
            ProcessStatus::Running => SessionObservation::Running,
            ProcessStatus::Exited => SessionObservation::Ended(self.report()),
            ProcessStatus::Unknown(reason) => SessionObservation::Uncertain(reason),
        }
    }

    fn report(&self) -> SessionReport {
        let (_, tracked) = reopen_persisted(self.identity.pid, self.identity.creation_filetime);
        SessionReport {
            identity: self.identity.clone(),
            started_at: self.started_at,
            ended_at: SystemTime::now(),
            elapsed_secs: self.elapsed_secs(),
            exit_code: tracked.and_then(|process| process.exit_code().ok().flatten()),
        }
    }
}

/// The authoritative list of sessions SILO started.
///
/// One ledger belongs to one application. `begin` refuses a second session for
/// the same identity, and `end` only accepts a report for a session that is
/// still active, so duplicate lifecycle events cannot create duplicate records.
#[derive(Debug, Default)]
pub struct SessionLedger {
    active: Option<ProcessIdentity>,
    completed: Vec<ProcessIdentity>,
    records: Vec<SessionReport>,
}

impl SessionLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that a session started. Returns false when this process is already
    /// the active session or has already been recorded.
    pub fn begin(&mut self, identity: &ProcessIdentity) -> bool {
        if self.is_active(identity) || self.completed.iter().any(|done| same(done, identity)) {
            return false;
        }
        self.active = Some(identity.clone());
        true
    }

    /// Record a finished session. Returns the report exactly once; a duplicate or
    /// foreign report is refused and changes nothing.
    pub fn end(&mut self, report: SessionReport) -> Option<SessionReport> {
        let active = self.active.as_ref()?;
        if !same(active, &report.identity) {
            return None;
        }
        self.active = None;
        self.completed.push(report.identity.clone());
        self.records.push(report.clone());
        Some(report)
    }

    /// Drop an active session that could not be followed. No record is created,
    /// so an uncertain session is never mistaken for playtime.
    pub fn abandon(&mut self) -> Option<ProcessIdentity> {
        self.active.take()
    }

    pub fn is_active(&self, identity: &ProcessIdentity) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| same(active, identity))
    }

    pub fn active(&self) -> Option<&ProcessIdentity> {
        self.active.as_ref()
    }

    pub fn records(&self) -> &[SessionReport] {
        &self.records
    }

    pub fn total_playtime_minutes(&self) -> u32 {
        self.records
            .iter()
            .map(SessionReport::playtime_minutes)
            .sum()
    }
}

fn same(left: &ProcessIdentity, right: &ProcessIdentity) -> bool {
    left.pid == right.pid && left.creation_filetime == right.creation_filetime
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(pid: u32) -> ProcessIdentity {
        ProcessIdentity {
            pid,
            creation_filetime: 7,
            executable: None,
        }
    }

    fn report(pid: u32, elapsed_secs: u64) -> SessionReport {
        SessionReport {
            identity: identity(pid),
            started_at: SystemTime::UNIX_EPOCH,
            ended_at: SystemTime::UNIX_EPOCH,
            elapsed_secs,
            exit_code: Some(0),
        }
    }

    #[test]
    fn playtime_rounds_up_so_a_short_session_still_counts() {
        assert_eq!(report(1, 0).playtime_minutes(), 0);
        assert_eq!(report(1, 1).playtime_minutes(), 1);
        assert_eq!(report(1, 60).playtime_minutes(), 1);
        assert_eq!(report(1, 61).playtime_minutes(), 2);
        assert_eq!(report(1, 3600).playtime_minutes(), 60);
    }

    #[test]
    fn a_session_starts_once_and_ends_once() {
        let mut ledger = SessionLedger::new();
        assert!(ledger.begin(&identity(10)));
        assert!(
            !ledger.begin(&identity(10)),
            "a duplicated start must not create a second session"
        );
        assert!(ledger.active().is_some());

        let first = ledger.end(report(10, 125)).expect("the session ends once");
        assert_eq!(first.elapsed_secs, 125);
        assert!(
            ledger.end(report(10, 125)).is_none(),
            "a duplicated exit must not record playtime twice"
        );
        assert!(
            !ledger.begin(&identity(10)),
            "a completed session stays ended"
        );

        assert_eq!(ledger.records().len(), 1);
        assert_eq!(ledger.total_playtime_minutes(), 3);
        assert!(ledger.active().is_none());
    }

    #[test]
    fn a_report_for_another_process_is_refused() {
        let mut ledger = SessionLedger::new();
        assert!(ledger.begin(&identity(10)));
        assert!(ledger.end(report(11, 30)).is_none());
        assert!(ledger.active().is_some(), "the real session is untouched");
        assert!(ledger.records().is_empty());
    }

    #[test]
    fn an_abandoned_session_records_no_playtime() {
        let mut ledger = SessionLedger::new();
        assert!(ledger.begin(&identity(10)));
        assert_eq!(ledger.abandon(), Some(identity(10)));
        assert!(ledger.records().is_empty());
        assert!(ledger.active().is_none());
    }

    #[test]
    fn synthetic_lifecycle_events_drive_the_session_machine() {
        let session = Session::begin(identity(42));
        assert_eq!(
            session.observe(ProcessStatus::Running),
            SessionObservation::Running
        );

        match session.observe(ProcessStatus::Exited) {
            SessionObservation::Ended(report) => {
                assert_eq!(report.identity.pid, 42);
                assert_eq!(report.identity.creation_filetime, 7);
            }
            other => panic!("expected an ended session, got {other:?}"),
        }

        assert_eq!(
            session.observe(ProcessStatus::Unknown(UnknownReason::AccessOrQueryFailure)),
            SessionObservation::Uncertain(UnknownReason::AccessOrQueryFailure),
            "an unobservable process is never reported as an exit"
        );
    }
}
