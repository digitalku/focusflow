//! Dates typed in words, as OmniFocus reads them: "today", "tomorrow",
//! "3 days", "2w", "1 year", "fri", "next month", "25 dec", "2027-01-05".
//! Indonesian words work too: "besok", "lusa", "3 hari", "2 minggu",
//! "1 bulan", "jumat", "25 desember".

use chrono::{Datelike, Days, Months, NaiveDate, Weekday};

/// The day `text` names, counted from `today`; `None` when it names none.
pub fn parse_date(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let text = text.trim().to_lowercase();
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty())
        .collect();
    match words.as_slice() {
        [] => None,
        ["today" | "tod" | "now" | "sekarang"] | ["hari", "ini"] => Some(today),
        ["tomorrow" | "tom" | "tmr" | "tmrw" | "besok"] => today.checked_add_days(Days::new(1)),
        ["yesterday" | "yest" | "kemarin"] => today.checked_sub_days(Days::new(1)),
        ["lusa"] => today.checked_add_days(Days::new(2)),
        // "next week", "minggu depan": one of that unit from today.
        ["next", unit] | [unit, "depan"] if unit_of(unit).is_some() => {
            shift(today, 1, unit_of(unit)?)
        }
        // "fri", "next fri", "jumat depan": the next such day after today.
        [day] | ["next" | "this", day] | [day, "depan" | "ini"] if weekday_of(day).is_some() => {
            next_weekday(today, weekday_of(day)?)
        }
        _ => offset(&words, today).or_else(|| absolute(&text, &words, today)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Day,
    Week,
    Month,
    Year,
}

fn unit_of(word: &str) -> Option<Unit> {
    Some(match word {
        "d" | "day" | "days" | "hari" => Unit::Day,
        "w" | "wk" | "wks" | "week" | "weeks" | "minggu" | "pekan" => Unit::Week,
        "m" | "mo" | "mos" | "month" | "months" | "bulan" => Unit::Month,
        "y" | "yr" | "yrs" | "year" | "years" | "tahun" => Unit::Year,
        _ => return None,
    })
}

fn shift(from: NaiveDate, n: i64, unit: Unit) -> Option<NaiveDate> {
    let size = n.unsigned_abs();
    let forward = n >= 0;
    match unit {
        Unit::Day | Unit::Week => {
            let days = Days::new(if unit == Unit::Week { size * 7 } else { size });
            if forward {
                from.checked_add_days(days)
            } else {
                from.checked_sub_days(days)
            }
        }
        Unit::Month | Unit::Year => {
            let months = u32::try_from(if unit == Unit::Year { size * 12 } else { size }).ok()?;
            if forward {
                from.checked_add_months(Months::new(months))
            } else {
                from.checked_sub_months(Months::new(months))
            }
        }
    }
}

/// "3 days", "3d", "+3d", "in 2 weeks", "-1w", "2 days ago", "3 hari lagi",
/// "2 hari yang lalu", "a week", "week".
fn offset(words: &[&str], today: NaiveDate) -> Option<NaiveDate> {
    let mut words: Vec<&str> = words.to_vec();
    if matches!(words.first(), Some(&"in" | &"dalam")) {
        words.remove(0);
    }
    let mut sign = 1;
    match words.last() {
        Some(&"ago" | &"lalu") => {
            sign = -1;
            words.pop();
            if words.last() == Some(&"yang") {
                words.pop();
            }
        }
        Some(&"lagi" | &"later") => {
            words.pop();
        }
        _ => {}
    }
    // "a week", "se minggu": one of it.
    let one = matches!(words.first(), Some(&"a" | &"an" | &"one" | &"se"));
    if one {
        words.remove(0);
    }
    let joined = words.concat();
    let (joined, sign) = match joined.strip_prefix('-') {
        Some(rest) => (rest, -sign),
        None => (joined.trim_start_matches('+'), sign),
    };
    let digits: String = joined.chars().take_while(char::is_ascii_digit).collect();
    let n: i64 = match (digits.is_empty(), one) {
        (false, false) => digits.parse().ok()?,
        // A bare unit: one of it.
        (true, _) if words.len() == 1 => 1,
        _ => return None,
    };
    let unit = unit_of(&joined[digits.len()..])?;
    shift(today, sign * n, unit)
}

fn weekday_of(word: &str) -> Option<Weekday> {
    Some(match word {
        "mon" | "monday" | "senin" => Weekday::Mon,
        "tue" | "tues" | "tuesday" | "selasa" => Weekday::Tue,
        "wed" | "weds" | "wednesday" | "rabu" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" | "kamis" => Weekday::Thu,
        "fri" | "friday" | "jumat" | "jum'at" => Weekday::Fri,
        "sat" | "saturday" | "sabtu" => Weekday::Sat,
        "sun" | "sunday" | "minggu" | "ahad" => Weekday::Sun,
        _ => return None,
    })
}

/// The first `day` after `today`: a week on when today is that day.
fn next_weekday(today: NaiveDate, day: Weekday) -> Option<NaiveDate> {
    let ahead = (7 + day.num_days_from_monday() - today.weekday().num_days_from_monday()) % 7;
    today.checked_add_days(Days::new(u64::from(if ahead == 0 { 7 } else { ahead })))
}

fn month_of(word: &str) -> Option<u32> {
    let w = word.trim_end_matches('.');
    let months: [&[&str]; 12] = [
        &["jan", "january", "januari"],
        &["feb", "february", "februari", "pebruari"],
        &["mar", "march", "maret"],
        &["apr", "april"],
        &["may", "mei"],
        &["jun", "june", "juni"],
        &["jul", "july", "juli"],
        &["aug", "august", "agu", "agt", "agustus"],
        &["sep", "sept", "september"],
        &["oct", "october", "okt", "oktober"],
        &["nov", "november", "nop", "nopember"],
        &["dec", "december", "des", "desember"],
    ];
    months
        .iter()
        .position(|names| names.contains(&w))
        .map(|i| i as u32 + 1)
}

/// "2027-01-05", "25/12", "25/12/2027", "25 dec", "dec 25", "25 dec 2027",
/// "25": a day of a month. With no year, the next such day from today.
fn absolute(text: &str, words: &[&str], today: NaiveDate) -> Option<NaiveDate> {
    if let Ok(d) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        return Some(d);
    }
    let num = |s: &str| s.parse::<u32>().ok();
    // Day first, as written in Indonesia: 25/12 or 25-12-2027.
    let parts: Vec<&str> = text.split(['/', '-', '.']).collect();
    if parts.len() >= 2 && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())) {
        let (day, month) = (num(parts[0])?, num(parts[1])?);
        let year = parts.get(2).and_then(|y| num(y)).map(full_year);
        return on(today, day, month, year);
    }
    match words {
        [day] => {
            // The next time the month reaches that day.
            let day = num(day)?;
            let this = NaiveDate::from_ymd_opt(today.year(), today.month(), day);
            match this {
                Some(d) if d >= today => Some(d),
                _ => (1..=12).find_map(|i| {
                    let m = today.checked_add_months(Months::new(i))?;
                    NaiveDate::from_ymd_opt(m.year(), m.month(), day)
                }),
            }
        }
        [a, b] => {
            let (day, month) = match (num(a), num(b)) {
                (Some(d), None) => (d, month_of(b)?),
                (None, Some(d)) => (d, month_of(a)?),
                _ => return None,
            };
            on(today, day, month, None)
        }
        [a, b, y] => {
            let (day, month) = match (num(a), num(b)) {
                (Some(d), None) => (d, month_of(b)?),
                (None, Some(d)) => (d, month_of(a)?),
                _ => return None,
            };
            on(today, day, month, Some(full_year(num(y)?)))
        }
        _ => None,
    }
}

