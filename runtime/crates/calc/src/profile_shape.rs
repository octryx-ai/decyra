//! Column positions shared by native and compatibility profile readers.
type Res<T> = Result<T, String>;
fn fail<T>(message: &str) -> Res<T> {
    Err(format!("formula: {message}"))
}

pub(crate) enum From {
    /// A position of the row the field's own reader gives, and how it is read.
    At(usize, Read),
    /// Part `n` (from 1) of the key, split at the separator.
    KeyPart(usize),
}

#[derive(Clone, Copy)]
pub(crate) enum Read {
    AsStored,
    Time,
    Count,
}

/// Where a reader of each kind puts what.
pub(crate) struct Shape<'a> {
    pub rows: &'a str,
    pub outcomes: &'a [String],
    pub attributes: &'a [String],
    pub sums: usize,
}

type Position = Res<Option<From>>;

// The positions are what `position` gives, so they share its type.
#[allow(clippy::unnecessary_wraps)]
fn at(i: usize, read: Read) -> Position {
    Ok(Some(From::At(i, read)))
}

fn no_column(from: &str) -> Position {
    fail(&format!("PROFILE_ROWS: no column `from: {from}`"))
}

impl Shape<'_> {
    /// The position of `from` (or of the attribute `name`); `None` for a
    /// payload field of `recent`.
    pub fn position(&self, from: &str, name: &str) -> Position {
        if let Some(n) = from.strip_prefix("key.") {
            return n
                .parse()
                .map_or_else(|_| no_column(from), |n| Ok(Some(From::KeyPart(n))));
        }
        match (self.rows, from) {
            ("recent", "time") => at(0, Read::Time),
            ("recent", "") => Ok(None),
            ("outcomesByKey" | "counters", "key") | ("bucketsByKey", "bucket") => {
                at(0, Read::AsStored)
            }
            ("recent", "id") | ("bucketsByKey", "key") | ("counters", "value") => {
                at(1, Read::AsStored)
            }
            ("outcomesByKey", f) => self.outcome(f, name),
            ("bucketsByKey", "n") => at(2, Read::Count),
            ("bucketsByKey", f) => self.bucket(f),
            (rows, f) => fail(&format!(
                "PROFILE_ROWS: no column `from: {f}` for rows `{rows}`"
            )),
        }
    }

    /// A column of an outcome row `[key, first, last, count, per outcome
    /// first, last, count, attributes…]`.
    fn outcome(&self, from: &str, name: &str) -> Position {
        let outcomes = self.outcomes.len();
        match from {
            "first" => at(1, Read::Time),
            "last" => at(2, Read::Time),
            "count" => at(3, Read::Count),
            "" => match self.attributes.iter().position(|a| a == name) {
                Some(i) => at(4 + 3 * outcomes + i, Read::AsStored),
                None => fail(&format!(
                    "PROFILE_ROWS: '{name}' is no attribute of the layout"
                )),
            },
            f => {
                let Some((o, part)) = f.split_once('.') else {
                    return no_column(f);
                };
                let Some(k) = self.outcomes.iter().position(|x| x == o) else {
                    return no_column(f);
                };
                let base = 4 + 3 * k;
                match part {
                    "first" => at(base, Read::Time),
                    "last" => at(base + 1, Read::Time),
                    "count" => at(base + 2, Read::Count),
                    _ => no_column(f),
                }
            }
        }
    }

    /// `sum.N`, `<Outcome>.n`, `<Outcome>.sum.N` of a bucket row
    /// `[bucket, key, n, sums…, per outcome n, sums…]`.
    fn bucket(&self, from: &str) -> Position {
        let sum = |n: &str| {
            n.parse::<usize>()
                .ok()
                .filter(|n| (1..=self.sums).contains(n))
        };
        if let Some(n) = from.strip_prefix("sum.") {
            return sum(n).map_or_else(|| no_column(from), |n| at(2 + n, Read::AsStored));
        }
        let Some((o, rest)) = from.split_once('.') else {
            return no_column(from);
        };
        let Some(k) = self.outcomes.iter().position(|x| x == o) else {
            return no_column(from);
        };
        let base = 3 + self.sums + k * (1 + self.sums);
        match rest.strip_prefix("sum.") {
            None if rest == "n" => at(base, Read::Count),
            Some(n) => sum(n).map_or_else(|| no_column(from), |n| at(base + n, Read::AsStored)),
            None => no_column(from),
        }
    }
}
