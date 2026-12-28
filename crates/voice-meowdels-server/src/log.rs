//! UTC timestamps and the lines written to standard error.

use std::io::Write;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Write one line to standard error, ignoring a closed or failed stream.
pub(crate) fn write(line: &str) {
    drop(writeln!(std::io::stderr().lock(), "{line}"));
}

/// The current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
pub(crate) fn now() -> String {
    stamp(SystemTime::now())
}

pub(crate) fn stamp(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let (year, month, day) = civil(days);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let doe_year = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * doe_year + doe_year / 4 - doe_year / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (doe_year + era * 400 + i64::from(month <= 2), month, day)
}

pub(crate) fn started(port: u16) -> String {
    format!("{} listening on 127.0.0.1:{port}", now())
}

pub(crate) fn success(at: Instant, seconds: f64, speech: bool) -> String {
    let took = at.elapsed().as_millis();
    let speech = if speech { "yes" } else { "no" };
    format!(
        "{} audio={seconds:.3}s took={took}ms speech={speech}",
        now()
    )
}

pub(crate) fn failed(kind: &str) -> String {
    format!("{} failed={kind}", now())
}
