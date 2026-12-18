//! Module `types`: business field types for input contracts. Each checks
//! and normalizes a value; sensitive ones are masked in records; the most
//! specific type that accepts a value is the guess for an unknown field.
//!
//! | type | accepts | normalized |
//! |---|---|---|
//! | `text` | text, numbers | text |
//! | `number`, `integer` | numbers, numeric text | number |
//! | `boolean` | `true`/`false`, also as text | boolean |
//! | `ip` | IPv4/IPv6 address | canonical form |
//! | `email` | `local@domain.tld` | lower case; masked |
//! | `digits` | digits only, configured per field (`options`: `strip`, `length`, `checksum: mod10`, `sensitive`, `mask`); without options the guess for 13–19 digits with a valid mod-10 check digit | digits; sensitive ones shown as `***` or by their `mask` |
//! | `country` | ISO 3166-1 alpha-2 (list of `iso3166.tab`) | upper case |
//! | `currency` | three letters (ISO 4217 format, no list) | upper case |
//! | `language` | two letters (ISO 639-1 format, no list) | lower case |
//! | `date` | `YYYY-MM-DD` (a real day) | as is |
//! | `datetime` | RFC 3339 with offset | as is |
//! | `uuid` | `8-4-4-4-12` hex | lower case |

mod basic;
mod codes;
mod digits;
mod time;

use decyra_sdk::Registry;

decyra_sdk::register!("types", register);

fn register(registry: &mut Registry) {
    basic::register(registry);
    codes::register(registry);
    time::register(registry);
}
