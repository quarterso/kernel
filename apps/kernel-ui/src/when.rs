//! Times as a person reads them, in their own time zone.

use chrono::{DateTime, Datelike, Local, NaiveDate};

/// "Today 14:03", "Yesterday 09:10", "Dec 11, 14:03", "Dec 11 2025, 14:03". An unreadable time is given as it is.
pub fn label(rfc3339: &str) -> String {
    match DateTime::parse_from_rfc3339(rfc3339) {
        Ok(t) => {
            let t = t.with_timezone(&Local);
            format!("{}{}", day(t.date_naive(), Local::now().date_naive()), t.format("%H:%M"))
        }
        Err(_) => rfc3339.to_string(),
    }
}

/// Was this within the last `seconds`? A time that cannot be read, or one in the future, is not.
pub fn is_fresh(rfc3339: &str, seconds: i64) -> bool {
    DateTime::parse_from_rfc3339(rfc3339).is_ok_and(|t| (0..=seconds).contains(&Local::now().signed_duration_since(t).num_seconds()))
}

/// "just now", "5 min", "3 h", "2 days" since a time in milliseconds.
pub fn ago_ms(ms: u64) -> String {
    let s = (Local::now().timestamp_millis() - ms as i64).max(0) / 1000;
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h", s / 3600),
        86400..172800 => "1 day".into(),
        _ => format!("{} days", s / 86400),
    }
}

pub fn now_clock() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

fn day(d: NaiveDate, today: NaiveDate) -> String {
    if d == today {
        "Today ".into()
    } else if Some(d) == today.pred_opt() {
        "Yesterday ".into()
    } else if d.year() == today.year() {
        d.format("%b %-d, ").to_string()
    } else {
        d.format("%b %-d %Y, ").to_string()
    }
}

/// Commits a day for the last `weeks` weeks, the oldest first; each week runs from Monday. `None` is a day to come.
pub fn calendar(times: &[i64], weeks: usize) -> Vec<[Option<u16>; 7]> {
    let local = |s: &i64| DateTime::from_timestamp(*s, 0).map(|t| t.with_timezone(&Local).date_naive());
    squares(&times.iter().filter_map(local).collect::<Vec<_>>(), Local::now().date_naive(), weeks)
}

fn squares(days: &[NaiveDate], today: NaiveDate, weeks: usize) -> Vec<[Option<u16>; 7]> {
    let weekday = today.weekday().num_days_from_monday() as i64;
    let mut out = vec![[Some(0u16); 7]; weeks];
    if let Some(last) = out.last_mut() {
        last.iter_mut().skip(weekday as usize + 1).for_each(|d| *d = None);
    }
    let first = today - chrono::Duration::days(weekday + 7 * (weeks as i64 - 1));
    for d in days {
        let at = (*d - first).num_days();
        if let Some(Some(n)) = usize::try_from(at).ok().and_then(|at| out.get_mut(at / 7)?.get_mut(at % 7)) {
            *n = n.saturating_add(1);
        }
    }
    out
}

/// How many of these times were in the last `days` days.
pub fn within(times: &[i64], days: i64) -> usize {
    let now = Local::now().timestamp();
    times.iter().filter(|t| (0..days * 86400).contains(&(now - **t))).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_like_a_person_says_them() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let today = d(2026, 1, 1);
        assert_eq!(day(today, today), "Today ");
        assert_eq!(day(d(2025, 12, 31), today), "Yesterday ");
        assert_eq!(day(d(2025, 12, 11), today), "Dec 11 2025, ");
        assert_eq!(day(d(2026, 3, 4), d(2026, 5, 1)), "Mar 4, ");
        assert_eq!(label("soon"), "soon");
    }

    #[test]
    fn commits_stand_on_their_day() {
        let d = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        // 2026-12-09 is a Wednesday.
        let s = squares(&[d(12, 9), d(12, 9), d(11, 30), d(11, 29), d(12, 10)], d(12, 9), 2);
        assert_eq!(s[1], [Some(0), Some(0), Some(2), None, None, None, None]);
        assert_eq!(s[0][0], Some(1), "the Monday before; the Sunday before that is out of the picture");
        assert_eq!(s.iter().flatten().flatten().sum::<u16>(), 3);
    }
}
