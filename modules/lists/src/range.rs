//! Range keys `FROM..TO` (inclusive) of IPv4 addresses, IPv6 addresses or
//! numbers. Ranges may overlap and nest; they are kept sorted by start
//! with the largest end of each subtree, so a lookup costs O(log n) plus
//! the ranges that hold the value.

use std::net::IpAddr;

/// The bounds of a range key, both of one datatype.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bounds {
    V4(u32, u32),
    V6(u128, u128),
    Number(f64, f64),
}

/// The range a key names: `FROM..TO` with `FROM ≤ TO`, both IPv4, both
/// IPv6 or both finite numbers; `None` otherwise.
pub fn bounds(key: &str) -> Option<Bounds> {
    let (from, to) = key.trim().split_once("..")?;
    let (from, to) = (from.trim(), to.trim());
    let bounds = match (from.parse::<IpAddr>(), to.parse::<IpAddr>()) {
        (Ok(IpAddr::V4(a)), Ok(IpAddr::V4(b))) => Bounds::V4(a.into(), b.into()),
        (Ok(IpAddr::V6(a)), Ok(IpAddr::V6(b))) => Bounds::V6(a.into(), b.into()),
        (Ok(_), _) | (_, Ok(_)) => return None,
        _ => Bounds::Number(number(from)?, number(to)?),
    };
    let ordered = match bounds {
        Bounds::V4(a, b) => a <= b,
        Bounds::V6(a, b) => a <= b,
        Bounds::Number(a, b) => a <= b,
    };
    ordered.then_some(bounds)
}

fn number(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// The ranges of one list and key type, per datatype.
#[derive(Default)]
pub struct Ranges {
    v4: Intervals<u32>,
    v6: Intervals<u128>,
    number: Intervals<f64>,
}

impl Ranges {
    pub fn add(&mut self, bounds: Bounds, entry: usize) {
        match bounds {
            Bounds::V4(a, b) => self.v4.items.push((a, b, entry)),
            Bounds::V6(a, b) => self.v6.items.push((a, b, entry)),
            Bounds::Number(a, b) => self.number.items.push((a, b, entry)),
        }
    }

    /// Ready for lookups once every range is added.
    pub fn seal(&mut self) {
        self.v4.seal();
        self.v6.seal();
        self.number.seal();
    }

    /// The entries whose range holds `value`: an address looks among the
    /// ranges of its family, a number among the number ranges.
    pub fn find(&self, value: &str) -> Vec<usize> {
        let value = value.trim();
        let mut found = Vec::new();
        match value.parse::<IpAddr>() {
            Ok(IpAddr::V4(a)) => self.v4.holding(u32::from(a), &mut found),
            Ok(IpAddr::V6(a)) => self.v6.holding(u128::from(a), &mut found),
            Err(_) => {
                if let Some(n) = number(value) {
                    self.number.holding(n, &mut found);
                }
            }
        }
        found
    }
}

/// Ranges sorted by start; `ends[i]` is the largest end in the subtree
/// whose root is `i` (the middle of its slice).
struct Intervals<T> {
    items: Vec<(T, T, usize)>,
    ends: Vec<T>,
}

impl<T> Default for Intervals<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            ends: Vec::new(),
        }
    }
}

impl<T: PartialOrd + Copy> Intervals<T> {
    fn seal(&mut self) {
        let by_start = |a: &(T, T, usize), b: &(T, T, usize)| a.0.partial_cmp(&b.0);
        self.items
            .sort_by(|a, b| by_start(a, b).unwrap_or(std::cmp::Ordering::Equal));
        self.ends = self.items.iter().map(|i| i.1).collect();
        self.largest_end(0, self.items.len());
    }

    fn largest_end(&mut self, lo: usize, hi: usize) -> Option<T> {
        if lo >= hi {
            return None;
        }
        let mid = lo + (hi - lo) / 2;
        let mut end = self.items[mid].1;
        for sub in [self.largest_end(lo, mid), self.largest_end(mid + 1, hi)] {
            if let Some(sub) = sub.filter(|sub| *sub > end) {
                end = sub;
            }
        }
        self.ends[mid] = end;
        Some(end)
    }

    fn holding(&self, value: T, found: &mut Vec<usize>) {
        self.collect(0, self.items.len(), value, found);
    }

    fn collect(&self, lo: usize, hi: usize, value: T, found: &mut Vec<usize>) {
        if lo >= hi {
            return;
        }
        let mid = lo + (hi - lo) / 2;
        // No range below this node reaches the value.
        if self.ends[mid] < value {
            return;
        }
        self.collect(lo, mid, value, found);
        let (start, end, entry) = self.items[mid];
        // Ranges right of the node start later still.
        if start <= value {
            if value <= end {
                found.push(entry);
            }
            self.collect(mid + 1, hi, value, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_name_ranges_of_one_datatype() {
        let v4 = |a: [u8; 4]| u32::from(std::net::Ipv4Addr::from(a));
        let ten = Bounds::V4(v4([10, 0, 0, 0]), v4([10, 0, 0, 255]));
        assert_eq!(bounds(" 10.0.0.0 .. 10.0.0.255 "), Some(ten));
        assert_eq!(bounds("-1.5..2"), Some(Bounds::Number(-1.5, 2.0)));
        assert!(matches!(
            bounds("2001:db8::..2001:db8::ff"),
            Some(Bounds::V6(..))
        ));
        for wrong in [
            "10.0.0.9..10.0.0.1",
            "10.0.0.1..::1",
            "1..x",
            "5",
            "1..inf",
            "1..10.0.0.1",
        ] {
            assert_eq!(bounds(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn nested_and_overlapping_ranges_are_all_found() {
        let mut ranges = Ranges::default();
        let spans = [
            (0.0, 100.0),
            (10.0, 20.0),
            (15.0, 30.0),
            (40.0, 50.0),
            (20.0, 20.0),
        ];
        for (i, (a, b)) in spans.into_iter().enumerate() {
            ranges.add(Bounds::Number(a, b), i);
        }
        ranges.seal();
        let at = |v: &str| {
            let mut found = ranges.find(v);
            found.sort_unstable();
            found
        };
        assert_eq!(at("20"), [0, 1, 2, 4]);
        assert_eq!(at("35"), [0]);
        assert_eq!(at("100"), [0]);
        assert_eq!(at("100.5"), Vec::<usize>::new());
        assert_eq!(
            at("10.0.0.1"),
            Vec::<usize>::new(),
            "an address is no number"
        );
    }
}
