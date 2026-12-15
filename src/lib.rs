//! CIB Bank PayNow Hosted Checkout and Mastercard Gateway REST payments.
//! All amounts use major-unit decimal strings. Reconcile orders before fulfillment.
mod config;
mod model;
#[cfg(feature = "laravel")]
mod provider;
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

#[non_exhaustive]
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid CIB configuration or payment parameters")]
    Invalid,
    #[error("unknown CIB account")]
    UnknownAccount,
    #[error("invalid gateway response")]
    Response,
    #[error("invalid webhook")]
    Webhook,
    #[error("gateway transport failure, reconcile before retrying")]
    Transport,
    #[error("gateway HTTP {status} {cause} {explanation}")]
    Gateway {
        status: u16,
        cause: String,
        explanation: String,
        field: String,
        validation_type: String,
    },
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && !matches!(id, "." | "..")
}
fn supported(code: &str) -> bool {
    matches!(code, "HUF" | "EUR" | "USD")
}

/// Produce a canonical positive decimal amount without floating point conversion.
pub fn format_amount(value: &str, currency: &str) -> Result<String, Error> {
    let (whole, frac) = value.split_once('.').unwrap_or((value, "00"));
    if !supported(currency)
        || whole.is_empty()
        || !(1..=2).contains(&frac.len())
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(Error::Invalid);
    }
    let whole = whole.parse::<u64>().map_err(|_| Error::Invalid)?;
    let frac = format!("{frac:0<2}");
    if whole == 0 && frac == "00" {
        return Err(Error::Invalid);
    }
    match currency {
        "HUF" if frac == "00" && whole <= 1_000_000_000_000 => Ok(whole.to_string()),
        "EUR" | "USD" if whole < 100_000_000_000 => Ok(format!("{whole}.{frac}")),
        _ => Err(Error::Invalid),
    }
}

/// Check the redirect against the stored indicator. Confirm settlement separately.
pub fn verify_return(stored: &str, result_indicator: &str) -> bool {
    !stored.is_empty() && bool::from(stored.as_bytes().ct_eq(result_indicator.as_bytes()))
}

#[derive(Clone, Debug)]
pub struct Client {
    config: Arc<Config>,
    current: Account,
    http: reqwest::Client,
}
impl Client {
    /// Validate merchant configuration and build a shared HTTP connection pool.
    pub fn new(mut config: Config) -> Result<Self, Error> {
        config.validate()?;
        config.base_url = config.base_url.trim_end_matches('/').to_owned();
        let http = reqwest::Client::builder()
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
