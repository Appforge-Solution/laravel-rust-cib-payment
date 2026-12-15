//! CIB Bank PayNow Hosted Checkout and Mastercard Gateway REST payments.
//!
//! Amounts are plain major-unit numbers (`14900` HUF, `19.95` EUR) converted into
//! an exact [`Amount`]. Reconcile orders before fulfillment.
//!
//! ```no_run
//! use laravel_cib_payment::{Account, Checkout, Client, Config, Payment};
//!
//! # async fn run() -> Result<(), laravel_cib_payment::Error> {
//! let client = Client::new(Config {
//!     default: Account::new("TESTMERCHANT", "api-password", ""),
//!     ..Config::default()
//! })?;
//! let session = client
//!     .initiate_checkout(Checkout::new(
//!         "order-42", 14900, "HUF", "Example", "https://example.org/payments/return",
//!     ))
//!     .await?;
//! client
//!     .refund("order-42", "ref-1", Payment::new(19.95, "EUR").with_reference("return-42"), Some("cap-1"))
//!     .await?;
//! # Ok(()) }
//! ```
#![warn(missing_docs)]

mod amount;
mod config;
mod model;
#[cfg(feature = "laravel")]
mod provider;
pub use amount::Amount;
use base64::{Engine, engine::general_purpose::STANDARD};
pub use config::*;
pub use model::*;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
#[cfg(feature = "laravel")]
pub use provider::CibPaymentServiceProvider;
use reqwest::Method;
pub use reqwest::header::HeaderMap;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use subtle::ConstantTimeEq;

/// Errors from client configuration, gateway operations and webhook verification.
#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The configuration or request failed local validation.
    #[error("invalid CIB configuration or payment parameters")]
    Invalid,
    /// The selected account or currency has no configured merchant.
    #[error("unknown CIB account")]
    UnknownAccount,
    /// The gateway response was malformed, oversized or inconsistent with the request.
    #[error("invalid gateway response")]
    Response,
    /// The notification failed authentication or payload validation.
    #[error("invalid webhook")]
    Webhook,
    /// The HTTP client failed. Reconcile the transaction before retrying a write.
    #[error("gateway transport failure, reconcile before retrying")]
    Transport,
    /// The gateway returned an HTTP or API error.
    #[error("gateway HTTP {status} {cause} {explanation}")]
    Gateway {
        /// HTTP response status.
        status: u16,
        /// Gateway error category.
        cause: String,
        /// Gateway description of the failure.
        explanation: String,
        /// Request field associated with the error, if supplied.
        field: String,
        /// Validation rule reported by the gateway, if supplied.
        validation_type: String,
    },
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !matches!(id, "." | "..")
}
fn supported(code: &str) -> bool {
    matches!(code, "HUF" | "EUR" | "USD")
}

/// Format a positive major-unit amount as the canonical MPGS decimal string.
///
/// HUF accepts whole forints up to 1e12 (`"14900"`). EUR and USD accept at most two
/// decimals below 1e11 (`"12.30"`). See [`Amount`] for the accepted inputs.
pub fn format_amount(amount: impl Into<Amount>, currency: &str) -> Result<String, Error> {
    let decimals = match currency {
        "HUF" => 0,
        "EUR" | "USD" => 2,
        _ => return Err(Error::Invalid),
    };
    let units = amount.into().minor_units(decimals).ok_or(Error::Invalid)?;
    match currency {
        "HUF" if (1..=1_000_000_000_000).contains(&units) => Ok(units.to_string()),
        "EUR" | "USD" if (1..10_000_000_000_000).contains(&units) => {
            Ok(format!("{}.{:02}", units / 100, units % 100))
        }
        _ => Err(Error::Invalid),
    }
}

/// Check the redirect against the stored indicator. Confirm settlement separately.
pub fn verify_return(stored: &str, result_indicator: &str) -> bool {
    !stored.is_empty() && bool::from(stored.as_bytes().ct_eq(result_indicator.as_bytes()))
}

