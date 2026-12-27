use std::fmt::Write;

use ::time::{
    format_description::well_known::Rfc3339,
    macros::{date, format_description},
    Date, Duration, Month, OffsetDateTime, UtcOffset,
};

use turso_ext::Value;

use crate::time::{Result, TimeError};

const DAYS_BEFORE_EPOCH: i64 = 719162;
const TIME_BLOB_SIZE: usize = 13;
const VERSION: u8 = 1;

const NANOS_PER_SECOND: u32 = 1_000_000_000;
// Version 1 accepts these years. The time crate supports a wider range.
const YEARS: std::ops::RangeInclusive<i32> = -262_143..=262_142;

#[derive(Debug, PartialEq, PartialOrd, Eq)]
pub(super) struct Time {
    // Store whole UTC seconds separately because version 1 encodes leap
    // seconds as 1_000_000_000..2_000_000_000 nanoseconds on second 59.
    inner: OffsetDateTime,
    nanoseconds: u32,
}

#[derive(strum_macros::Display, strum_macros::EnumString)]
pub(super) enum TimeField {
    #[strum(to_string = "millennium")]
    Millennium,
    #[strum(to_string = "century")]
    Century,
    #[strum(to_string = "decade")]
    Decade,
    #[strum(to_string = "year")]
    Year,
    #[strum(to_string = "quarter")]
    Quarter,
    #[strum(to_string = "month")]
    Month,
    #[strum(to_string = "day")]
    Day,
    #[strum(to_string = "hour")]
    Hour,
    #[strum(to_string = "minute")]
    Minute,
    #[strum(to_string = "second")]
    Second,
    #[strum(to_string = "millisecond")]
    MilliSecond,
    #[strum(to_string = "milli")]
    Milli,
    #[strum(to_string = "microsecond")]
    MicroSecond,
    #[strum(to_string = "micro")]
    Micro,
    #[strum(to_string = "nanosecond")]
    NanoSecond,
    #[strum(to_string = "nano")]
    Nano,
    #[strum(to_string = "isoyear")]
    IsoYear,
    #[strum(to_string = "isoweek")]
    IsoWeek,
    #[strum(to_string = "isodow")]
    IsoDow,
    #[strum(to_string = "yearday")]
    YearDay,
    #[strum(to_string = "weekday")]
    WeekDay,
    #[strum(to_string = "epoch")]
    Epoch,
}

#[derive(strum_macros::Display, strum_macros::EnumString)]
pub(super) enum TimeRoundField {
    #[strum(to_string = "millennium")]
    Millennium,
    #[strum(to_string = "century")]
    Century,
    #[strum(to_string = "decade")]
    Decade,
    #[strum(to_string = "year")]
    Year,
    #[strum(to_string = "quarter")]
    Quarter,
    #[strum(to_string = "month")]
    Month,
    #[strum(to_string = "week")]
    Week,
    #[strum(to_string = "day")]
    Day,
    #[strum(to_string = "hour")]
    Hour,
    #[strum(to_string = "minute")]
    Minute,
    #[strum(to_string = "second")]
    Second,
    #[strum(to_string = "millisecond")]
    MilliSecond,
    #[strum(to_string = "milli")]
    Milli,
    #[strum(to_string = "microsecond")]
    MicroSecond,
    #[strum(to_string = "micro")]
    Micro,
}

impl Time {
    pub(super) fn new() -> Self {
        Self::from_datetime(OffsetDateTime::now_utc()).expect("current time is in range")
    }

    pub(super) fn into_blob(self) -> Value {
        let blob: [u8; TIME_BLOB_SIZE] = self.into();
        Value::from_blob(blob.to_vec())
    }

