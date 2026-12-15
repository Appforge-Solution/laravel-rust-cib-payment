use crate::{Error, supported, valid_id};
use std::{collections::BTreeMap, fmt};

pub const DEFAULT_BASE_URL: &str = "https://cibpaynow.gateway.mastercard.com";
pub const DEFAULT_VERSION: u32 = 100;

#[derive(Clone, Default)]
pub struct Account {
    pub merchant_id: String,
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

#[derive(Clone, Debug)]
pub struct Config {
    pub default: Account,
    pub accounts: BTreeMap<String, Account>,
    pub currency_accounts: BTreeMap<String, String>,
    pub version: u32,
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
