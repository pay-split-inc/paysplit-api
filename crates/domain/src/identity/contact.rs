/// A country, as two capital letters such as `NG`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Country(String);

/// A phone number in international form, such as `+2348034567890`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phone(String);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a country code")]
pub struct InvalidCountry;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a phone number for that country")]
pub struct InvalidPhone;

impl Country {
    pub fn parse(raw: &str) -> Result<Self, InvalidCountry> {
        let code = raw.trim().to_ascii_uppercase();
        let valid = code.len() == 2 && code.bytes().all(|b| b.is_ascii_uppercase());

        valid
            .then_some(Self(
                rust_iso3166::from_alpha2(code.as_str())
                    .ok_or(InvalidCountry)?
                    .alpha2
                    .to_owned(),
            ))
            .ok_or(InvalidCountry)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Phone {
    /// Nigerian numbers may also be written the local way: `0803 456 7890`.
    /// Elsewhere, only the international form is understood.
    pub fn parse(raw: &str, country: &Country) -> Result<Self, InvalidPhone> {
        let plus = raw.trim_start().starts_with('+');
        let digits: String = raw.chars().filter(char::is_ascii_digit).collect();
        let tidy = raw
            .chars()
            .all(|c| c.is_ascii_digit() || " +-()".contains(c));
        if !tidy {
            return Err(InvalidPhone);
        }
        if country.as_str() == "NG" {
            let local = match (plus, digits.len()) {
                (true, 13) => digits.strip_prefix("234"),
                (false, 11) => digits.strip_prefix('0'),
                (false, 10) => Some(digits.as_str()),
                _ => None,
            };
            // Mobile numbers start with 7, 8 or 9 after the 0.
            let local = local.filter(|local| local.starts_with(['7', '8', '9']));
            return local
                .map(|local| Self(format!("+234{local}")))
                .ok_or(InvalidPhone);
        }
        let valid = plus && (8..=15).contains(&digits.len()) && !digits.starts_with('0');
        valid
            .then(|| Self(format!("+{digits}")))
            .ok_or(InvalidPhone)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::{Country, Phone};

    fn phone(raw: &str, country: &str) -> Option<String> {
        let country = Country::parse(country).expect("valid");
        Phone::parse(raw, &country)
            .ok()
            .map(|phone| phone.as_str().to_owned())
    }

    #[test]
    fn nigerian_numbers_in_any_usual_form() {
        for raw in [
            "+234 803 456 7890",
            "08034567890",
            "803 456 7890",
            "0803-456-7890",
        ] {
            assert_eq!(phone(raw, "ng").as_deref(), Some("+2348034567890"), "{raw}");
        }
        for bad in [
            "0103456789",
            "+44 7700 900123",
            "0803456789",
            "080345678901",
            "0803a567890",
        ] {
            assert_eq!(phone(bad, "NG"), None, "{bad}");
        }
    }

    #[test]
    fn elsewhere_only_the_international_form() {
        assert_eq!(
            phone("+44 7700 900123", "GB").as_deref(),
            Some("+447700900123")
        );
        assert_eq!(phone("07700 900123", "GB"), None);
        for bad in ["", "N", "NGA", "N1"] {
            assert!(Country::parse(bad).is_err(), "{bad}");
        }
    }
}
