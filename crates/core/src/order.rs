//! Fractional index order keys (domain-model §3).
//!
//! A key is an "integer part" (a head letter giving its length, then base-62
//! digits) followed by an optional fraction that never ends in `0`. Keys
//! compare as plain byte strings, so moving one item rewrites only that item.
//! This follows the widely used `fractional-indexing` scheme, so keys look
//! like `a0`, `a1`, `a0V`.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const ZERO: u8 = b'0';
const LAST: u8 = b'z';
/// The smallest integer part; no key may be this alone.
const SMALLEST_INTEGER: &str = "A00000000000000000000000000";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OrderError {
    #[error("invalid order key {0:?}")]
    Invalid(String),
    #[error("order keys out of order: {0:?} is not before {1:?}")]
    NotBefore(String, String),
    #[error("no key fits there")]
    Exhausted,
}

/// A validated order key.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OrderKey(String);

impl OrderKey {
    pub fn parse(s: &str) -> Result<Self, OrderError> {
        validate(s.as_bytes()).map_err(|_| OrderError::Invalid(s.to_owned()))?;
        Ok(Self(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The key for the first item in an empty list.
    pub fn first() -> Self {
        Self("a0".to_owned())
    }

    /// A key strictly between `before` and `after`; `None` means "no bound".
    pub fn between(
        before: Option<&OrderKey>,
        after: Option<&OrderKey>,
    ) -> Result<Self, OrderError> {
        key_between(
            before.map(|k| k.0.as_bytes()),
            after.map(|k| k.0.as_bytes()),
        )
        .map(Self)
    }

    /// A key after `last` (at the end of a list whose last key is `last`).
    pub fn after(last: Option<&OrderKey>) -> Self {
        Self::between(last, None).expect("a key after any valid key exists")
    }

    /// `n` increasing keys strictly between `before` and `after`.
    pub fn n_between(
        before: Option<&OrderKey>,
        after: Option<&OrderKey>,
        n: usize,
    ) -> Result<Vec<Self>, OrderError> {
        let mut out: Vec<Self> = Vec::with_capacity(n);
        for _ in 0..n {
            let next = Self::between(out.last().or(before), after)?;
            out.push(next);
        }
        Ok(out)
    }
}

impl fmt::Debug for OrderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OrderKey({})", self.0)
    }
}

impl fmt::Display for OrderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for OrderKey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for OrderKey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        OrderKey::parse(&s).map_err(serde::de::Error::custom)
    }
}

fn digit_value(b: u8) -> Option<usize> {
    DIGITS.iter().position(|&d| d == b)
}

fn integer_length(head: u8) -> Option<usize> {
    match head {
        b'a'..=b'z' => Some((head - b'a') as usize + 2),
        b'A'..=b'Z' => Some((b'Z' - head) as usize + 2),
        _ => None,
    }
}

fn integer_part(key: &[u8]) -> Result<&[u8], ()> {
    let len = integer_length(*key.first().ok_or(())?).ok_or(())?;
    if len > key.len() {
        return Err(());
    }
    Ok(&key[..len])
}

fn validate(key: &[u8]) -> Result<(), ()> {
    if key == SMALLEST_INTEGER.as_bytes() {
        return Err(());
    }
    if !key.iter().all(|&b| digit_value(b).is_some()) {
        return Err(());
    }
    let int = integer_part(key)?;
    let frac = &key[int.len()..];
    if frac.last() == Some(&ZERO) {
        return Err(());
    }
    Ok(())
}