fn full_year(y: u32) -> i32 {
    if y < 100 { 2000 + y as i32 } else { y as i32 }
}

/// That day and month in `year`, or with none the next time it comes.
fn on(today: NaiveDate, day: u32, month: u32, year: Option<i32>) -> Option<NaiveDate> {
    match year {
        Some(y) => NaiveDate::from_ymd_opt(y, month, day),
        None => NaiveDate::from_ymd_opt(today.year(), month, day)
            .filter(|d| *d >= today)
            .or_else(|| NaiveDate::from_ymd_opt(today.year() + 1, month, day)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday 21 December 2026.
    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 21).unwrap()
    }

    fn d(y: i32, m: u32, day: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(y, m, day)
    }

    fn p(s: &str) -> Option<NaiveDate> {
        parse_date(s, today())
    }

    #[test]
    fn words_for_days_near_today() {
        assert_eq!(p("today"), d(2026, 12, 21));
        assert_eq!(p(" Tomorrow "), d(2026, 12, 22));
        assert_eq!(p("tom"), d(2026, 12, 22));
        assert_eq!(p("yesterday"), d(2026, 12, 20));
        assert_eq!(p("besok"), d(2026, 12, 22));
        assert_eq!(p("lusa"), d(2026, 12, 23));
        assert_eq!(p("hari ini"), d(2026, 12, 21));
    }

    #[test]
    fn a_number_and_a_unit_from_today() {
        assert_eq!(p("3 days"), d(2026, 12, 24));
        assert_eq!(p("3d"), d(2026, 12, 24));
        assert_eq!(p("+3d"), d(2026, 12, 24));
        assert_eq!(p("in 2 weeks"), d(2027, 1, 4));
        assert_eq!(p("2w"), d(2027, 1, 4));
        assert_eq!(p("1 month"), d(2027, 1, 21));
        assert_eq!(p("1 years"), d(2027, 12, 21));
        assert_eq!(p("1y"), d(2027, 12, 21));
        assert_eq!(p("-2d"), d(2026, 12, 19));
        assert_eq!(p("2 days ago"), d(2026, 12, 19));
        assert_eq!(p("a week"), d(2026, 12, 28));
        assert_eq!(p("week"), d(2026, 12, 28));
        assert_eq!(p("3 hari"), d(2026, 12, 24));
        assert_eq!(p("3 hari lagi"), d(2026, 12, 24));
        assert_eq!(p("2 minggu"), d(2027, 1, 4));
        assert_eq!(p("1 bulan"), d(2027, 1, 21));
        assert_eq!(p("1 tahun"), d(2027, 12, 21));
        assert_eq!(p("2 hari yang lalu"), d(2026, 12, 19));
    }

    #[test]
    fn next_units_and_weekdays() {
        assert_eq!(p("next week"), d(2026, 12, 28));
        assert_eq!(p("next month"), d(2027, 1, 21));
        assert_eq!(p("next year"), d(2027, 12, 21));
        assert_eq!(p("bulan depan"), d(2027, 1, 21));
        // Today is a Monday: "mon" is a week on.
        assert_eq!(p("mon"), d(2026, 12, 28));
        assert_eq!(p("fri"), d(2026, 12, 25));
        assert_eq!(p("Friday"), d(2026, 12, 25));
        assert_eq!(p("next fri"), d(2026, 12, 25));
        assert_eq!(p("jumat"), d(2026, 12, 25));
        assert_eq!(p("minggu"), d(2026, 12, 27));
    }

    #[test]
    fn days_of_a_month() {
        assert_eq!(p("2027-01-05"), d(2027, 1, 5));
        assert_eq!(p("25 dec"), d(2026, 12, 25));
        assert_eq!(p("dec 25"), d(2026, 12, 25));
        assert_eq!(p("25 desember"), d(2026, 12, 25));
        // Already past this year: next year's.
        assert_eq!(p("5 dec"), d(2027, 12, 5));
        assert_eq!(p("5 jan 2028"), d(2028, 1, 5));
        assert_eq!(p("25/12"), d(2026, 12, 25));
        assert_eq!(p("5/1/27"), d(2027, 1, 5));
        assert_eq!(p("31"), d(2026, 12, 31));
        // Past this month: next month's.
        assert_eq!(p("5"), d(2027, 1, 5));
    }

    #[test]
    fn anything_else_is_no_date() {
        for s in ["", "soon", "3 parsecs", "32 dec", "30/2", "next", "dec"] {
            assert_eq!(p(s), None, "{s}");
        }
    }
}
