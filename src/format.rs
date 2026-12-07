//! Number / size / date formatting helpers (ported from WinDirStat.Net).

use crate::bindings;
use std::time::{SystemTime, UNIX_EPOCH};

const SUFFIXES: [&str; 9] =
    ["B", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];

/// 100-ns intervals between 1601-01-01 and 1970-01-01.
const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;
/// Days between 1601-01-01 and 1970-01-01.
const DAYS_1601_TO_1970: i64 = 134_774;

/// Format a byte count using binary multiples (1024).
pub fn bytes(value: u64) -> String {
    if value < 1024 {
        return format!("{} B", value);
    }
    let mut number = value as f64;
    let mut order = 0usize;
    while number >= 1024.0 && order + 1 < SUFFIXES.len() {
        number /= 1024.0;
        order += 1;
    }
    format!("{:.1} {}", number, SUFFIXES[order])
}

/// Insert thousands separators into an integer.
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out =
        String::with_capacity(digits.len() + digits.len() / 3);
    let len = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Format a 0.0..=1.0 ratio as a percentage.
pub fn percent(ratio: f64) -> String {
    if !ratio.is_finite() {
        return "0.0%".to_string();
    }
    format!("{:.1}%", ratio * 100.0)
}

/// Format a modification timestamp as local time.
pub fn time(value: Option<SystemTime>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let Some(ticks) = to_filetime_ticks(value) else {
        return String::new();
    };

    let utc = bindings::FileTime {
        low: ticks as u32,
        high: (ticks >> 32) as u32,
    };
    let local = match bindings::to_local_filetime(utc) {
        Ok(local) => local,
        Err(_) => return String::new(),
    };

    let local_ticks = ((local.high as u64) << 32) | local.low as u64;
    format_local(local_ticks)
}

/// Convert a `SystemTime` to 100-ns intervals since 1601-01-01.
fn to_filetime_ticks(value: SystemTime) -> Option<u64> {
    match value.duration_since(UNIX_EPOCH) {
        Ok(delta) => Some(
            FILETIME_UNIX_EPOCH
                + delta.as_secs() * 10_000_000
                + u64::from(delta.subsec_nanos() / 100),
        ),
        Err(err) => {
            let delta = err.duration();
            let ticks = delta.as_secs() * 10_000_000
                + u64::from(delta.subsec_nanos() / 100);
            FILETIME_UNIX_EPOCH.checked_sub(ticks)
        }
    }
}

fn format_local(ticks: u64) -> String {
    let seconds = ticks / 10_000_000;
    let days = (seconds / 86_400) as i64 - DAYS_1601_TO_1970;
    let secs_of_day = (seconds % 86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        month,
        day,
        secs_of_day / 3_600,
        (secs_of_day % 3_600) / 60
    )
}

/// Convert days since 1970-01-01 to a calendar date (Howard Hinnant's
/// `civil_from_days` algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe =
        (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}