/// Merchant-scoped PayNow client. Clones share an HTTP connection pool.
#[derive(Clone, Debug)]
pub struct Client {
    config: Arc<Config>,
    current: Account,
    http: reqwest::Client,
}
impl Client {
    /// Validate merchant configuration and build a shared HTTP connection pool.
    /// TLS uses bundled Mozilla roots and a client-local ring provider.
    pub fn new(mut config: Config) -> Result<Self, Error> {
        config.validate()?;
        config.base_url = config.base_url.trim_end_matches('/').to_owned();
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        #[allow(
            deprecated,
            reason = "Use Laravel for Rust's ring backend without changing the process-wide provider"
        )]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| Error::Transport)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        // reqwest leaves ALPN to the caller for preconfigured TLS.
        tls_config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls_config)
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            current: config.default.clone(),
            config: Arc::new(config),
            http,
        })
    }

    /// Return an independent merchant scope sharing the same connection pool.
    pub fn for_account(&self, name: &str) -> Result<Self, Error> {
        let account = if name == "default" {
            &self.config.default
        } else {
            self.config
                .accounts
                .get(name)
                .ok_or(Error::UnknownAccount)?
        };
        Ok(Self {
            current: account.clone(),
            ..self.clone()
        })
    }

    /// Use an explicit currency mapping or the lowercase currency code as the account name.
    pub fn for_currency(&self, code: &str) -> Result<Self, Error> {
        if !supported(code) {
            return Err(Error::Invalid);
        }
        self.for_account(
            self.config
                .currency_accounts
                .get(code)
                .map_or(&code.to_ascii_lowercase(), String::as_str),
        )
    }

    /// Report TEST credentials or a configured sandbox flag. This flag cannot change the merchant profile.
    pub fn is_sandbox(&self) -> bool {
        self.current.sandbox || self.current.merchant_id.starts_with("TEST")
    }

    /// Return the Hosted Checkout library URL on the configured gateway.
    pub fn checkout_script_url(&self) -> String {
        format!("{}/static/checkout/checkout.min.js", self.config.base_url)
    }

    async fn request(
        &self,
        method: Method,
        path: &[&str],
        body: Option<Value>,
    ) -> Result<Vec<u8>, Error> {
        let mut url = format!(
            "{}/api/rest/version/{}/merchant",
            self.config.base_url, self.config.version
        );
        for part in std::iter::once(self.current.merchant_id.as_str()).chain(path.iter().copied()) {
            if !valid_id(part) {
                return Err(Error::Invalid);
            }
            const CHARS: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
                .remove(b'-')
                .remove(b'.')
                .remove(b'_')
                .remove(b'~');
            url.push('/');
            url.push_str(&utf8_percent_encode(part, CHARS).to_string());
        }
        let user = format!("merchant.{}", self.current.merchant_id);
        let mut req = self
            .http
            .request(method, url)
            .basic_auth(&user, Some(&self.current.password))
            .header("Accept", "application/json");
        if let Some(payload) = body {
            req = req.json(&payload)
        }
        let mut response = req.send().await.map_err(|_| Error::Transport)?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            if bytes.len() + chunk.len() > 8 * 1024 * 1024 {
                return Err(Error::Response);
            }
            bytes.extend_from_slice(&chunk);
        }
        let data: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if !status.is_success() || data.get("error").is_some() || data["result"] == "ERROR" {
            let basic = STANDARD.encode(format!("{user}:{}", self.current.password));
            let field = |key: &str| {
                let mut value = data["error"][key].as_str().unwrap_or_default().to_owned();
                for token in [&basic, &self.current.password, &self.current.secret] {
                    if !token.is_empty() {
                        value = value.replace(token, "[redacted]")
                    }
                }
                value
            };
            return Err(Error::Gateway {
                status: status.as_u16(),
                cause: field("cause"),
                explanation: field("explanation"),
                field: field("field"),
                validation_type: field("validationType"),
            });
        }
        if !data.is_object() {
            return Err(Error::Response);
        }
        Ok(bytes)
    }

    /// Create a Hosted Checkout session. Store its success indicator on the server.
    pub async fn initiate_checkout(&self, input: Checkout<'_>) -> Result<Session, Error> {
        let amount = format_amount(input.amount, input.currency)?;
        if !valid_id(input.order_id) || input.merchant_name.trim().is_empty() {
            return Err(Error::Invalid);
        }
        for s in [
            Some(input.return_url),
            input.merchant_url,
            input.cancel_url,
            input.timeout_url,
        ]
        .into_iter()
        .flatten()
        {
            let u = reqwest::Url::parse(s).map_err(|_| Error::Invalid)?;
            if !matches!(u.scheme(), "https" | "http")
                || u.host().is_none()
                || !u.username().is_empty()
                || u.password().is_some()
            {
                return Err(Error::Invalid);
            }
        }
        let operation = match input.operation {
            Operation::Purchase => "PURCHASE",
            Operation::Authorize => "AUTHORIZE",
        };
        let mut interaction = json!({"operation":operation,"merchant":{"name":input.merchant_name},"returnUrl":input.return_url});
        if let Some(url) = input.merchant_url {
            interaction["merchant"]["url"] = json!(url)
        }
        for (key, value) in [
            ("cancelUrl", input.cancel_url),
            ("timeoutUrl", input.timeout_url),
            ("locale", input.locale),
        ] {
            if let Some(v) = value {
                interaction[key] = json!(v)
            }
        }
        let mut order = json!({"id":input.order_id,"amount":amount,"currency":input.currency});
        if let Some(v) = input.description {
            order["description"] = json!(v)
        }
        if let Some(v) = input.reference {
            order["reference"] = json!(v)
        }
        let raw = self
            .request(
                Method::POST,
                &["session"],
                Some(json!({"apiOperation":"INITIATE_CHECKOUT","interaction":interaction,"order":order})),
            )
            .await?;
        let out: Value = serde_json::from_slice(&raw).map_err(|_| Error::Response)?;
        if out.get("result").is_some_and(|s| s != "SUCCESS") {
            return Err(Error::Response);
        }
        let required = |v: &Value| {
            v.as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .ok_or(Error::Response)
        };
        Ok(Session {
            session_id: required(&out["session"]["id"])?,
            session_version: out["session"]["version"].as_str().map(String::from),
            success_indicator: required(&out["successIndicator"])?,
            checkout_mode: out["checkoutMode"].as_str().map(String::from),
            checkout_script_url: self.checkout_script_url(),
        })
    }

    /// Retrieve the order, aggregate amounts and nested transaction history.
    pub async fn retrieve_order(&self, id: &str) -> Result<Order, Error> {
        let bytes = self.request(Method::GET, &["order", id], None).await?;
        let order: Order = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
        if order.id != id
            || order.amount.is_none()
            || order.currency.as_deref().is_none_or(str::is_empty)
        {
            return Err(Error::Response);
        }
        Ok(order)
    }
    async fn transact(
        &self,
        id: &str,
        tx: &str,
        payload: Option<Value>,
    ) -> Result<TransactionResult, Error> {
        let method = if payload.is_some() {
            Method::PUT
        } else {
            Method::GET
        };
        let bytes = self
            .request(method, &["order", id, "transaction", tx], payload)
            .await?;
        let out: TransactionResult = serde_json::from_slice(&bytes).map_err(|_| Error::Response)?;
        if out.transaction.id != tx
            || out.result.is_empty()
            || out.order.as_ref().is_some_and(|o| o.id != id)
        {
            return Err(Error::Response);
        }
        Ok(out)
    }

    /// Look up the original transaction before resolving an ambiguous write.
    pub async fn retrieve_transaction(
        &self,
        id: &str,
        tx: &str,
    ) -> Result<TransactionResult, Error> {
        self.transact(id, tx, None).await
    }
    async fn payment(
        &self,
        id: &str,
        tx: &str,
        op: &str,
        p: Payment<'_>,
        target: Option<&str>,
    ) -> Result<TransactionResult, Error> {
        let mut fields =
            json!({"amount":format_amount(p.amount,p.currency)?,"currency":p.currency});
        if let Some(v) = p.reference {
            fields["reference"] = json!(v)
        }
        if let Some(v) = target {
            if !valid_id(v) {
                return Err(Error::Invalid);
            }
            fields["targetTransactionId"] = json!(v)
        }
        self.transact(
            id,
            tx,
            Some(json!({"apiOperation":op,"transaction":fields})),
        )
        .await
    }

    /// Capture previously authorized funds with a new transaction ID.
    pub async fn capture(
        &self,
        id: &str,
        tx: &str,
        p: Payment<'_>,
    ) -> Result<TransactionResult, Error> {
        self.payment(id, tx, "CAPTURE", p, None).await
    }

    /// Refund a payment. Supply the original transaction ID as the optional target.
    pub async fn refund(
        &self,
        id: &str,
        tx: &str,
        p: Payment<'_>,
        target: Option<&str>,
    ) -> Result<TransactionResult, Error> {
        self.payment(id, tx, "REFUND", p, target).await
    }

    /// Void an eligible target transaction using a fresh transaction ID.
    pub async fn void(&self, id: &str, tx: &str, target: &str) -> Result<TransactionResult, Error> {
        if !valid_id(target) {
            return Err(Error::Invalid);
        }
        self.transact(
            id,
            tx,
            Some(json!({"apiOperation":"VOID","transaction":{"targetTransactionId":target}})),
        )
        .await
    }

    /// Check the notification secret before parsing the event. Deduplicate deliveries in persistent storage.
    pub fn verify_webhook(&self, headers: &HeaderMap, body: &[u8]) -> Result<Notification, Error> {
        let get = |key: &str| {
            let mut values = headers.get_all(key).iter();
            let first = values
                .next()
                .map(|v| v.to_str())
                .transpose()
                .map_err(|_| Error::Webhook)?;
            if values.next().is_some() {
                return Err(Error::Webhook);
            }
            Ok(first)
        };
        let value = get("x-notification-secret")?.ok_or(Error::Webhook)?;
        if self.current.secret.is_empty()
            || !bool::from(self.current.secret.as_bytes().ct_eq(value.as_bytes()))
        {
            return Err(Error::Webhook);
        }
        let notification_id = get("x-notification-id")?.map(String::from);
        let attempt = get("x-notification-attempt")?
            .map(|s| {
                if !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(Error::Webhook);
                }
                s.parse::<u32>().map_err(|_| Error::Webhook)
            })
            .transpose()?;
        if attempt.is_some_and(|v| v > i32::MAX as u32) {
            return Err(Error::Webhook);
        }
        let raw_obj: Value = serde_json::from_slice(body).map_err(|_| Error::Webhook)?;
        if let Some(merchant) = raw_obj.get("merchant")
            && merchant.as_str() != Some(self.current.merchant_id.as_str())
        {
            return Err(Error::Webhook);
        }
        let event: TransactionResult = serde_json::from_slice(body).map_err(|_| Error::Webhook)?;
        if event.order.as_ref().is_none_or(|o| o.id.is_empty())
            || event.transaction.id.is_empty()
            || event.result.is_empty()
        {
            return Err(Error::Webhook);
        }
        Ok(Notification {
            notification_id,
            attempt,
            event,
        })
    }
}