/// A digit string strictly between fractions `a` and `b` (`b = None`: no upper
/// bound). Neither may end in `0`.
fn midpoint(a: &[u8], b: Option<&[u8]>) -> Vec<u8> {
    if let Some(b) = b {
        let mut n = 0;
        while a.get(n).copied().unwrap_or(ZERO) == b[n] {
            n += 1;
        }
        if n > 0 {
            let mut out = b[..n].to_vec();
            out.extend(midpoint(a.get(n..).unwrap_or(&[]), Some(&b[n..])));
            return out;
        }
    }
    let digit_a = a.first().map_or(0, |&d| digit_value(d).unwrap());
    let digit_b = b.map_or(DIGITS.len(), |b| digit_value(b[0]).unwrap());
    if digit_b - digit_a > 1 {
        let mid = (digit_a + digit_b).div_ceil(2);
        vec![DIGITS[mid]]
    } else if let Some(b) = b.filter(|b| b.len() > 1) {
        vec![b[0]]
    } else {
        let mut out = vec![DIGITS[digit_a]];
        out.extend(midpoint(a.get(1..).unwrap_or(&[]), None));
        out
    }
}

fn increment_integer(x: &[u8]) -> Option<Vec<u8>> {
    let head = x[0];
    let mut digs = x[1..].to_vec();
    let mut carry = true;
    for d in digs.iter_mut().rev() {
        let v = digit_value(*d).unwrap() + 1;
        if v == DIGITS.len() {
            *d = ZERO;
        } else {
            *d = DIGITS[v];
            carry = false;
            break;
        }
    }
    if !carry {
        let mut out = vec![head];
        out.extend(digs);
        return Some(out);
    }
    match head {
        b'Z' => Some(vec![b'a', ZERO]),
        b'z' => None,
        _ => {
            let h = head + 1;
            if h > b'a' {
                digs.push(ZERO);
            } else {
                digs.pop();
            }
            let mut out = vec![h];
            out.extend(digs);
            Some(out)
        }
    }
}

fn decrement_integer(x: &[u8]) -> Option<Vec<u8>> {
    let head = x[0];
    let mut digs = x[1..].to_vec();
    let mut borrow = true;
    for d in digs.iter_mut().rev() {
        let v = digit_value(*d).unwrap();
        if v == 0 {
            *d = LAST;
        } else {
            *d = DIGITS[v - 1];
            borrow = false;
            break;
        }
    }
    if !borrow {
        let mut out = vec![head];
        out.extend(digs);
        return Some(out);
    }
    match head {
        b'a' => Some(vec![b'Z', LAST]),
        b'A' => None,
        _ => {
            let h = head - 1;
            if h < b'Z' {
                digs.push(LAST);
            } else {
                digs.pop();
            }
            let mut out = vec![h];
            out.extend(digs);
            Some(out)
        }
    }
}