    pub(super) fn fmt_iso(&self, offset_sec: i32) -> Result<String> {
        let local = self.local(offset_sec)?;
        let mut output = format!("{}T{}", local.date(), self.clock(local));
        if self.nanoseconds != 0 {
            write!(output, ".{:09}", self.nanoseconds % NANOS_PER_SECOND).unwrap();
        }
        if offset_sec == 0 {
            output.push('Z');
        } else {
            // The offset is printed to the nearest minute, even when it contains seconds.
            let minutes = ((offset_sec.unsigned_abs() + 30) / 60).min(23 * 60 + 59);
            let sign = if offset_sec < 0 { '-' } else { '+' };
            write!(output, "{sign}{:02}:{:02}", minutes / 60, minutes % 60).unwrap();
        }
        Ok(output)
    }

    pub(super) fn fmt_datetime(&self, offset: i32) -> Result<String> {
        let local = self.local(offset)?;
        Ok(format!("{} {}", local.date(), self.clock(local)))
    }

    pub(super) fn fmt_date(&self, offset: i32) -> Result<String> {
        Ok(self.local(offset)?.date().to_string())
    }

    pub(super) fn fmt_time(&self, offset: i32) -> Result<String> {
        Ok(self.clock(self.local(offset)?))
    }

    fn local(&self, offset: i32) -> Result<OffsetDateTime> {
        if offset.unsigned_abs() >= 86_400 {
            return Err(TimeError::InvalidFormat);
        }
        Ok(self.inner + Duration::seconds(i64::from(offset)))
    }

    fn clock(&self, local: OffsetDateTime) -> String {
        let second = local.second() + (self.nanoseconds / NANOS_PER_SECOND) as u8;
        format!("{:02}:{:02}:{second:02}", local.hour(), local.minute())
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        // RFC 3339 permits second 60. Keep the fractional part in the blob
        // instead of letting the parser clamp the leap second to 59.999999999.
        if text.get(16..19) == Some(":60") {
            let mut normal = text.to_owned();
            normal.replace_range(17..19, "59");
            if let Ok(dt) = OffsetDateTime::parse(&normal, &Rfc3339) {
                return Self::from_unix(dt.unix_timestamp(), NANOS_PER_SECOND + dt.nanosecond());
            }
        }
        if let Ok(dt) = OffsetDateTime::parse(text, &Rfc3339) {
            return Self::from_datetime(dt.to_offset(UtcOffset::UTC));
        }

        let date =
            format_description!("[year padding:none]-[month padding:none]-[day padding:none]");
        let clock =
            format_description!("[hour padding:none]:[minute padding:none]:[second padding:none]");
        let parse_clock = |hms: &str| {
            // The unzoned formats drop subsecond data, including the extra
            // billion nanoseconds that represent second 60.
            if let Some(prefix) = hms.strip_suffix(":60") {
                time::Time::parse(&format!("{prefix}:59"), clock).ok()
            } else {
                time::Time::parse(hms, clock).ok()
            }
        };
        let dt = if let Some((ymd, hms)) = text.split_once(' ') {
            Date::parse(ymd, date)
                .ok()?
                .with_time(parse_clock(hms.trim_start())?)
        } else if let Ok(day) = Date::parse(text, date) {
            day.midnight()
        } else {
            date!(0001 - 01 - 01).with_time(parse_clock(text)?)
        };
        Self::from_datetime(dt.assume_utc())
    }

    fn from_datetime(dt: OffsetDateTime) -> Option<Self> {
        Self::from_unix(dt.unix_timestamp(), dt.nanosecond())
    }

    pub(super) fn from_unix(seconds: i64, nanoseconds: u32) -> Option<Self> {
        let inner = OffsetDateTime::from_unix_timestamp(seconds).ok()?;
        if !YEARS.contains(&inner.year())
            || nanoseconds >= 2 * NANOS_PER_SECOND
            || (nanoseconds >= NANOS_PER_SECOND && inner.second() != 59)
        {
            return None;
        }
        Some(Self { inner, nanoseconds })
    }

