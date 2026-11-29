//! Small display helpers for library values.
//!
//! The Tauri frontend renders playtime as hours and minutes ("0h 0m") and the
//! last-played date as a short date ("Never" when there is none). The native
//! frontend keeps those shapes so the two interfaces read the same.

/// Playtime as `Xh Ym`. Hours are not capped: a long library shows `142h 5m`.
/// A short, human-readable archive size (1024-based).
pub fn bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GB {
        format!("{:.1} GB", bytes / GB)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes / MB)
    } else if bytes >= KB {
        format!("{:.0} KB", bytes / KB)
    } else {
        format!("{} B", bytes as u64)
    }
}

pub fn playtime(minutes: u32) -> String {
    format!("{}h {}m", minutes / 60, minutes % 60)
}

/// The last-played date, shortened to `D Mon YYYY`, or `Never`.
///
/// Timestamps are stored as ISO 8601 (`2026-11-20T21:12:00Z`). Only the date is
/// shown; an unparseable timestamp is displayed as-is rather than hidden, so a
/// hand-edited library does not silently lose information.
pub fn last_played(timestamp: Option<&str>) -> String {
    let Some(timestamp) = timestamp.map(str::trim).filter(|value| !value.is_empty()) else {
        return "Never".to_string();
    };

    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];

    let date = timestamp.get(0..10).unwrap_or(timestamp);
    let mut parts = date.split('-');
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else {
        return timestamp.to_string();
    };

    let (Ok(month), Ok(day)) = (month.parse::<usize>(), day.parse::<u32>()) else {
        return timestamp.to_string();
    };
    let Some(name) = month.checked_sub(1).and_then(|index| MONTHS.get(index)) else {
        return timestamp.to_string();
    };
    if year.len() != 4 || !year.chars().all(|c| c.is_ascii_digit()) {
        return timestamp.to_string();
    }

    format!("{day} {name} {year}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playtime_shows_hours_and_minutes() {
        assert_eq!(playtime(0), "0h 0m");
        assert_eq!(playtime(59), "0h 59m");
        assert_eq!(playtime(60), "1h 0m");
        assert_eq!(playtime(1234), "20h 34m");
        assert_eq!(playtime(60 * 100), "100h 0m");
    }

    #[test]
    fn last_played_is_a_short_date_or_never() {
        assert_eq!(last_played(None), "Never");
        assert_eq!(last_played(Some("")), "Never");
        assert_eq!(last_played(Some("2026-11-20T21:12:00Z")), "20 Nov 2026");
        assert_eq!(last_played(Some("2025-03-04T18:00:00Z")), "4 Mar 2025");
    }

    #[test]
    fn an_unexpected_timestamp_is_shown_not_swallowed() {
        assert_eq!(last_played(Some("yesterday")), "yesterday");
        assert_eq!(
            last_played(Some("2026-13-01T00:00:00Z")),
            "2026-13-01T00:00:00Z"
        );
    }
}
