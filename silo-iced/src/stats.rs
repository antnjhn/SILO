//! The native Statistics screen's state and off-thread reader.
//!
//! Ported from `src/renderer/js/stats.js`: the same two views (overall and
//! per-game), the same day buckets, the same week/month ranges and the same
//! figures. The history is read through `silo_core::session::read_history`, the
//! same file the Tauri application writes, so both frontends report the same
//! numbers.
//!
//! Nothing here writes. A read failure is shown as an error line instead of an
//! empty history, so a corrupt file is not mistaken for "no sessions yet".

use std::collections::BTreeSet;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Timelike};
use iced::Task;
use silo_core::{DataBackend, Game, HistoryRow};

use crate::app::Message;

/// The two views of the statistics page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsView {
    #[default]
    Overall,
    Games,
}

impl StatsView {
    pub fn label(self) -> &'static str {
        match self {
            StatsView::Overall => "Overall stats",
            StatsView::Games => "Game stats",
        }
    }
}

/// The range a chart covers. `stats.js` defaults each chart to a week when the
/// week has activity and to a month otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatsRange {
    #[default]
    Week,
    Month,
}

impl StatsRange {
    pub fn days(self) -> i64 {
        match self {
            StatsRange::Week => 7,
            StatsRange::Month => 30,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StatsRange::Week => "WEEK",
            StatsRange::Month => "MONTH",
        }
    }
}

/// Which chart a range toggle belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChartKind {
    Playtime,
    Sessions,
}

/// One day of the chart, exactly as `buildBuckets` produces it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket {
    pub day: NaiveDate,
    pub minutes: u32,
    pub count: u32,
}

/// Player-facing state. It is installed from a background read and never
/// touched by the view.
#[derive(Debug, Default)]
pub struct StatsState {
    pub view: StatsView,
    pub loading: bool,
    pub error: Option<String>,
    pub sessions: Vec<HistoryRow>,
    /// The game shown in the per-game view.
    pub selected_game: Option<String>,
    pub playtime_range: StatsRange,
    pub sessions_range: StatsRange,
}

impl StatsState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Install a completed read. The per-game selection is kept while it still
    /// exists and otherwise falls back to the first played game, like
    /// `renderStatsGames`.
    pub fn install(&mut self, sessions: Vec<HistoryRow>) {
        self.loading = false;
        self.error = None;
        self.sessions = sessions;
        let week = self.has_activity(None, StatsRange::Week);
        self.playtime_range = if week {
            StatsRange::Week
        } else {
            StatsRange::Month
        };
        self.sessions_range = self.playtime_range;
        if let Some(selected) = self.selected_game.clone()
            && self.sessions.iter().any(|row| row.game_id == selected)
        {
            return;
        }
        self.selected_game = None;
    }

    pub fn fail(&mut self, reason: String) {
        self.loading = false;
        self.error = Some(reason);
        self.sessions.clear();
    }

    /// The library ordered the way `renderStatsGames` orders it: playtime,
    /// then sessions, then name.
    pub fn ordered_games<'a>(&self, games: &'a [Game]) -> Vec<&'a Game> {
        let mut ordered: Vec<&Game> = games.iter().collect();
        ordered.sort_by(|left, right| {
            right
                .playtime_minutes
                .cmp(&left.playtime_minutes)
                .then(right.session_count.cmp(&left.session_count))
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
        });
        ordered
    }

    /// The game the per-game view shows, if the library still has one.
    pub fn detail_game<'a>(&self, games: &'a [Game]) -> Option<&'a Game> {
        let ordered = self.ordered_games(games);
        let selected = self
            .selected_game
            .as_deref()
            .and_then(|id| ordered.iter().copied().find(|game| game.id == id));
        selected.or_else(|| {
            ordered
                .iter()
                .copied()
                .find(|game| game.session_count > 0)
                .or_else(|| ordered.first().copied())
        })
    }

    pub fn buckets(&self, game_id: Option<&str>, range: StatsRange) -> Vec<Bucket> {
        buckets(&self.sessions, game_id, range.days(), today())
    }

    pub fn has_activity(&self, game_id: Option<&str>, range: StatsRange) -> bool {
        has_activity(&self.sessions, game_id, range.days(), today())
    }

    /// Every day with a session, used by the "Days active" card.
    pub fn active_days(&self) -> usize {
        active_day_count(&self.sessions, today())
    }
}

