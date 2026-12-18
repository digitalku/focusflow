//! Hybrid logical clock (sync-design §4).
//!
//! Text form: `<unix_ms>-<counter>-<device-uuid>`, with 14-digit zero-padded
//! milliseconds and a 4-digit counter, so clocks compare correctly as strings.
//! The derived `Ord` gives the same order as the text form.

use std::fmt;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

/// Highest counter value within one millisecond.
pub const MAX_COUNTER: u16 = 9999;
/// Highest millisecond value that fits 14 digits.
pub const MAX_MS: u64 = 99_999_999_999_999;
/// A remote clock further ahead of the local wall clock than this does not
/// advance the local clock (sync-design §7, clock guard).
pub const GUARD_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hlc {
    pub ms: u64,
    pub counter: u16,
    pub device: Uuid,
}

impl Hlc {
    pub fn new(ms: u64, counter: u16, device: Uuid) -> Self {
        Self {
            ms,
            counter,
            device,
        }
    }
}

impl fmt::Display for Hlc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:014}-{:04}-{}",
            self.ms,
            self.counter,
            self.device.hyphenated()
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid clock: {0:?}")]
pub struct ParseHlcError(pub String);

impl FromStr for Hlc {
    type Err = ParseHlcError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseHlcError(s.to_owned());
        let mut parts = s.splitn(3, '-');
        let ms = parts.next().ok_or_else(err)?;
        let counter = parts.next().ok_or_else(err)?;
        let device = parts.next().ok_or_else(err)?;
        let digits = |p: &str, n: usize| p.len() == n && p.bytes().all(|b| b.is_ascii_digit());
        if !digits(ms, 14) || !digits(counter, 4) {
            return Err(err());
        }
        let parsed = Uuid::try_parse(device).map_err(|_| err())?;
        // Only the lowercase hyphenated form keeps string order = clock order.
        if parsed.hyphenated().to_string() != device {
            return Err(err());
        }
        Ok(Hlc {
            ms: ms.parse().map_err(|_| err())?,
            counter: counter.parse().map_err(|_| err())?,
            device: parsed,
        })
    }
}

impl Serialize for Hlc {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hlc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// The current wall clock in Unix milliseconds.
pub fn wall_clock_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A remote clock that was too far ahead to be trusted (sync-design §7).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("clock {remote} from device {} is more than 24 h ahead", .remote.device)]
pub struct ClockAhead {
    pub remote: Hlc,
}

/// Issues clocks for one device. The caller persists [`HlcClock::last`] so the
/// clock never goes backwards across restarts.
#[derive(Debug, Clone)]
pub struct HlcClock {
    device: Uuid,
    last: Option<(u64, u16)>,
}

impl HlcClock {
    pub fn new(device: Uuid) -> Self {
        Self { device, last: None }
    }

    /// Resume from the highest clock this device issued or observed.
    pub fn resume(device: Uuid, last: Option<Hlc>) -> Self {
        Self {
            device,
            last: last.map(|h| (h.ms, h.counter)),
        }
    }

    pub fn device(&self) -> Uuid {
        self.device
    }

    pub fn last(&self) -> Option<Hlc> {
        self.last.map(|(ms, c)| Hlc::new(ms, c, self.device))
    }

    /// A new clock, later than every clock issued or observed so far.
    pub fn tick(&mut self, wall_ms: u64) -> Hlc {
        let (ms, counter) = match self.last {
            Some((ms, c)) if ms >= wall_ms => {
                if c >= MAX_COUNTER {
                    (ms + 1, 0)
                } else {
                    (ms, c + 1)
                }
            }
            _ => (wall_ms, 0),
        };
        let ms = ms.min(MAX_MS);
        self.last = Some((ms, counter));
        Hlc::new(ms, counter, self.device)
    }

    /// Move the clock past a clock read from another device, so the next local
    /// change sorts after it. A clock more than [`GUARD_MS`] ahead of `wall_ms`
    /// is not followed; the item still merges, and the caller shows a warning.
    pub fn observe(&mut self, remote: Hlc, wall_ms: u64) -> Result<(), ClockAhead> {
        if remote.ms > wall_ms.saturating_add(GUARD_MS) {
            return Err(ClockAhead { remote });
        }
        if self
            .last
            .is_none_or(|last| (remote.ms, remote.counter) > last)
        {
            self.last = Some((remote.ms, remote.counter));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn text_form_round_trips_and_sorts_like_the_clock() {
        let a = Hlc::new(1_734_500_000_000, 3, dev(0xabc));
        let s = a.to_string();
        assert_eq!(
            s,
            "01734500000000-0003-00000000-0000-0000-0000-000000000abc"
        );
        assert_eq!(s.parse::<Hlc>().unwrap(), a);

        let clocks = [
            Hlc::new(5, 0, dev(9)),
            Hlc::new(5, 1, dev(1)),
            Hlc::new(40, 0, dev(1)),
            Hlc::new(40, 0, dev(2)),
        ];
        for w in clocks.windows(2) {
            assert!(w[0] < w[1]);
            assert!(w[0].to_string() < w[1].to_string());
        }
    }

    #[test]
    fn rejects_malformed_text() {
        for bad in [
            "1734500000000-0003-00000000-0000-0000-0000-000000000abc",
            "01734500000000-3-00000000-0000-0000-0000-000000000abc",
            "01734500000000-0003-00000000-0000-0000-0000-000000000ABC",
            "01734500000000-0003-nope",
        ] {
            assert!(bad.parse::<Hlc>().is_err(), "{bad}");
        }
    }

    #[test]
    fn tick_is_monotonic_even_when_the_wall_clock_goes_back() {
        let mut c = HlcClock::new(dev(1));
        let a = c.tick(1000);
        let b = c.tick(1000);
        let d = c.tick(900);
        let e = c.tick(2000);
        assert!(a < b && b < d && d < e);
        assert_eq!((d.ms, d.counter), (1000, 2));
        assert_eq!((e.ms, e.counter), (2000, 0));
    }

    #[test]
    fn counter_overflow_moves_to_the_next_millisecond() {
        let mut c = HlcClock::resume(dev(1), Some(Hlc::new(1000, MAX_COUNTER, dev(1))));
        let next = c.tick(1000);
        assert_eq!((next.ms, next.counter), (1001, 0));
    }

    #[test]
    fn observe_moves_past_remote_clocks_but_not_far_future_ones() {
        let mut c = HlcClock::new(dev(1));
        c.tick(1000);
        c.observe(Hlc::new(5000, 7, dev(2)), 1000).unwrap();
        let next = c.tick(1000);
        assert!(next > Hlc::new(5000, 7, dev(2)));

        let far = Hlc::new(1000 + GUARD_MS + 1, 0, dev(3));
        assert_eq!(c.observe(far, 1000), Err(ClockAhead { remote: far }));
        assert!(c.tick(1000) < far);
    }
}