    pub(super) fn time_date(
        year: i32,
        month: i32,
        day: i64,
        hour: i64,
        minutes: i64,
        seconds: i64,
        nano_secs: i64,
    ) -> Option<Self> {
        let year = if year == 0 { 1 } else { year };
        let month = if month == 0 { 1 } else { month };
        let jan = Date::from_calendar_date(year, Month::January, 1).ok()?;
        let mut dt =
            Self::from_datetime(jan.midnight().assume_utc())?.add_months(month.checked_sub(1)?)?;
        // Each component can overflow independently, including while converting to seconds.
        for (value, scale) in [
            (day.checked_sub(1)?, 86_400),
            (hour, 3600),
            (minutes, 60),
            (seconds, 1),
        ] {
            if value != 0 {
                dt = dt.add_seconds(value.checked_mul(scale)?)?;
            }
        }
        if nano_secs == 0 {
            return Some(dt);
        }
        dt.add_duration(nano_secs)
    }

    pub(super) fn time_add_date(self, years: i32, months: i32, days: i64) -> Result<Self> {
        // Clamp February 29 after adding years, before adding months.
        years
            .checked_mul(12)
            .and_then(|n| self.add_months(n))
            .and_then(|dt| dt.add_months(months))
            .and_then(|dt| dt.add_seconds(days.checked_mul(86_400)?))
            .ok_or(TimeError::CreationError)
    }

    fn add_months(self, months: i32) -> Option<Self> {
        let index = (self.inner.year() * 12 + self.inner.month() as i32 - 1).checked_add(months)?;
        let year = index.div_euclid(12);
        if !YEARS.contains(&year) {
            return None;
        }
        let month = Month::try_from((index.rem_euclid(12) + 1) as u8).ok()?;
        let day = self.inner.day().min(month.length(year));
        let date = Date::from_calendar_date(year, month, day).ok()?;
        Some(Self {
            inner: self.inner.replace_date(date),
            ..self
        })
    }

    fn add_seconds(&self, seconds: i64) -> Option<Self> {
        Self::from_unix(self.to_unix().checked_add(seconds)?, self.nanoseconds)
    }

    pub(super) fn get_second(&self) -> i64 {
        self.inner.second() as i64
    }

    pub(super) fn get_nanosecond(&self) -> i64 {
        self.nanoseconds as i64
    }

    pub(super) fn to_unix(&self) -> i64 {
        self.inner.unix_timestamp()
    }

    pub(super) fn to_unix_milli(&self) -> i64 {
        self.to_unix() * 1_000 + self.get_nanosecond() / 1_000_000
    }

    pub(super) fn to_unix_micro(&self) -> i64 {
        self.to_unix() * 1_000_000 + self.get_nanosecond() / 1_000
    }

    pub(super) fn to_unix_nano(&self) -> Option<i64> {
        self.unix_nanos().try_into().ok()
    }

    fn unix_nanos(&self) -> i128 {
        self.inner.unix_timestamp_nanos() + i128::from(self.nanoseconds)
    }

    pub(super) fn difference(&self, other: &Self) -> i64 {
        // Count a leap second when the two times straddle it.
        let mut nanos = self.unix_nanos() - other.unix_nanos();
        if self.inner.time() > other.inner.time() && other.nanoseconds >= NANOS_PER_SECOND {
            nanos += i128::from(NANOS_PER_SECOND);
        } else if self.inner.time() < other.inner.time() && self.nanoseconds >= NANOS_PER_SECOND {
            nanos -= i128::from(NANOS_PER_SECOND);
        }
        nanos.clamp(i64::MIN.into(), i64::MAX.into()) as i64
    }

    pub(super) fn add_duration(&self, nanos: i64) -> Option<Self> {
        let mut fraction = i128::from(self.nanoseconds) + i128::from(nanos);
        let unit = i128::from(NANOS_PER_SECOND);
        if self.nanoseconds >= NANOS_PER_SECOND {
            if (unit..2 * unit).contains(&fraction) {
                return Self::from_unix(self.to_unix(), fraction as u32);
            }
            if fraction >= 2 * unit {
                fraction -= unit;
            }
        }
        let seconds = self.to_unix() + fraction.div_euclid(unit) as i64;
        Self::from_unix(seconds, fraction.rem_euclid(unit) as u32)
    }