/// One message from the statistics screen or its reader.
#[derive(Debug, Clone)]
pub enum StatsMessage {
    Loaded(Result<Vec<HistoryRow>, String>),
    View(StatsView),
    Select(String),
    Range(ChartKind, StatsRange),
}

/// Read `sessions.json` off the UI thread.
pub fn load(backend: Arc<dyn DataBackend>) -> Task<Message> {
    Task::perform(
        async move { silo_core::session::read_history(&*backend).map_err(|error| error.to_string()) },
        |result| Message::Stats(StatsMessage::Loaded(result)),
    )
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// `buildBuckets`: one entry per day in the range, oldest first, with the
/// sessions of that local day summed into it.
pub fn buckets(
    sessions: &[HistoryRow],
    game_id: Option<&str>,
    days: i64,
    today: NaiveDate,
) -> Vec<Bucket> {
    let start = today - Duration::days(days - 1);
    let mut buckets: Vec<Bucket> = (0..days)
        .map(|offset| Bucket {
            day: start + Duration::days(offset),
            minutes: 0,
            count: 0,
        })
        .collect();

    for row in sessions {
        if game_id.is_some_and(|id| row.game_id != id) {
            continue;
        }
        let Some(started) = parse_session_date(&row.started_at) else {
            continue;
        };
        let day = started.date_naive();
        if day < start || day > today {
            continue;
        }
        let index = (day - start).num_days() as usize;
        if let Some(bucket) = buckets.get_mut(index) {
            bucket.minutes = bucket.minutes.saturating_add(row.minutes);
            bucket.count += 1;
        }
    }
    buckets
}

/// `hasActivityIn`: at least one session inside the range.
pub fn has_activity(
    sessions: &[HistoryRow],
    game_id: Option<&str>,
    days: i64,
    today: NaiveDate,
) -> bool {
    let start = today - Duration::days(days - 1);
    sessions.iter().any(|row| {
        if game_id.is_some_and(|id| row.game_id != id) {
            return false;
        }
        parse_session_date(&row.started_at)
            .is_some_and(|started| (start..=today).contains(&started.date_naive()))
    })
}

/// `activeDayCount`: the number of distinct local days with a session. The
/// reference counts only days up to today, so a clock that ran ahead cannot add
/// a day that has not happened yet.
pub fn active_day_count(sessions: &[HistoryRow], today: NaiveDate) -> usize {
    sessions
        .iter()
        .filter_map(|row| parse_session_date(&row.started_at).map(|date| date.date_naive()))
        .filter(|day| *day <= today)
        .collect::<BTreeSet<_>>()
        .len()
}

/// Parse the ISO timestamp `sessions.json` stores. Both the ISO form and the
/// older `YYYY-MM-DD HH:MM:SS` shape are accepted; an unparseable value is
/// skipped rather than counted on the wrong day.
pub fn parse_session_date(value: &str) -> Option<DateTime<Local>> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if let Ok(parsed) = DateTime::parse_from_rfc3339(value) {
        return Some(parsed.with_timezone(&Local));
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(value, format)
            && let Some(local) = Local.from_local_datetime(&naive).earliest()
        {
            return Some(local);
        }
    }
    None
}

const WEEKDAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `fmtTime`: "1h 5m" above an hour, "45m" below it, "0h 0m" for nothing.
pub fn compact_time(minutes: u32) -> String {
    if minutes == 0 {
        return "0h 0m".to_string();
    }
    let hours = minutes / 60;
    let minutes = minutes % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// `fmtTrackedTime`: an uncertain total is a lower bound and is shown as such.
pub fn tracked_time(minutes: u32, uncertain: u32) -> String {
    if uncertain == 0 {
        compact_time(minutes)
    } else {
        format!(
            "\u{2265} {}",
            compact_time(minutes.saturating_add(uncertain))
        )
    }
}

/// `fmtDayTitle`: "Mon, 24 Nov".
pub fn day_title(day: NaiveDate) -> String {
    format!(
        "{}, {} {}",
        WEEKDAYS[day.weekday().num_days_from_monday() as usize],
        day.day(),
        MONTHS[day.month0() as usize]
    )
}

/// `fmtAxisLabel`: the weekday for a week, the day number for a month.
pub fn axis_label(day: NaiveDate, range: StatsRange) -> String {
    match range {
        StatsRange::Week => WEEKDAYS[day.weekday().num_days_from_monday() as usize].to_string(),
        StatsRange::Month => day.day().to_string(),
    }
}

/// `fmtSessionWhen`: "24 Nov, 14:05" in local time.
pub fn session_when(value: &str) -> String {
    match parse_session_date(value) {
        Some(date) => format!(
            "{} {}, {:02}:{:02}",
            date.day(),
            MONTHS[date.month0() as usize],
            date.hour(),
            date.minute()
        ),
        None => value.to_string(),
    }
}

/// `fmtDate`: Just now / X min(s) ago / X hour(s) ago / Yesterday / Nd ago / Nw ago / "24 Nov".
pub fn relative_date(value: Option<&str>) -> String {
    relative_date_at(value, chrono::Local::now())
}

pub fn relative_date_at(value: Option<&str>, now: chrono::DateTime<chrono::Local>) -> String {
    let Some(value) = value else {
        return "Never".to_string();
    };
    let Some(date) = parse_session_date(value) else {
        return "Never".to_string();
    };
    let elapsed_secs = (now - date).num_seconds().max(0);
    let mins = elapsed_secs / 60;
    if mins < 1 {
        return "Just now".to_string();
    }
    if mins < 60 {
        return if mins == 1 {
            "1 min ago".to_string()
        } else {
            format!("{mins} mins ago")
        };
    }
    let hours = elapsed_secs / 3600;
    if hours < 24 {
        return if hours == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{hours} hours ago")
        };
    }
    let days = elapsed_secs / 86_400;
    if days == 1 {
        "Yesterday".to_string()
    } else if days < 7 {
        format!("{days}d ago")
    } else if days < 30 {
        format!("{}w ago", days / 7)
    } else {
        format!("{} {}", date.day(), MONTHS[date.month0() as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use silo_core::DurationKind;

    #[test]
    fn relative_date_formats_minutes_and_hours() {
        let now = chrono::Local::now();
        let ago = |secs: i64| (now - chrono::Duration::seconds(secs)).to_rfc3339();
        assert_eq!(relative_date_at(None, now), "Never");
        assert_eq!(relative_date_at(Some("bad"), now), "Never");
        assert_eq!(relative_date_at(Some(&ago(15)), now), "Just now");
        assert_eq!(relative_date_at(Some(&ago(60)), now), "1 min ago");
        assert_eq!(relative_date_at(Some(&ago(20 * 60)), now), "20 mins ago");
        assert_eq!(relative_date_at(Some(&ago(3600)), now), "1 hour ago");
        assert_eq!(relative_date_at(Some(&ago(5 * 3600)), now), "5 hours ago");
        assert_eq!(relative_date_at(Some(&ago(26 * 3600)), now), "Yesterday");
        assert_eq!(relative_date_at(Some(&ago(3 * 86_400)), now), "3d ago");
        assert_eq!(relative_date_at(Some(&ago(14 * 86_400)), now), "2w ago");
    }

    fn row(game_id: &str, started_at: &str, minutes: u32) -> HistoryRow {
        HistoryRow {
            session_id: None,
            game_id: game_id.to_string(),
            started_at: started_at.to_string(),
            minutes,
            duration_kind: DurationKind::Exact,
        }
    }

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).unwrap()
    }

    #[test]
    fn buckets_are_oldest_first_and_sized_to_the_range() {
        let today = date(2026, 11, 24);
        let week = buckets(&[], None, 7, today);
        assert_eq!(week.len(), 7);
        assert_eq!(week[0].day, date(2026, 11, 18));
        assert_eq!(week[6].day, today);
        assert!(week.iter().all(|bucket| bucket.count == 0));
    }

    #[test]
    fn sessions_land_on_their_local_day() {
        let today = date(2026, 11, 24);
        let rows = vec![
            row("a", "2026-11-24T10:00:00Z", 30),
            row("a", "2026-11-24T18:00:00Z", 15),
            row("b", "2026-11-23T09:00:00Z", 60),
            row("a", "2026-01-01T09:00:00Z", 999),
        ];
        let week = buckets(&rows, None, 7, today);
        assert_eq!(week[6].count, 2);
        assert_eq!(week[6].minutes, 45);
        assert_eq!(week[5].count, 1);
        // Outside the range.
        assert_eq!(week.iter().map(|bucket| bucket.minutes).sum::<u32>(), 105);

        let only_a = buckets(&rows, Some("a"), 7, today);
        assert_eq!(only_a[6].count, 2);
        assert_eq!(only_a[5].count, 0);
    }

    #[test]
    fn activity_and_active_days_follow_the_same_rows() {
        let today = date(2026, 11, 24);
        let rows = vec![
            row("a", "2026-11-24T10:00:00Z", 30),
            row("a", "2026-11-22T10:00:00Z", 30),
            row("a", "2026-11-22T12:00:00Z", 30),
        ];
        assert!(has_activity(&rows, None, 7, today));
        assert!(!has_activity(&rows, Some("b"), 7, today));
        assert_eq!(active_day_count(&rows, today), 2);
    }

    #[test]
    fn active_days_counts_each_local_day_once_and_stops_at_today() {
        let today = date(2026, 11, 24);
        let rows = vec![
            row("a", "2026-11-24T10:00:00Z", 30),
            row("a", "2026-11-24T18:00:00Z", 15),
            row("b", "2026-11-23T09:00:00Z", 60),
            // A timestamp ahead of today is not a day that has happened.
            row("a", "2026-11-26T09:00:00Z", 60),
            // Unreadable rows are skipped rather than counted on a guessed day.
            row("a", "yesterday", 10),
        ];
        assert_eq!(active_day_count(&rows, today), 2);
        assert_eq!(active_day_count(&rows, date(2026, 11, 26)), 3);
    }

    #[test]
    fn an_unparseable_timestamp_is_skipped_not_guessed() {
        assert_eq!(parse_session_date("yesterday"), None);
        assert_eq!(parse_session_date(""), None);
        assert_eq!(
            parse_session_date("2026-11-24T10:00:00Z").map(|date| date.date_naive()),
            Some(date(2026, 11, 24))
        );
        assert_eq!(
            parse_session_date("2026-11-24 10:00:00").map(|date| date.date_naive()),
            Some(date(2026, 11, 24))
        );
    }

    #[test]
    fn figures_use_the_renderers_own_shapes() {
        assert_eq!(compact_time(0), "0h 0m");
        assert_eq!(compact_time(45), "45m");
        assert_eq!(compact_time(125), "2h 5m");
        assert_eq!(tracked_time(60, 0), "1h 0m");
        assert_eq!(tracked_time(60, 30), "\u{2265} 1h 30m");
        assert_eq!(day_title(date(2026, 11, 24)), "Tue, 24 Nov");
        assert_eq!(axis_label(date(2026, 11, 24), StatsRange::Week), "Tue");
        assert_eq!(axis_label(date(2026, 11, 24), StatsRange::Month), "24");
    }
}
