//! Calendar-validated book publication date value object.

use jiff::civil::Date as CivilDate;
use serde::Serialize;

use crate::DomainError;

/// Calendar-validated book publication date with year, year-month, or full calendar date precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(tag = "precision", content = "value", rename_all = "snake_case")]
pub enum BookPublishedDate {
    Year(i16),
    YearMonth { year: i16, month: u8 },
    Date { year: i16, month: u8, day: u8 },
}

const _: () = {
    #[derive(serde::Deserialize)]
    #[serde(tag = "precision", content = "value", rename_all = "snake_case")]
    enum RawBookPublishedDate {
        Year(i16),
        YearMonth { year: i16, month: u8 },
        Date { year: i16, month: u8, day: u8 },
    }

    impl<'de> serde::Deserialize<'de> for BookPublishedDate {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            let raw = RawBookPublishedDate::deserialize(deserializer)?;
            let check_date = |year: i16, month: u8, day: u8| -> Result<(), D::Error> {
                if !(0..=9999).contains(&year) {
                    return Err(serde::de::Error::custom(invalid_published_date()));
                }
                let month_i8 =
                    i8::try_from(month).map_err(|_| serde::de::Error::custom(invalid_published_date()))?;
                let day_i8 =
                    i8::try_from(day).map_err(|_| serde::de::Error::custom(invalid_published_date()))?;
                CivilDate::new(year, month_i8, day_i8)
                    .map(|_| ())
                    .map_err(|_| serde::de::Error::custom(invalid_published_date()))
            };
            match raw {
                RawBookPublishedDate::Year(year) => {
                    check_date(year, 1, 1)?;
                    Ok(Self::Year(year))
                }
                RawBookPublishedDate::YearMonth { year, month } => {
                    check_date(year, month, 1)?;
                    Ok(Self::YearMonth { year, month })
                }
                RawBookPublishedDate::Date { year, month, day } => {
                    check_date(year, month, day)?;
                    Ok(Self::Date { year, month, day })
                }
            }
        }
    }
};

impl BookPublishedDate {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let mut parts = raw.split('-');
        let Some(year_part) = parts.next() else {
            return Err(invalid_published_date());
        };
        let year: i16 = parse_fixed_ascii_digits(year_part, 4)?;
        let Some(month_part) = parts.next() else {
            let date = CivilDate::new(year, 1, 1).map_err(|_| invalid_published_date())?;
            return Ok(Self::Year(date.year()));
        };
        let month_i8: i8 = parse_fixed_ascii_digits(month_part, 2)?;
        let Some(day_part) = parts.next() else {
            let date = CivilDate::new(year, month_i8, 1).map_err(|_| invalid_published_date())?;
            let month = u8::try_from(date.month()).map_err(|_| invalid_published_date())?;
            return Ok(Self::YearMonth { year: date.year(), month });
        };
        if parts.next().is_some() {
            return Err(invalid_published_date());
        }
        let day_i8: i8 = parse_fixed_ascii_digits(day_part, 2)?;
        let date = CivilDate::new(year, month_i8, day_i8).map_err(|_| invalid_published_date())?;
        let month = u8::try_from(date.month()).map_err(|_| invalid_published_date())?;
        let day = u8::try_from(date.day()).map_err(|_| invalid_published_date())?;
        Ok(Self::Date { year: date.year(), month, day })
    }

    pub fn format_iso(&self) -> String {
        match self {
            Self::Year(year) => format!("{year:04}"),
            Self::YearMonth { year, month } => format!("{year:04}-{month:02}"),
            Self::Date { year, month, day } => format!("{year:04}-{month:02}-{day:02}"),
        }
    }
}

fn invalid_published_date() -> DomainError {
    DomainError::InvalidBookMetadata { field: "published_date" }
}

fn parse_fixed_ascii_digits<T: std::str::FromStr>(segment: &str, len: usize) -> Result<T, DomainError> {
    if segment.len() != len || !segment.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid_published_date());
    }
    segment.parse::<T>().map_err(|_| invalid_published_date())
}

#[cfg(test)]
mod tests {
    use super::BookPublishedDate;
    use crate::DomainError;

    #[test]
    fn published_date_validates_calendar_and_roundtrips_iso() -> Result<(), DomainError> {
        let year = BookPublishedDate::parse("2024")?;
        assert_eq!((year, year.format_iso().as_str()), (BookPublishedDate::Year(2024), "2024"));
        let ym = BookPublishedDate::parse("2024-02")?;
        assert_eq!((ym, ym.format_iso().as_str()), (BookPublishedDate::YearMonth { year: 2024, month: 2 }, "2024-02"));
        let leap = BookPublishedDate::parse("2024-02-29")?;
        assert_eq!((leap, leap.format_iso().as_str()), (BookPublishedDate::Date { year: 2024, month: 2, day: 29 }, "2024-02-29"));
        assert_eq!(BookPublishedDate::parse("2000-02-29")?.format_iso(), "2000-02-29");

        for bad in ["", "202", "20245", "2024-2", "2024-02-9", "2024-00", "2024-13", "2023-02-29", "1900-02-29", "2024-04-31", "2024-02-29-01", "-2024"] {
            assert_eq!(BookPublishedDate::parse(bad), Err(DomainError::InvalidBookMetadata { field: "published_date" }));
        }
        Ok(())
    }

    #[test]
    fn published_date_deserialize_validates_calendar_and_year_bounds() -> Result<(), serde_json::Error> {
        let valid = [
            BookPublishedDate::Year(0),
            BookPublishedDate::Year(2024),
            BookPublishedDate::Year(9999),
            BookPublishedDate::YearMonth { year: 2024, month: 2 },
            BookPublishedDate::Date { year: 2024, month: 2, day: 29 },
        ];
        for date in valid {
            let wire = serde_json::to_string(&date)?;
            let decoded: BookPublishedDate = serde_json::from_str(&wire)?;
            assert_eq!(decoded, date);
            assert_eq!(BookPublishedDate::parse(&decoded.format_iso()), Ok(date));
        }

        for bad_json in [
            r#"{"precision":"year","value":-1}"#,
            r#"{"precision":"year","value":-500}"#,
            r#"{"precision":"year","value":10000}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":0}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":13}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":99}}"#,
            r#"{"precision":"year_month","value":{"year":2024,"month":255}}"#,
            r#"{"precision":"date","value":{"year":2023,"month":2,"day":29}}"#,
            r#"{"precision":"date","value":{"year":2023,"month":2,"day":31}}"#,
            r#"{"precision":"date","value":{"year":2024,"month":4,"day":31}}"#,
            r#"{"precision":"date","value":{"year":10000,"month":1,"day":1}}"#,
            r#"{"precision":"date","value":{"year":-1,"month":1,"day":1}}"#,
            r#"{"precision":"date","value":{"year":2024,"month":1,"day":255}}"#,
        ] {
            assert!(serde_json::from_str::<BookPublishedDate>(bad_json).is_err(), "expected reject: {bad_json}");
        }
        Ok(())
    }
}
