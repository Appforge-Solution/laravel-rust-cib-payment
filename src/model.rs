use crate::Amount;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

#[derive(Clone, Copy, Debug, Default)]
pub enum Operation {
    #[default]
    Purchase,
    Authorize,
}

/// A Hosted Checkout request. Build it with [`Checkout::new`] and override optional
/// fields with struct update syntax:
///
/// ```
/// use laravel_cib_payment::{Checkout, Operation};
///
/// let authorize = Checkout {
///     operation: Operation::Authorize,
///     locale: Some("hu_HU"),
///     ..Checkout::new("order-42", 19.95, "EUR", "Example", "https://example.org/payments/return")
/// };
/// assert_eq!(authorize.amount, 19.95.into());
/// ```
#[derive(Clone, Default, Debug)]
pub struct Checkout<'a> {
    pub order_id: &'a str,
    pub amount: Amount,
    pub currency: &'a str,
    pub merchant_name: &'a str,
    pub return_url: &'a str,
    pub operation: Operation,
    pub merchant_url: Option<&'a str>,
    pub cancel_url: Option<&'a str>,
    pub timeout_url: Option<&'a str>,
    pub locale: Option<&'a str>,
    pub description: Option<&'a str>,
    pub reference: Option<&'a str>,
}

impl<'a> Checkout<'a> {
    /// Create a purchase for a major-unit amount such as `14900` HUF or `19.95` EUR.
    pub fn new(
        order_id: &'a str,
        amount: impl Into<Amount>,
        currency: &'a str,
        merchant_name: &'a str,
        return_url: &'a str,
    ) -> Self {
        Self {
            order_id,
            amount: amount.into(),
            currency,
            merchant_name,
            return_url,
            ..Self::default()
        }
    }
}

/// A capture or refund amount, e.g. `Payment::new(19.95, "EUR").with_reference("return-42")`.
#[derive(Clone, Copy, Debug)]
pub struct Payment<'a> {
    pub amount: Amount,
    pub currency: &'a str,
    pub reference: Option<&'a str>,
}

impl<'a> Payment<'a> {
    /// Create a payment for a major-unit amount such as `14900` HUF or `9.95` EUR.
    pub fn new(amount: impl Into<Amount>, currency: &'a str) -> Self {
        Self {
            amount: amount.into(),
            currency,
            reference: None,
        }
    }

    /// Attach a merchant reference to the transaction.
    pub fn with_reference(mut self, reference: &'a str) -> Self {
        self.reference = Some(reference);
        self
    }
}

pub struct Session {
    pub session_id: String,
    pub session_version: Option<String>,
    pub success_indicator: String,
    pub checkout_mode: Option<String>,
    pub checkout_script_url: String,
}

#[non_exhaustive]
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    Captured,
    Authorized,
    PartiallyCaptured,
    Refunded,
    PartiallyRefunded,
    Cancelled,
    Failed,
    Initiated,
    #[serde(other)]
    Unknown,
}

// Preserve the spelling of monetary values whether supplied as JSON strings or numbers.
fn decimal<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(raw) = Option::<Box<RawValue>>::deserialize(d)? else {
        return Ok(None);
    };
    let trimmed = raw.get().trim();
    if trimmed == "null" {
        return Ok(None);
    }
    let s = if trimmed.starts_with('"') {
        serde_json::from_str::<String>(trimmed).map_err(serde::de::Error::custom)?
    } else {
        trimmed.to_owned()
    };
    let mut parts = s.split('.');
    if parts.all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && s.matches('.').count() <= 1
    {
        Ok(Some(s))
    } else {
        Err(serde::de::Error::custom("invalid decimal"))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub id: String,
    pub status: Option<Status>,
    #[serde(default, deserialize_with = "decimal")]
    pub amount: Option<String>,
    pub currency: Option<String>,
    #[serde(default, deserialize_with = "decimal")]
    pub total_authorized_amount: Option<String>,
    #[serde(default, deserialize_with = "decimal")]
    pub total_captured_amount: Option<String>,
    #[serde(default, deserialize_with = "decimal")]
    pub total_refunded_amount: Option<String>,
    #[serde(default, rename = "transaction")]
    pub transactions: Vec<TransactionResult>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    #[serde(default, deserialize_with = "decimal")]
    pub amount: Option<String>,
    pub currency: Option<String>,
    pub reference: Option<String>,
    pub target_transaction_id: Option<String>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    pub gateway_code: Option<String>,
}
#[derive(Debug, Deserialize)]
pub struct TransactionResult {
    pub result: String,
    pub order: Option<Order>,
    pub transaction: Transaction,
    pub response: Option<Response>,
}
#[derive(Debug)]
pub struct Notification {
    pub notification_id: Option<String>,
    pub attempt: Option<u32>,
    pub event: TransactionResult,
}
