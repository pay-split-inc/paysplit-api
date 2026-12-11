//! Checks for what people type into forms.

use domain::shared::{
    amount::{Amount, AmountError},
    label::{Label, LabelError},
};

use crate::error::{FieldCode, FieldError};

pub fn label<const MAX: usize>(field: &'static str, raw: &str) -> Result<Label<MAX>, FieldError> {
    Label::parse(raw).map_err(|err| match err {
        LabelError::Empty => FieldError::new(field, FieldCode::Required, "Fill this in."),
        LabelError::TooLong => {
            let message = format!("Use at most {MAX} characters.");
            FieldError::new(field, FieldCode::TooLong, message)
        }
        LabelError::BadCharacter => FieldError::new(
            field,
            FieldCode::Invalid,
            "This has a character we can't use.",
        ),
    })
}

/// Blank counts as missing.
pub fn optional_label<const MAX: usize>(
    field: &'static str,
    raw: Option<&str>,
) -> Result<Option<Label<MAX>>, FieldError> {
    raw.filter(|raw| !raw.trim().is_empty())
        .map(|raw| label(field, raw))
        .transpose()
}

pub fn amount(field: &'static str, kobo: i64) -> Result<Amount, FieldError> {
    Amount::from_kobo(kobo).map_err(|err| {
        let message = match err {
            AmountError::NotPositive => "Enter an amount above zero.",
            AmountError::TooLarge => "That amount is too large.",
        };
        FieldError::new(field, FieldCode::Invalid, message)
    })
}

/// One answer that lists every bad field.
pub fn bad<const N: usize>(errors: [Option<FieldError>; N]) -> crate::error::ApiError {
    crate::error::ApiError::InvalidFields(errors.into_iter().flatten().collect())
}
