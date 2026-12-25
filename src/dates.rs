//! Just enough calendar for search dates and the daily limit. Everything is in UTC.

use std::time::{SystemTime, UNIX_EPOCH};

/// Days since 1970-01-01 to a `YYYY-MM-DD` date.
pub fn format(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `YYYY-MM-DD` to days since 1970-01-01. Refuses dates that don't exist.
pub fn parse(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let shape = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| if i == 4 || i == 7 { *b == b'-' } else { b.is_ascii_digit() });
    if !shape {
        return None;
    }
    let (y, m, d): (i64, i64, i64) =
        (text[..4].parse().ok()?, text[5..7].parse().ok()?, text[8..].parse().ok()?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (format(days) == text).then_some(days)
}

pub fn today() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| (d.as_secs() / 86_400) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_survive_both_ways() {
        assert_eq!(parse("1970-01-01"), Some(0));
        assert_eq!(parse("2026-12-25"), Some(20_812));
        for day in (-1000..60_000).step_by(7) {
            assert_eq!(parse(&format(day)), Some(day));
        }
        for bad in ["2026-02-29", "2026-13-01", "2026-00-10", "2026-1-1", "25-12-2026", "2026-12-25T00:00", "", "ąąąąą"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
