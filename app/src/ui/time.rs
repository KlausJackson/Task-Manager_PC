//! Dates as people read them.

use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeZone};
use task_core::Millis;

pub const MINUTE: Millis = 60_000;
pub const HOUR: Millis = 60 * MINUTE;

pub fn now() -> Millis {
    Local::now().timestamp_millis()
}

/// Date and time as they are written into notes.
pub fn clock() -> (String, String) {
    let now = Local::now();
    (now.format("%Y-%m-%d").to_string(), now.format("%H:%M").to_string())
}

/// How far the clock on the wall is ahead of UTC.
pub fn offset() -> Millis {
    Local::now().offset().local_minus_utc() as Millis * 1000
}

pub fn local(ms: Millis) -> DateTime<Local> {
    Local.timestamp_millis_opt(ms).single().unwrap_or_default()
}

/// `None` for a time that is skipped when clocks change.
pub fn millis(time: NaiveDateTime) -> Option<Millis> {
    Local.from_local_datetime(&time).earliest().map(|time| time.timestamp_millis())
}

pub fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// A full hour of a day that is some days away.
pub fn at(days: u64, hour: u32) -> Millis {
    let day = today() + Days::new(days);
    day.and_hms_opt(hour, 0, 0).and_then(millis).unwrap_or_else(|| now() + days as Millis * 24 * HOUR)
}

/// "Today 17:00", "Tomorrow 09:00", "Mon, 28 Dec 09:00"
pub fn due(ms: Millis) -> String {
    let time = local(ms);
    let day = match (time.date_naive() - today()).num_days() {
        -1 => "Yesterday".into(),
        0 => "Today".into(),
        1 => "Tomorrow".into(),
        _ if time.year() == today().year() => time.format("%a, %-d %b").to_string(),
        _ => time.format("%-d %b %Y").to_string(),
    };
    format!("{day} {}", time.format("%H:%M"))
}

pub fn ago(ms: Millis) -> String {
    let count = |n: Millis, unit: &str| format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" });
    match (now() - ms) / MINUTE {
        ..1 => "Just now".into(),
        minutes @ 1..60 => count(minutes, "minute"),
        minutes @ 60..1440 => count(minutes / 60, "hour"),
        minutes @ 1440..10080 => count(minutes / 1440, "day"),
        _ => local(ms).format("%-d %b %Y").to_string(),
    }
}
