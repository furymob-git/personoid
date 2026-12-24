//! Time is always an explicit Unix millisecond timestamp (`Millis`).

/// Unix milliseconds.
pub type Millis = i64;

pub const MILLIS_PER_MINUTE: i64 = 60_000;
pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;

/// Local hour as a float in `[0, 24)`.
pub fn local_hour(ts: Millis, utc_offset_minutes: i32) -> f32 {
    let local = ts + i64::from(utc_offset_minutes) * MILLIS_PER_MINUTE;
    local.rem_euclid(DAY_MS) as f32 / HOUR_MS as f32
}

/// Local day number since the Unix epoch.
pub fn local_day(ts: Millis, utc_offset_minutes: i32) -> i64 {
    let local = ts + i64::from(utc_offset_minutes) * MILLIS_PER_MINUTE;
    local.div_euclid(DAY_MS)
}

/// Weekday in local time, Monday = 0 … Sunday = 6.
pub fn local_weekday(ts: Millis, utc_offset_minutes: i32) -> u8 {
    // 1970-01-01 was a Thursday (index 3 when Monday is 0).
    ((local_day(ts, utc_offset_minutes) + 3).rem_euclid(7)) as u8
}

/// Midnight (local time) of the day containing `ts`.
pub fn start_of_local_day(ts: Millis, utc_offset_minutes: i32) -> Millis {
    let offset = i64::from(utc_offset_minutes) * MILLIS_PER_MINUTE;
    local_day(ts, utc_offset_minutes) * DAY_MS - offset
}

/// `HH:MM` in local time, for prompts and the console.
pub fn local_time_label(ts: Millis, utc_offset_minutes: i32) -> String {
    let local = ts + i64::from(utc_offset_minutes) * MILLIS_PER_MINUTE;
    let minute_of_day = local.rem_euclid(DAY_MS) / MILLIS_PER_MINUTE;
    format!("{:02}:{:02}", minute_of_day / 60, minute_of_day % 60)
}

/// Whether `hour` falls in the awake window `[wake, sleep)`, handling windows
/// that cross midnight.
pub fn is_awake(hour: f32, wake: f32, sleep: f32) -> bool {
    let hour = hour.rem_euclid(24.0);
    let wake = wake.rem_euclid(24.0);
    let sleep = sleep.rem_euclid(24.0);
    if wake < sleep {
        hour >= wake && hour < sleep
    } else {
        hour >= wake || hour < sleep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch_is_thursday() {
        assert_eq!(local_weekday(0, 0), 3);
        assert_eq!(local_time_label(0, 0), "00:00");
    }

    #[test]
    fn timezone_offset_shifts_hour() {
        // 23:00 UTC at UTC+2 is 01:00 next day.
        let ts = 23 * HOUR_MS;
        assert!((local_hour(ts, 120) - 1.0).abs() < 1e-4);
        assert_eq!(local_time_label(ts, 120), "01:00");
        assert_eq!(local_weekday(ts, 120), 4);
    }

    #[test]
    fn awake_window_handles_midnight() {
        assert!(is_awake(12.0, 7.0, 23.0));
        assert!(!is_awake(3.0, 7.0, 23.0));
        assert!(is_awake(1.0, 22.0, 6.0));
        assert!(!is_awake(12.0, 22.0, 6.0));
    }

    #[test]
    fn start_of_day_is_midnight_local() {
        let ts = DAY_MS + 5 * HOUR_MS; // 1970-01-02 05:00 UTC
        let start = start_of_local_day(ts, 120);
        assert_eq!(local_time_label(start, 120), "00:00");
        assert!(start <= ts && ts - start < DAY_MS);
    }
}