    pub(super) fn round_duration(&self, span: i64, nearest: bool) -> Result<Self> {
        if span <= 0 {
            return Err(TimeError::RoundingError);
        }
        let stamp = self.to_unix_nano().ok_or(TimeError::RoundingError)?;
        let down = stamp.rem_euclid(span);
        let up = span - down;
        // Ties round towards the later instant, also before the Unix epoch.
        self.add_duration(if nearest && up <= down { up } else { -down })
            .ok_or(TimeError::RoundingError)
    }

    pub(super) fn trunc_field(&self, field: TimeRoundField) -> Result<Option<Self>> {
        use TimeRoundField::*;

        let year: i32;
        let mut month: i32 = 1;
        let mut week: i32 = 0;
        let mut day: i64 = 1;
        let mut hour: i64 = 0;
        let mut minutes: i64 = 0;
        let mut seconds: i64 = 0;
        let mut nano_secs: i64 = 0;

        match field {
            Millennium => {
                let millennium = (self.inner.year() / 1000) * 1000;
                year = millennium;
            }
            Century => {
                let century = (self.inner.year() / 100) * 100;
                year = century;
            }
            Decade => {
                let decade = (self.inner.year() / 10) * 10;
                year = decade;
            }
            Year => {
                year = self.inner.year();
            }
            Quarter => {
                let quarter = (self.inner.month() as i32 - 1) / 3;
                year = self.inner.year();
                month = (quarter * 3) + 1;
            }
            Month => {
                year = self.inner.year();
                month = self.inner.month() as i32;
            }
            Week => {
                let (iso_year, iso_week, _) = self.inner.to_iso_week_date();
                year = iso_year;
                week = i32::from(iso_week);
            }
            Day => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
            }
            Hour => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
                hour = self.inner.hour() as i64;
            }
            Minute => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
                hour = self.inner.hour() as i64;
                minutes = self.inner.minute() as i64;
            }
            Second => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
                hour = self.inner.hour() as i64;
                minutes = self.inner.minute() as i64;
                seconds = self.inner.second() as i64;
            }
            MilliSecond | Milli => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
                hour = self.inner.hour() as i64;
                minutes = self.inner.minute() as i64;
                seconds = self.inner.second() as i64;
                nano_secs = (self.nanoseconds / 1_000_000 * 1_000_000) as i64;
            }
            MicroSecond | Micro => {
                year = self.inner.year();
                month = self.inner.month() as i32;
                day = self.inner.day() as i64;
                hour = self.inner.hour() as i64;
                minutes = self.inner.minute() as i64;
                seconds = self.inner.second() as i64;
                nano_secs = (self.nanoseconds / 1_000 * 1_000) as i64;
            }
        };

        let ret = Self::time_date(year, month, day, hour, minutes, seconds, nano_secs);

        let mut ret = match ret {
            Some(t) => t,
            None => return Ok(None),
        };

        if week != 0 {
            ret = ret.time_add_date(0, 0, ((week - 1) * 7) as i64)?;
        }

        Ok(Some(ret))
    }

    pub(super) fn time_get(&self, field: TimeField) -> Value {
        use TimeField::*;

        match field {
            Millennium => Value::from_integer((self.inner.year() / 1000) as i64),
            Century => Value::from_integer((self.inner.year() / 100) as i64),
            Decade => Value::from_integer((self.inner.year() / 10) as i64),
            Year => Value::from_integer(self.inner.year() as i64),
            Quarter => Value::from_integer((self.inner.month() as u8).div_ceil(3) as i64),
            Month => Value::from_integer(self.inner.month() as i64),
            Day => Value::from_integer(self.inner.day() as i64),
            Hour => Value::from_integer(self.inner.hour() as i64),
            Minute => Value::from_integer(self.inner.minute() as i64),
            Second => Value::from_float(
                self.inner.second() as f64 + (self.nanoseconds as f64) / (1_000_000_000_f64),
            ),
            MilliSecond | Milli => {
                Value::from_integer((self.nanoseconds / 1_000_000 % 1_000) as i64)
            }
            MicroSecond | Micro => {
                Value::from_integer((self.nanoseconds / 1_000 % 1_000_000) as i64)
            }
            NanoSecond | Nano => Value::from_integer((self.nanoseconds % 1_000_000_000) as i64),
            IsoYear => Value::from_integer(self.inner.to_iso_week_date().0 as i64),
            IsoWeek => Value::from_integer(self.inner.iso_week() as i64),

            YearDay => Value::from_integer(self.inner.ordinal() as i64),
            IsoDow | WeekDay => {
                Value::from_integer(self.inner.weekday().number_days_from_sunday() as i64)
            }
            Epoch => Value::from_float(
                self.to_unix() as f64 + self.nanoseconds as f64 / 1_000_000_000_f64,
            ),
        }
    }
}

