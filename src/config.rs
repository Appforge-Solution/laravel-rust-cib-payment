use crate::{Error, supported, valid_id};
use std::{collections::BTreeMap, fmt};

/// CIB PayNow gateway origin used by default.
pub const DEFAULT_BASE_URL: &str = "https://cibpaynow.gateway.mastercard.com";
/// Default Mastercard Gateway REST API version.
pub const DEFAULT_VERSION: u32 = 100;

/// Credentials and sandbox reporting settings for one merchant.
#[derive(Clone, Default)]
pub struct Account {
    /// Merchant identifier used in the gateway path and HTTP authentication.
    pub merchant_id: String,
    /// Marks the account as a sandbox for reporting only. Credentials select the actual profile.
    pub sandbox: bool,
    pub(crate) password: String,
    pub(crate) secret: String,
}
impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("sandbox", &self.sandbox)
            .finish_non_exhaustive()
    }
}
impl Account {
    /// Create an account. Pass an empty secret to disable webhook verification for this account.
    pub fn new(
        merchant_id: impl Into<String>,
        password: impl Into<String>,
        webhook_secret: impl Into<String>,
    ) -> Self {
        Self {
            merchant_id: merchant_id.into(),
            password: password.into(),
            secret: webhook_secret.into(),
            sandbox: false,
        }
    }
    fn valid(&self) -> bool {
        valid_id(&self.merchant_id)
            && !self.merchant_id.contains([':', '\r', '\n'])
            && !self.password.trim().is_empty()
            && (self.secret.is_empty()
                || (self.secret.len() == 32 && self.secret.bytes().all(|b| b.is_ascii_graphic())))
    }
}

/// Merchant accounts, currency routing and REST endpoint settings.
#[derive(Clone, Debug)]
pub struct Config {
    /// Account used until another merchant is selected.
    pub default: Account,
    /// Additional merchants keyed by account name. The name `default` is reserved.
    pub accounts: BTreeMap<String, Account>,
    /// Maps HUF, EUR or USD to account names, overriding the lowercase currency fallback.
    pub currency_accounts: BTreeMap<String, String>,
    /// REST API version included in request paths.
    pub version: u32,
    /// Gateway base URL for API requests and the checkout script. HTTP is allowed only on loopback.
    pub base_url: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            default: Account::default(),
            accounts: BTreeMap::new(),
            currency_accounts: BTreeMap::new(),
            version: DEFAULT_VERSION,
            base_url: DEFAULT_BASE_URL.into(),
        }
    }
}
impl Config {
    pub(crate) fn validate(&self) -> Result<(), Error> {
        let url = reqwest::Url::parse(&self.base_url).map_err(|_| Error::Invalid)?;
        let local = url.scheme() == "http"
            && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if !self.default.valid()
            || self.version == 0
            || (!local && url.scheme() != "https")
            || url.host().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || self
                .accounts
                .iter()
                .any(|(name, a)| name.is_empty() || name == "default" || !a.valid())
            || self.currency_accounts.iter().any(|(code, name)| {
                !supported(code) || (name != "default" && !self.accounts.contains_key(name))
            })
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}
