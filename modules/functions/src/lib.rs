//! Module `functions`: general functions for scripts and expressions.
//! Texts are hashed and encoded as their UTF-8 bytes; hex is lower case.
//! Wrong argument types fail as Rhai's "function not found"; invalid input is
//! a script error that names the function (`base64_decode: not valid
//! base64 ...`) and not the value, except where `()` is documented and for
//! networks (configuration, not request data).
//!
//! Hashes and ids (`hash.rs`):
//! - `hmac_sha256(key, msg)`: HMAC-SHA-256 as hex; `hmac_sha256_b64(key,
//!   msg)`: the same as standard base64 with padding.
//! - `md5(text)`: MD5 as hex. `md5_utf16be(text)`: MD5 of the UTF-16BE bytes
//!   (two bytes per code unit, surrogate pairs above U+FFFF, no byte order
//!   mark) as hex.
//! - `uuid_v5(namespace, name)`: the version 5 UUID (RFC 9562) of `name` in
//!   the namespace UUID given as text, lower case with hyphens.
//! - `sha256(text)` is in module `text`.
//!
//! Encodings (`encode.rs`) of the UTF-8 bytes. Decoding is strict (no
//! whitespace, exact padding) and the bytes must be UTF-8:
//! - `base64_encode` / `base64_decode`: standard alphabet, with padding.
//! - `base64url_encode` / `base64url_decode`: URL-safe alphabet, no padding.
//! - `base32_encode` / `base32_decode`: RFC 4648 upper-case alphabet, with
//!   padding.
//!
//! Text (`text.rs`):
//! - `fold(text)`: NFKD, combining marks (Unicode category M) dropped, each
//!   character in lower case: `"Zürich"` is `"zurich"`, `"ﬁ"` is `"fi"`.
//! - `regex_match(text, pattern)`: whether the pattern matches anywhere
//!   (`^...$` for the whole text). `regex_find(text, pattern)`: the first
//!   match, or `()`. `regex_replace(text, pattern, with)`: every match
//!   replaced; `$1` and `${name}` in `with` insert groups, `$$` is a `$`.
//!   Syntax of the `regex` crate; a pattern with look-around or a
//!   back-reference runs on `fancy-regex` (`decyra_sdk::pattern`). Each
//!   thread keeps up to 256 compiled patterns and empties the cache when full.
//! - `starts_with_any(text, prefixes)`: whether the text starts with one of
//!   the prefixes (a list or table of texts); one call instead of a closure
//!   per prefix (`prefixes.some(|p| text.starts_with(p))`).
//!
//! Time in UTC, as milliseconds since the Unix epoch (`time.rs`):
//! - `now_ms()`.
//! - `parse_time(text)`: an RFC 3339 timestamp with `Z` or an offset (jiff's
//!   parser, which also takes a space for the `T`); digits below the
//!   millisecond are cut toward zero.
//! - `format_time(ms)`: `YYYY-MM-DDTHH:MM:SS.sssZ`, always three digits.
//! - `day_of_week(ms)`: 1 (Monday) to 7 (Sunday); `hour_of_day(ms)`: 0 to 23;
//!   `date_of(ms)`: `YYYY-MM-DD`.
//!
//! Numbers (`geo.rs`); integers and floats are both accepted:
//! - `haversine_km(lat1, lon1, lat2, lon2)`: the great-circle distance in km
//!   between two points in degrees, on a sphere of radius 6371 km.
//! - `pack_f32_le_b64(values)`: an array (or list table) of numbers, each
//!   rounded to float32 and written as 4 bytes little-endian, the bytes as
//!   standard base64 with padding.
//!
//! IP addresses (`ip.rs`):
//! - `ip_parse(text)`: the address in standard form (IPv6 compressed and lower
//!   case as RFC 5952), or `()` when the text is not an address.
//! - `ip_version(text)`: 4, 6, or `()` when the text is not an address.
//! - `ip_is_private(text)`: whether the address is loopback, link-local,
//!   private (RFC 1918), shared (100.64.0.0/10) or unique local (`fc00::/7`).
//!
//! Networks (`cidr.rs`), read as Python's `ipaddress.ip_network(text,
//! strict=False)`: host bits cleared, no prefix means one address, an IPv4
//! prefix may be a netmask or hostmask; zone ids (`%eth0`) are rejected.
//! Written as Python's `str` (IPv6 as RFC 5952, IPv4-mapped as
//! `::ffff:a.b.c.d` like Python 3.13 and later). IPv4 and IPv6 are separate:
//! - `cidr_normalize(text)`: `"10.1.2.3/8"` is `"10.0.0.0/8"`.
//! - `cidr_merge(list)`: overlapping and adjacent networks collapsed as
//!   Python's `collapse_addresses`, IPv4 first, each family sorted.
//! - `ip_in(ip, cidr)` and `ip_in(ip, list)`: whether a network contains the
//!   address; false across families.
//! - `cidr_index(list)`: an index for many lookups (type `CidrIndex`, only
//!   within one script); `cidr_lookup(index, ip)`: the containing network
//!   with the longest prefix, normalized, or `()`.
//!
//!   An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) counts as its IPv4
//!   address (Python's `in` would say false); text that is not an address is
//!   an error. Arrays and list tables are both lists. An invalid network is an
//!   error that names it and, in a list, its index.

use decyra_sdk::{Registry, ScriptPackage};
use rhai::EvalAltResult;

mod cidr;
mod compress;
mod encode;
mod geo;
mod hash;
mod ip;
mod text;
mod time;

decyra_sdk::register!("functions", register);

fn register(registry: &mut Registry) {
    registry.script_package(Functions);
}

struct Functions;

impl ScriptPackage for Functions {
    fn register(&self, engine: &mut rhai::Engine) {
        cidr::register(engine);
        compress::register(engine);
        encode::register(engine);
        geo::register(engine);
        hash::register(engine);
        ip::register(engine);
        text::register(engine);
        time::register(engine);
    }
}

type Result<T> = std::result::Result<T, Box<EvalAltResult>>;

/// The message of a script error: `name: message`.
fn error(name: &str, message: impl std::fmt::Display) -> String {
    format!("{name}: {message}")
}
