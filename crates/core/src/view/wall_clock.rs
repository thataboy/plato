use chrono::{DateTime, FixedOffset, Local, Timelike};
use std::time::Duration;

pub(crate) fn now() -> DateTime<FixedOffset> {
    #[cfg(all(target_arch = "arm", target_env = "musl"))]
    {
        use chrono::Utc;
        use std::process::Command;
        use std::sync::Mutex;
        use std::time::{Duration, Instant};

        // The stock date utility and Chrono can interpret the Kindle timezone
        // file differently. Sample the clock with the stock implementation,
        // then keep advancing it from the system clock between samples.
        static STOCK_CLOCK: Mutex<Option<(Instant, FixedOffset)>> = Mutex::new(None);
        let mut clock = STOCK_CLOCK.lock().unwrap();
        if clock
            .as_ref()
            .is_none_or(|(sampled, _)| sampled.elapsed() >= Duration::from_secs(30))
        {
            if let Some(time) = Command::new("date")
                .arg("+%Y-%m-%dT%H:%M:%S%z")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
                .and_then(|text| DateTime::parse_from_str(text.trim(), "%Y-%m-%dT%H:%M:%S%z").ok())
            {
                // Use the reported wall time to retain any sub-minute offset
                // that the stock utility truncates when formatting %z.
                let seconds = time.naive_local().and_utc().timestamp() - Utc::now().timestamp();
                if let Some(offset) = i32::try_from(seconds).ok().and_then(FixedOffset::east_opt) {
                    *clock = Some((Instant::now(), offset));
                }
            }
        }
        if let Some((_, offset)) = *clock {
            return Utc::now().with_timezone(&offset);
        }
    }
    Local::now().fixed_offset()
}

/// How long to sleep so that a clock refresh lands just after the next minute change.
pub fn until_next_minute() -> Duration {
    until_next_minute_from(now())
}

fn until_next_minute_from(time: DateTime<FixedOffset>) -> Duration {
    let into_minute = Duration::new(time.second() as u64, time.nanosecond().min(999_999_999));
    // A little past the boundary, so the label read on wake-up shows the new minute.
    Duration::from_secs(60) - into_minute + Duration::from_millis(100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeps_until_just_after_the_next_minute() {
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap();
        assert_eq!(until_next_minute_from(at("2026-12-02T01:05:00+01:00")), Duration::from_millis(60_100));
        assert_eq!(until_next_minute_from(at("2026-12-02T01:05:45.5+01:00")), Duration::from_millis(14_600));
        assert_eq!(until_next_minute_from(at("2026-12-02T01:05:59.9+01:00")), Duration::from_millis(200));
    }
}
