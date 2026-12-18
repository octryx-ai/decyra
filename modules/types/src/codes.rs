//! Codes and identifiers: IP addresses, countries, currencies, languages,
//! e-mail addresses, UUIDs.

use std::net::IpAddr;

use decyra_sdk::{FieldType, Registry};
use serde_json::{Value, json};

/// ISO 3166-1 alpha-2, from the tz database (`iso3166.tab`).
const COUNTRIES: &str = concat!(
    "AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR ",
    "BS BT BV BW BY BZ CA CC CD CF CG CH CI CK CL CM CN CO CR CU CV CW CX CY CZ DE DJ DK DM DO DZ ",
    "EC EE EG EH ER ES ET FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW ",
    "GY HK HM HN HR HT HU ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY ",
    "KZ LA LB LC LI LK LR LS LT LU LV LY MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV ",
    "MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY ",
    "QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ TC TD TF TG ",
    "TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM US UY UZ VA VC VE VG VI VN VU WF WS YE YT ZA ZM ",
    "ZW",
);

pub(crate) fn register(registry: &mut Registry) {
    registry.field_type(Ip);
    registry.field_type(Country);
    registry.field_type(Letters("currency", 3, true, 40));
    registry.field_type(Letters("language", 2, false, 30));
    registry.field_type(Email);
    registry.field_type(crate::digits::Digits::guess());
    registry.field_type(Uuid);
}

fn text(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .map(str::trim)
        .ok_or_else(|| "not text".to_owned())
}

struct Ip;

impl FieldType for Ip {
    fn kind(&self) -> &'static str {
        "ip"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "anyOf": [{"format": "ipv4"}, {"format": "ipv6"}]})
    }
    fn specificity(&self) -> u8 {
        80
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let address: IpAddr = text(value)?.parse().map_err(|_| "not an IP address")?;
        Ok(json!(address.to_string()))
    }
}

struct Country;

impl FieldType for Country {
    fn kind(&self) -> &'static str {
        "country"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "pattern": "^[A-Za-z]{2}$"})
    }
    fn specificity(&self) -> u8 {
        45
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let code = text(value)?.to_ascii_uppercase();
        let known = code.len() == 2 && COUNTRIES.split(' ').any(|c| c == code);
        known
            .then(|| json!(code))
            .ok_or_else(|| "not an ISO country code".into())
    }
}

/// `n` ASCII letters, e.g. a currency (format only, no list).
struct Letters(&'static str, usize, bool, u8);

impl FieldType for Letters {
    fn kind(&self) -> &'static str {
        self.0
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "pattern": format!("^[A-Za-z]{{{}}}$", self.1)})
    }
    fn specificity(&self) -> u8 {
        self.3
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let code = text(value)?;
        if code.len() != self.1 || !code.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(format!("not {} letters", self.1));
        }
        let code = if self.2 {
            code.to_ascii_uppercase()
        } else {
            code.to_ascii_lowercase()
        };
        Ok(json!(code))
    }
}

struct Email;

impl FieldType for Email {
    fn kind(&self) -> &'static str {
        "email"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "format": "email"})
    }
    fn specificity(&self) -> u8 {
        75
    }
    fn sensitive(&self) -> bool {
        true
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let address = text(value)?.to_lowercase();
        let valid = match address.split_once('@') {
            Some((local, domain)) => {
                !local.is_empty()
                    && domain.contains('.')
                    && !domain.starts_with('.')
                    && !domain.ends_with('.')
                    && !domain.contains('@')
                    && !address.contains(char::is_whitespace)
            }
            None => false,
        };
        valid
            .then(|| json!(address))
            .ok_or_else(|| "not an e-mail address".into())
    }
    fn mask(&self, value: &Value) -> Value {
        let domain = value
            .as_str()
            .and_then(|a| a.split_once('@'))
            .map_or("", |(_, d)| d);
        json!(format!("***@{domain}"))
    }
}

struct Uuid;

impl FieldType for Uuid {
    fn kind(&self) -> &'static str {
        "uuid"
    }
    fn schema(&self) -> Value {
        json!({"type": "string", "format": "uuid"})
    }
    fn specificity(&self) -> u8 {
        85
    }
    fn check(&self, value: &Value) -> Result<Value, String> {
        let id = text(value)?.to_ascii_lowercase();
        let groups: Vec<&str> = id.split('-').collect();
        let lengths: Vec<usize> = groups.iter().map(|g| g.len()).collect();
        let valid = lengths == [8, 4, 4, 4, 12]
            && groups
                .iter()
                .all(|g| g.bytes().all(|b| b.is_ascii_hexdigit()));
        valid.then(|| json!(id)).ok_or_else(|| "not a UUID".into())
    }
}
