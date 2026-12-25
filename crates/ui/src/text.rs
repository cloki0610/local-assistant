//! How sizes, counts and dates are written.

use js_sys::Date;
use wasm_bindgen::JsValue;

pub fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

pub fn thousands(n: usize) -> String {
    if n < 1000 { n.to_string() } else { format!("{},{:03}", n / 1000, n % 1000) }
}

/// `1 skill`, `2 skills`.
pub fn count(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

/// Year, month from 0, and day.
type Day = (u32, u32, u32);

/// The day of a moment, in the phone's time zone.
pub fn day_of(ms: i64) -> String {
    let (day, _) = local(ms);
    let now = Date::now() as i64;
    day_name(day, local(now).0, local(now - 86_400_000).0)
}

/// The time if it was today, and the day otherwise.
pub fn time_or_day(ms: i64) -> String {
    let (day, time) = local(ms);
    if day == local(Date::now() as i64).0 { time } else { day_of(ms) }
}

fn local(ms: i64) -> (Day, String) {
    let d = Date::new(&JsValue::from_f64(ms as f64));
    let time = format!("{:02}:{:02}", d.get_hours(), d.get_minutes());
    ((d.get_full_year(), d.get_month(), d.get_date()), time)
}

fn day_name(day: Day, today: Day, yesterday: Day) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (year, month, date) = day;
    if day == today {
        "Today".into()
    } else if day == yesterday {
        "Yesterday".into()
    } else if year == today.0 {
        format!("{date} {}", MONTHS[month as usize])
    } else {
        format!("{date} {} {year}", MONTHS[month as usize])
    }
}

pub fn license(id: &str) -> &'static str {
    match id {
        "apache-2.0" => "Apache 2.0",
        "mit" => "MIT",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_days_read_well() {
        assert_eq!(thousands(4000), "4,000");
        assert_eq!(gigabytes(1_150_000_000), "1.1 GB");
        assert_eq!((license("mit"), license("llama3")), ("MIT", "Unknown"));
        assert_eq!(count(1, "tool"), "1 tool");
        assert_eq!(count(3, "tool"), "3 tools");
        let name = |day| day_name(day, (2026, 0, 1), (2025, 11, 31));
        assert_eq!(name((2026, 0, 1)), "Today");
        assert_eq!(name((2025, 11, 31)), "Yesterday");
        assert_eq!(name((2025, 11, 21)), "21 Dec 2025");
        assert_eq!(name((2026, 1, 3)), "3 Feb");
    }
}
