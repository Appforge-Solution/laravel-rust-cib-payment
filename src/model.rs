use crate::Amount;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;

/// How Hosted Checkout handles the customer's payment.
#[derive(Clone, Copy, Debug, Default)]
pub enum Operation {
    /// Authorize and capture the payment in one step.
    #[default]
    Purchase,
    /// Reserve funds for a subsequent capture.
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
    /// Merchant-assigned identifier used to retrieve and reconcile this order.
    pub order_id: &'a str,
    /// Order total in major currency units.
    pub amount: Amount,
    /// Order currency (`HUF`, `EUR` or `USD`).
    pub currency: &'a str,
    /// Merchant name displayed on the checkout page.
    pub merchant_name: &'a str,
    /// Browser destination after checkout completes.
    pub return_url: &'a str,
    /// Payment action, defaulting to [`Operation::Purchase`].
    pub operation: Operation,
    /// Merchant website displayed by Hosted Checkout.
    pub merchant_url: Option<&'a str>,
    /// Browser destination when the customer cancels.
    pub cancel_url: Option<&'a str>,
    /// Browser destination when the session expires.
    pub timeout_url: Option<&'a str>,
    /// Checkout language and region, for example `hu_HU`.
    pub locale: Option<&'a str>,
    /// Description of the order for the customer.
    pub description: Option<&'a str>,
    /// Merchant reference attached to the order.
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
    /// Amount to capture or refund in major currency units.
    pub amount: Amount,
    /// Currency of the original order (`HUF`, `EUR` or `USD`).
    pub currency: &'a str,
    /// Merchant reference for this capture or refund.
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

/// Hosted Checkout session and the data needed to validate the browser return.
pub struct Session {
    /// Session identifier passed to the checkout script.
    pub session_id: String,
    /// Session version returned by the gateway, if present.
    pub session_version: Option<String>,
    /// Store this value server-side for [`crate::verify_return`].
    pub success_indicator: String,
    /// Checkout mode selected by the gateway.
    pub checkout_mode: Option<String>,
    /// URL of the gateway's Hosted Checkout JavaScript library.
    pub checkout_script_url: String,
}

/// Order state reported by Mastercard Gateway.
#[non_exhaustive]
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    /// The full payment has been captured.
    Captured,
    /// Funds are reserved for capture.
    Authorized,
    /// Only part of the authorized amount has been captured.
    PartiallyCaptured,
    /// The captured amount has been fully refunded.
    Refunded,
    /// Part of the captured amount has been refunded.
    PartiallyRefunded,
    /// The order was cancelled.
    Cancelled,
    /// The gateway reported a failed order.
    Failed,
    /// Payment has been initiated.
    Initiated,
    /// The gateway returned an unrecognized status.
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

/// Gateway order summary with decimal amounts preserved as strings.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    /// Merchant-assigned order identifier.
    pub id: String,
    /// Current order state, when provided.
    pub status: Option<Status>,
    /// Order total in major units.
    #[serde(default, deserialize_with = "decimal")]
    pub amount: Option<String>,
    /// Currency shared by the order totals.
    pub currency: Option<String>,
    /// Aggregate amount authorized for the order.
    #[serde(default, deserialize_with = "decimal")]
    pub total_authorized_amount: Option<String>,
    /// Aggregate amount captured for the order.
    #[serde(default, deserialize_with = "decimal")]
    pub total_captured_amount: Option<String>,
    /// Aggregate amount refunded for the order.
    #[serde(default, deserialize_with = "decimal")]
    pub total_refunded_amount: Option<String>,
    /// Transaction history, empty when omitted from the response.
    #[serde(default, rename = "transaction")]
    pub transactions: Vec<TransactionResult>,
}
/// One transaction against an order.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    /// Transaction identifier within the order.
    pub id: String,
    /// Gateway transaction type, such as `CAPTURE` or `REFUND`.
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Transaction amount as a decimal string in major units.
    #[serde(default, deserialize_with = "decimal")]
    pub amount: Option<String>,
    /// Currency of the transaction amount.
    pub currency: Option<String>,
    /// Merchant reference for this transaction.
    pub reference: Option<String>,
    /// Original transaction targeted by this operation.
    pub target_transaction_id: Option<String>,
}
/// Gateway response details for a transaction.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    /// Gateway's processing outcome code.
    pub gateway_code: Option<String>,
}
/// Outcome of a transaction lookup, payment operation or webhook event.
#[derive(Debug, Deserialize)]
pub struct TransactionResult {
    /// Gateway result string. Inspect it before treating a transaction as successful.
    pub result: String,
    /// Associated order details, if included.
    pub order: Option<Order>,
    /// Transaction described by this result.
    pub transaction: Transaction,
    /// Additional processing details, when supplied.
    pub response: Option<Response>,
}
/// Authenticated webhook delivery with its transaction event.
#[derive(Debug)]
pub struct Notification {
    /// Delivery identifier from `X-Notification-Id`, when present.
    pub notification_id: Option<String>,
    /// Delivery attempt number from `X-Notification-Attempt`, when present.
    pub attempt: Option<u32>,
    /// Transaction result decoded from the verified notification.
    pub event: TransactionResult,
}
