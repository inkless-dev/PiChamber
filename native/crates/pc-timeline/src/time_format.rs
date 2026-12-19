//! Message timestamps: `message/timeFormat.ts` (`formatTimestampForDisplay`)
//! and `lib/timeFormat.ts` (`formatTimeForPreference`), en-US.
//!
//! The crate has no clock or timezone database: the caller passes `now` and
//! the local UTC offset (minutes east of UTC) for that instant.

use pc_sync::Ms;

/// `TimeFormatPreference`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TimeFormat {
    /// Locale default (en-US: 12-hour).
    #[default]
    Auto,
    H12,
    H24,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Civil {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    days: i64,
}

fn civil(ms: Ms, offset_minutes: i32) -> Civil {
    let local = (ms / 1000.0).floor() as i64 + i64::from(offset_minutes) * 60;
    let days = local.div_euclid(86_400);
    let secs = local.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    Civil {
        year,
        month,
        day,
        hour: (secs / 3600) as u32,
        minute: ((secs % 3600) / 60) as u32,
        days,
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `formatTimeForPreference(date, pref)`: `2:05 PM` or `14:05`.
pub fn format_time(ms: Ms, offset_minutes: i32, pref: TimeFormat) -> String {
    if !ms.is_finite() {
        return String::new();
    }
    let c = civil(ms, offset_minutes);
    match pref {
        TimeFormat::H24 => format!("{:02}:{:02}", c.hour, c.minute),
        TimeFormat::Auto | TimeFormat::H12 => {
            let suffix = if c.hour < 12 { "AM" } else { "PM" };
            let hour = match c.hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{hour}:{:02} {suffix}", c.minute)
        }
    }
}

/// `formatTimestampForDisplay`: time today, `Yesterday 2:05 PM`,
/// `Mar 4, 2:05 PM`, or `Mar 4, 2023, 2:05 PM`.
pub fn format_timestamp(ms: Ms, now: Ms, offset_minutes: i32, pref: TimeFormat) -> String {
    if !ms.is_finite() || !now.is_finite() {
        return String::new();
    }
    let date = civil(ms, offset_minutes);
    let today = civil(now, offset_minutes);
    let time = format_time(ms, offset_minutes, pref);
    if date.days == today.days {
        return time;
    }
    if date.days == today.days - 1 {
        return format!("Yesterday {time}");
    }
    let day = format!("{} {}", MONTHS[(date.month - 1) as usize], date.day);
    if date.year == today.year {
        format!("{day}, {time}")
    } else {
        format!("{day}, {}, {time}", date.year)
    }
}
