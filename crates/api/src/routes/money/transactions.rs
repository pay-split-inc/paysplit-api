use application::ledger::{DayFlow, Movement, MovementDetail, Movements};
use axum::{
    Json,
    extract::{RawQuery, State},
    http::header,
    response::IntoResponse,
};
use domain::ledger::{TransactionId, TransactionKind};
use serde::Serialize;
use time::{Date, Month, OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::{
    AppState,
    error::{ApiError, FieldCode, FieldError},
    path_id::PathId,
    signed_in::SignedIn,
};

#[derive(Debug, Serialize)]
pub struct TransactionBody {
    id: Uuid,
    kind: &'static str,
    amount_kobo: i64,
    wallet_name: Option<String>,
    beneficiary_name: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

#[derive(Debug, Serialize)]
pub struct TransactionList {
    transactions: Vec<TransactionBody>,
}

impl From<Movement> for TransactionBody {
    fn from(movement: Movement) -> Self {
        Self {
            id: movement.id.0,
            kind: movement.kind.as_str(),
            amount_kobo: movement.amount.kobo(),
            wallet_name: movement.wallet,
            beneficiary_name: movement.beneficiary,
            created_at: movement.created_at,
        }
    }
}

/// `GET /v1/transactions`
pub async fn list(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
) -> Result<Json<TransactionList>, ApiError> {
    let movements = state.movements.list(identity.user).await?;
    let transactions = movements.into_iter().map(TransactionBody::from).collect();
    Ok(Json(TransactionList { transactions }))
}

#[derive(Debug, Serialize)]
pub struct DetailBody {
    transaction: TransactionBody,
    reference: String,
    run_id: Option<Uuid>,
    rule_name: Option<String>,
    transfer_status: Option<String>,
    provider_reference: Option<String>,
}

impl From<MovementDetail> for DetailBody {
    fn from(detail: MovementDetail) -> Self {
        Self {
            transaction: detail.movement.into(),
            reference: detail.reference,
            run_id: detail.run.map(|run| run.0),
            rule_name: detail.rule_name,
            transfer_status: detail.transfer_status,
            provider_reference: detail.provider_reference,
        }
    }
}

/// `GET /v1/transactions/{id}`
pub async fn find(
    SignedIn(identity): SignedIn,
    PathId(id): PathId,
    State(state): State<AppState>,
) -> Result<Json<DetailBody>, ApiError> {
    let found = state
        .movements
        .find(identity.user, TransactionId(id))
        .await?;
    Ok(Json(found.ok_or(ApiError::NotFound)?.into()))
}

/// What happened, in words.
fn description(movement: &Movement) -> String {
    let wallet = movement.wallet.as_deref().unwrap_or("a wallet");
    let beneficiary = movement.beneficiary.as_deref().unwrap_or("a beneficiary");
    match movement.kind {
        TransactionKind::SalaryReceived => "Salary received".to_owned(),
        TransactionKind::WalletAllocation => format!("To {wallet}"),
        TransactionKind::WalletReturn => format!("Back from {wallet}"),
        TransactionKind::PayoutStarted => format!("Sending to {beneficiary}"),
        TransactionKind::PayoutCompleted => format!("Arrived at {beneficiary}"),
        TransactionKind::PayoutFailed => format!("Transfer to {beneficiary} failed, returned"),
    }
}

/// One CSV field. Quoted when it must be, and never something a spreadsheet would run as
/// a formula: names are the user's own text.
fn field(text: &str) -> String {
    let safe = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{text}")
    } else {
        text.to_owned()
    };
    if safe.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

fn naira(kobo: i64) -> String {
    format!("{}.{:02}", kobo / 100, kobo % 100)
}

fn csv(movements: &[Movement]) -> String {
    let mut out = String::from("date,type,description,amount_ngn,transaction_id\r\n");
    for movement in movements {
        let when = movement.created_at.to_offset(LAGOS);
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            when.year(),
            u8::from(when.month()),
            when.day(),
            when.hour(),
            when.minute()
        );
        let row = [
            date,
            movement.kind.as_str().to_owned(),
            field(&description(movement)),
            naira(movement.amount.kobo()),
            movement.id.0.to_string(),
        ];
        out.push_str(&row.join(","));
        out.push_str("\r\n");
    }
    out
}

/// West Africa Time, which doesn't change in summer.
const LAGOS: UtcOffset = match UtcOffset::from_hms(1, 0, 0) {
    Ok(offset) => offset,
    Err(_) => UtcOffset::UTC,
};

/// `2026-12-01`.
fn day(text: &str) -> Option<Date> {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |part: &str, length: usize| {
        part.len() == length && part.bytes().all(|b| b.is_ascii_digit())
    };
    if parts.next().is_some() || !digits(year, 4) || !digits(month, 2) || !digits(day, 2) {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

fn invalid(field: &'static str, message: &str) -> ApiError {
    ApiError::InvalidFields(vec![FieldError::new(field, FieldCode::Invalid, message)])
}

/// `from` and `to` from the query string. Anything else in it is refused.
fn range(query: Option<&str>) -> Result<(Option<Date>, Option<Date>), ApiError> {
    let (mut from, mut to) = (None, None);
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
    {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let parsed = || day(value).ok_or_else(|| invalid_day(name));
        match name {
            "from" => from = Some(parsed()?),
            "to" => to = Some(parsed()?),
            _ => return Err(invalid("query", "Only from and to can be given.")),
        }
    }
    if let (Some(from), Some(to)) = (from, to)
        && from > to
    {
        return Err(invalid("to", "The last day can't be before the first."));
    }
    Ok((from, to))
}

fn invalid_day(name: &str) -> ApiError {
    let field = if name == "from" { "from" } else { "to" };
    invalid(field, "Enter a day such as 2026-12-01.")
}

#[derive(Debug, Serialize)]
pub struct DayBody {
    date: String,
    received_kobo: i64,
    to_wallets_kobo: i64,
    to_beneficiaries_kobo: i64,
}

#[derive(Debug, Serialize)]
pub struct CashFlowBody {
    days: Vec<DayBody>,
}

impl From<DayFlow> for DayBody {
    fn from(flow: DayFlow) -> Self {
        Self {
            date: flow.day.to_string(),
            received_kobo: flow.received.kobo(),
            to_wallets_kobo: flow.to_wallets.kobo(),
            to_beneficiaries_kobo: flow.to_beneficiaries.kobo(),
        }
    }
}

/// The longest range the chart may ask for.
const LONGEST: i64 = 366;

/// `GET /v1/cash-flow`
pub async fn cash_flow(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<Json<CashFlowBody>, ApiError> {
    let (from, to) = range(query.as_deref())?;
    let from = from.ok_or_else(|| missing("from"))?;
    let to = to.ok_or_else(|| missing("to"))?;
    if (to - from).whole_days() >= LONGEST {
        return Err(invalid("to", "Choose at most 366 days."));
    }
    let days = state.movements.daily(identity.user, from, to).await?;
    let days = days.into_iter().map(DayBody::from).collect();
    Ok(Json(CashFlowBody { days }))
}

fn missing(field: &'static str) -> ApiError {
    ApiError::InvalidFields(vec![FieldError::new(
        field,
        FieldCode::Required,
        "Choose a day.",
    )])
}

/// `GET /v1/transactions/export`
pub async fn export(
    SignedIn(identity): SignedIn,
    State(state): State<AppState>,
    RawQuery(query): RawQuery,
) -> Result<impl IntoResponse, ApiError> {
    let (from, to) = range(query.as_deref())?;
    let movements = state.movements.statement(identity.user, from, to).await?;
    let name = |day: Option<Date>, otherwise: &str| {
        day.map_or_else(|| otherwise.to_owned(), |day| day.to_string())
    };
    let filename = format!(
        "paysplit-statement-{}-to-{}.csv",
        name(from, "start"),
        name(to, "today")
    );
    let headers = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        ),
        // A statement is private: no shared cache may keep it.
        (header::CACHE_CONTROL, "private, no-store".to_owned()),
    ];
    Ok((headers, csv(&movements)))
}

#[cfg(test)]
mod tests {
    use super::{day, field, range};

    #[test]
    fn fields_are_quoted_and_never_formulas() {
        assert_eq!(field("Rent"), "Rent");
        assert_eq!(field("Mum, Dad"), "\"Mum, Dad\"");
        assert_eq!(field("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(field("=HYPERLINK(1)"), "'=HYPERLINK(1)");
        assert_eq!(field("To +234 pot"), "To +234 pot");
        assert_eq!(field("-1"), "'-1");
    }

    #[test]
    fn days_are_read_strictly() {
        assert!(day("2026-12-01").is_some());
        for bad in [
            "2026-12-1",
            "2026-13-01",
            "2026-02-30",
            "26-12-01",
            "2026-12-01-01",
            "",
        ] {
            assert!(day(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_range_has_only_from_and_to_in_order() {
        assert_eq!(range(None).ok(), Some((None, None)));
        assert!(range(Some("from=2026-12-01&to=2026-12-31")).is_ok());
        assert!(range(Some("from=2026-12-31&to=2026-12-01")).is_err());
        assert!(range(Some("from=yesterday")).is_err());
        assert!(range(Some("limit=5")).is_err());
    }
}
