//! Local wall-clock timestamps for logs and the history view.
//!
//! Only formatting is needed: no date arithmetic, parsing or timezone rules
//! live here. `time` replaces `chrono`, which is unmaintained
//! (RUSTSEC-2026-0543).

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Current local wall-clock time. Falls back to UTC if Windows cannot resolve
/// the timezone offset, so logging and history rows keep working instead of
/// panicking on a missing offset.
pub(crate) fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

/// RFC 3339 text for a log prefix, including the local UTC offset. Falls back
/// to a Unix-seconds marker if the edge timestamp cannot be rendered as RFC
/// 3339, so logging and the panic hook never panic on formatting.
pub(crate) fn now_rfc3339() -> String {
    format_rfc3339(local_now())
}

fn format_rfc3339(at: OffsetDateTime) -> String {
    at.format(&Rfc3339)
        .unwrap_or_else(|_| format!("unix:{}", at.unix_timestamp()))
}

/// `HH:MM:SS` in local time, the format history rows and tooltips show.
pub(crate) fn format_hms(at: OffsetDateTime) -> String {
    format!("{:02}:{:02}:{:02}", at.hour(), at.minute(), at.second())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_hms_pads_each_field() {
        let at = OffsetDateTime::from_unix_timestamp(14_709).expect("14709 is a valid Unix timestamp");
        assert_eq!(format_hms(at), "04:05:09");
    }

    #[test]
    fn format_rfc3339_falls_back_for_an_unrepresentable_year() {
        let at = time::Date::from_calendar_date(-1, time::Month::January, 1)
            .expect("year -1 is in the time crate's range")
            .midnight()
            .assume_utc();
        assert_eq!(format_rfc3339(at), format!("unix:{}", at.unix_timestamp()));
        assert!(format_rfc3339(local_now()).contains('T'));
    }
}