impl From<Time> for [u8; TIME_BLOB_SIZE] {
    fn from(value: Time) -> Self {
        let mut blob = [0u8; 13];

        let seconds = value.to_unix() + (3600 * 24 * DAYS_BEFORE_EPOCH);
        let nanoseconds = value.nanoseconds;

        blob[0] = VERSION;
        blob[1] = (seconds >> 56) as u8; // bytes 1-8: seconds
        blob[2] = (seconds >> 48) as u8;
        blob[3] = (seconds >> 40) as u8;
        blob[4] = (seconds >> 32) as u8;
        blob[5] = (seconds >> 24) as u8;
        blob[6] = (seconds >> 16) as u8;
        blob[7] = (seconds >> 8) as u8;
        blob[8] = seconds as u8;
        blob[9] = (nanoseconds >> 24) as u8; // bytes 9-12: nanoseconds
        blob[10] = (nanoseconds >> 16) as u8;
        blob[11] = (nanoseconds >> 8) as u8;
        blob[12] = (nanoseconds) as u8;

        blob
    }
}

impl TryFrom<Vec<u8>> for Time {
    type Error = TimeError;

    fn try_from(value: Vec<u8>) -> Result<Time> {
        if value.len() != TIME_BLOB_SIZE {
            return Err(TimeError::InvalidSize);
        }
        if value[0] != VERSION {
            return Err(TimeError::MismatchVersion);
        }

        let seconds = value[8] as i64
            | (value[7] as i64) << 8
            | (value[6] as i64) << 16
            | (value[5] as i64) << 24
            | (value[4] as i64) << 32
            | (value[3] as i64) << 40
            | (value[2] as i64) << 48
            | (value[1] as i64) << 56;

        let nanoseconds = value[12] as u32
            | (value[11] as u32) << 8
            | (value[10] as u32) << 16
            | (value[9] as u32) << 24;

        let seconds = seconds
            .checked_sub(3600 * 24 * DAYS_BEFORE_EPOCH)
            .ok_or(TimeError::InvalidFormat)?;

        Self::from_unix(seconds, nanoseconds).ok_or(TimeError::InvalidFormat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_one_blobs_keep_fractional_and_leap_seconds() {
        for (text, seconds, nanos) in [
            ("1969-12-31T23:59:59.999999999Z", -1_i64, 999_999_999_u32),
            (
                "2016-12-31T23:59:60.123456789Z",
                1_483_228_799,
                1_123_456_789,
            ),
        ] {
            let mut blob = vec![1];
            blob.extend_from_slice(&(seconds + 62_135_596_800).to_be_bytes());
            blob.extend_from_slice(&nanos.to_be_bytes());
            let t = Time::try_from(blob.clone()).unwrap();
            assert_eq!(t.fmt_iso(0).unwrap(), text);
            assert_eq!(Time::parse(text).unwrap(), t);
            assert_eq!(<[u8; 13]>::from(t).as_slice(), blob);
        }
        assert!(Time::from_unix(0, NANOS_PER_SECOND).is_none());
        assert!(Time::from_unix(59, 2 * NANOS_PER_SECOND).is_none());
        assert_eq!(Time::parse("23:59:60"), Time::parse("23:59:59"));
    }

    #[test]
    fn negative_timestamps_round_ties_forward_and_truncate_down() {
        let t = Time::from_unix(-1, 500_000_000).unwrap();
        assert_eq!(
            t.round_duration(1_000_000_000, true)
                .unwrap()
                .to_unix_nano(),
            Some(0)
        );
        assert_eq!(
            t.round_duration(1_000_000_000, false)
                .unwrap()
                .to_unix_nano(),
            Some(-1_000_000_000)
        );
        assert!(t.round_duration(0, true).is_err());
        assert!(t.round_duration(-1, false).is_err());
    }

    #[test]
    fn calendar_addition_clamps_each_step() {
        let leap = Time::parse("2024-02-29").unwrap();
        let next = leap.time_add_date(1, 1, 0).unwrap();
        assert_eq!(next.fmt_date(0).unwrap(), "2025-03-28");
        assert_eq!(next.fmt_iso(86399).unwrap(), "2025-03-28T23:59:59+23:59");
        assert!(next.fmt_iso(-86400).is_err());
    }

    #[test]
    fn time_date_out_of_range_returns_none() {
        // make_date(1, 4, 1453556443)
        assert!(Time::time_date(1, 4, 1453556443, 0, 0, 0, 0).is_none());
        // make_timestamp(2024, 1, 1453556443, 0, 0, 0)
        assert!(Time::time_date(2024, 1, 1453556443, 0, 0, 0, 0).is_none());
        // make_date(40, 1, -2147483648)
        assert!(Time::time_date(40, 1, -2147483648, 0, 0, 0, 0).is_none());
        // make_date(-2147483648, 1, 1) and make_date(2000, -2147483648, 1)
        assert!(Time::time_date(i32::MIN, 1, 1, 0, 0, 0, 0).is_none());
        assert!(Time::time_date(2000, i32::MIN, 1, 0, 0, 0, 0).is_none());
        assert!(Time::time_date(2000, 1, i64::MIN, 0, 0, 0, 0).is_none());
        // the same overflow through the hour argument
        assert!(Time::time_date(2024, 1, 1, 24 * 1453556443, 0, 0, 0).is_none());
    }

    #[test]
    fn time_date_large_day_in_range() {
        assert!(Time::time_date(1, 4, 3_000_000, 0, 0, 0, 0).is_some());
    }

    #[test]
    fn time_add_date_out_of_range_is_error() {
        let t = || Time::time_date(2024, 1, 1, 0, 0, 0, 0).unwrap();
        // time_add_date(make_date(2024,1,1), 0, 0, 1453556443)
        assert!(t().time_add_date(0, 0, 1453556443).is_err());
        assert!(t().time_add_date(0, 0, i64::MAX).is_err());
        // time_add_date(make_date(2024,1,1), 2147483647)
        assert!(t().time_add_date(i32::MAX, 0, 0).is_err());
        assert!(t().time_add_date(i32::MIN, 0, 0).is_err());
        // normal case still works
        let t2 = t().time_add_date(1, 1, 1).unwrap();
        assert_eq!(t2.get_second(), 0);
    }

    #[test]
    fn add_duration_out_of_range_returns_none() {
        // time_add(time_date(-262143,1,1), -9223372036854775807)
        let t = Time::time_date(-262143, 1, 1, 0, 0, 0, 0).unwrap();
        assert!(t.add_duration(-9223372036854775807).is_none());
        assert!(t.add_duration(1).is_some());
    }
}