fn key_between(a: Option<&[u8]>, b: Option<&[u8]>) -> Result<String, OrderError> {
    let show = |k: &[u8]| String::from_utf8_lossy(k).into_owned();
    for k in [a, b].into_iter().flatten() {
        validate(k).map_err(|_| OrderError::Invalid(show(k)))?;
    }
    if let (Some(a), Some(b)) = (a, b)
        && a >= b
    {
        return Err(OrderError::NotBefore(show(a), show(b)));
    }
    let out = match (a, b) {
        (None, None) => b"a0".to_vec(),
        (None, Some(b)) => {
            let ib = integer_part(b).unwrap();
            let fb = &b[ib.len()..];
            if ib == SMALLEST_INTEGER.as_bytes() {
                let mut out = ib.to_vec();
                out.extend(midpoint(&[], Some(fb)));
                out
            } else if ib.len() < b.len() {
                ib.to_vec()
            } else {
                decrement_integer(ib).ok_or(OrderError::Exhausted)?
            }
        }
        (Some(a), None) => {
            let ia = integer_part(a).unwrap();
            let fa = &a[ia.len()..];
            match increment_integer(ia) {
                Some(i) => i,
                None => {
                    let mut out = ia.to_vec();
                    out.extend(midpoint(fa, None));
                    out
                }
            }
        }
        (Some(a), Some(b)) => {
            let ia = integer_part(a).unwrap();
            let fa = &a[ia.len()..];
            let ib = integer_part(b).unwrap();
            let fb = &b[ib.len()..];
            if ia == ib {
                let mut out = ia.to_vec();
                out.extend(midpoint(fa, Some(fb)));
                out
            } else {
                let i = increment_integer(ia).ok_or(OrderError::Exhausted)?;
                if i.as_slice() < b {
                    i
                } else {
                    let mut out = ia.to_vec();
                    out.extend(midpoint(fa, None));
                    out
                }
            }
        }
    };
    Ok(String::from_utf8(out).expect("digits are ASCII"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(s: &str) -> OrderKey {
        OrderKey::parse(s).unwrap()
    }

    fn between(a: Option<&str>, b: Option<&str>) -> String {
        OrderKey::between(a.map(k).as_ref(), b.map(k).as_ref())
            .unwrap()
            .0
    }

    #[test]
    fn matches_the_reference_scheme() {
        // Values from the fractional-indexing reference implementation.
        assert_eq!(between(None, None), "a0");
        assert_eq!(between(None, Some("a0")), "Zz");
        assert_eq!(between(Some("a0"), None), "a1");
        assert_eq!(between(Some("a1"), None), "a2");
        assert_eq!(between(Some("a0"), Some("a1")), "a0V");
        assert_eq!(between(Some("a1"), Some("a2")), "a1V");
        assert_eq!(between(Some("a0V"), Some("a1")), "a0l");
        assert_eq!(between(Some("Zz"), Some("a0")), "ZzV");
        assert_eq!(between(Some("Zz"), Some("a1")), "a0");
        assert_eq!(between(None, Some("Y00")), "Xzzz");
        assert_eq!(between(Some("bzz"), None), "c000");
        assert_eq!(between(Some("a0"), Some("a0V")), "a0G");
        assert_eq!(between(Some("a0"), Some("a0G")), "a08");
        assert_eq!(between(Some("b125"), Some("b129")), "b127");
        assert_eq!(between(Some("a0"), Some("a1V")), "a1");
        assert_eq!(between(Some("Zz"), Some("a01")), "a0");
        assert_eq!(between(None, Some("a0V")), "a0");
        assert_eq!(between(None, Some("b999")), "b99");
        assert_eq!(
            between(Some("zzzzzzzzzzzzzzzzzzzzzzzzzzz"), None),
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzV"
        );
    }

    #[test]
    fn rejects_bad_keys_and_bounds() {
        for bad in ["", "a", "a00", "A00000000000000000000000000", "a0 ", "b0"] {
            assert!(OrderKey::parse(bad).is_err(), "{bad:?}");
        }
        assert!(OrderKey::between(Some(&k("a1")), Some(&k("a0"))).is_err());
        assert!(OrderKey::between(Some(&k("a1")), Some(&k("a1"))).is_err());
    }

    #[test]
    fn repeated_insertion_keeps_order() {
        // Always insert right after the first key, then always at the front.
        let mut keys = vec![OrderKey::first(), OrderKey::after(Some(&OrderKey::first()))];
        for _ in 0..200 {
            let mid = OrderKey::between(Some(&keys[0]), Some(&keys[1])).unwrap();
            keys.insert(1, mid);
        }
        for _ in 0..200 {
            let front = OrderKey::between(None, Some(&keys[0])).unwrap();
            keys.insert(0, front);
        }
        for w in keys.windows(2) {
            assert!(w[0] < w[1], "{:?} !< {:?}", w[0], w[1]);
        }
    }

    #[test]
    fn n_between_gives_increasing_keys() {
        let keys = OrderKey::n_between(None, None, 100).unwrap();
        assert_eq!(keys[0].as_str(), "a0");
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        let inner = OrderKey::n_between(Some(&k("a0")), Some(&k("a1")), 5).unwrap();
        assert!(inner.iter().all(|x| x > &k("a0") && x < &k("a1")));
        assert!(inner.windows(2).all(|w| w[0] < w[1]));
    }
}
