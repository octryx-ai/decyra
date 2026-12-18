//! `complete(entry, field, seconds[, t])`: whether a field of a
//! `profile_read` entry covers the last `seconds` up to `t` (default now,
//! epoch seconds): `complete`, or `partial` with `since` at least `seconds`
//! before `t`. `absent`, an unread profile or an unknown `since` is false.

// Rhai passes registered arguments by value; borrowing is not an option.
#![allow(clippy::needless_pass_by_value)]

use std::time::{SystemTime, UNIX_EPOCH};

use rhai::{Dynamic, ImmutableString};

use super::{map, num};

pub(super) fn complete_now(entry: Dynamic, field: ImmutableString, seconds: Dynamic) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_secs_f64());
    complete(entry, field, seconds, Dynamic::from(now))
}

pub(super) fn complete(
    entry: Dynamic,
    field: ImmutableString,
    seconds: Dynamic,
    t: Dynamic,
) -> bool {
    let state = map(&entry)
        .and_then(|entry| entry.get("fields").and_then(map))
        .and_then(|fields| fields.get(field.as_str()).and_then(map));
    let (Some(state), Some(seconds), Some(t)) = (state, num(&seconds), num(&t)) else {
        return false;
    };
    let text = |value: &Dynamic| value.clone().into_immutable_string().ok();
    match state.get("state").and_then(text).as_deref() {
        Some("complete") => true,
        Some("partial") => {
            (state.get("since").and_then(num)).is_some_and(|since| t - since >= seconds)
        }
        _ => false,
    }
}
