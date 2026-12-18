//! Check digits over a digit sequence, shared by the modules that check or
//! detect digit keys (field types, list keys).

/// The mod-10 (Luhn) check over `digits` (values 0–9), the check digit last.
pub fn mod10(digits: &[u8]) -> bool {
    let sum: u32 = (digits.iter().rev().enumerate())
        .map(|(i, &d)| {
            let d = u32::from(d);
            match (i % 2 == 1, d * 2) {
                (true, twice) if twice > 9 => twice - 9,
                (true, twice) => twice,
                (false, _) => d,
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::mod10;

    fn digits(text: &str) -> Vec<u8> {
        text.bytes().map(|b| b - b'0').collect()
    }

    #[test]
    fn mod10_accepts_valid_check_digits_only() {
        assert!(mod10(&digits("79927398713")));
        assert!(!mod10(&digits("79927398710")));
        assert!(mod10(&digits("0")));
    }
}
