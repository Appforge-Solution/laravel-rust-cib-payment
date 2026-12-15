use crate::{Account, Client, Config, DEFAULT_BASE_URL, DEFAULT_VERSION};
use laravel::{
    config::{Config as Settings, Env},
    container::{Container, Registrar},
    foundation::ServiceProvider,
};

/// Register with Laravel's application builder and inject the singleton client.
///
/// ```no_run
/// use laravel::Application;
/// use laravel::container::Inject;
/// use laravel_cib_payment::{CibPaymentServiceProvider, Checkout, Client, Payment, Session};
/// # fn configure() -> laravel::foundation::ApplicationBuilder {
/// Application::configure().with_providers(|providers| {
///     providers.add(CibPaymentServiceProvider);
/// })
/// # }
/// async fn checkout(client: Inject<Client>) -> laravel::Result<Session> {
///     Ok(client
///         .initiate_checkout(Checkout::new(
///             "order-42", 14900, "HUF", "Example", "https://example.org/payments/return",
///         ))
///         .await?)
/// }
/// async fn refund(client: Inject<Client>) -> laravel::Result<()> {
///     let eur = client.for_currency("EUR")?;
///     eur.refund("order-43", "ref-1", Payment::new(9.95, "EUR"), Some("cap-1"))
///         .await?;
///     Ok(())
/// }
/// ```
#[derive(Debug, Default, Clone, Copy)]
pub struct CibPaymentServiceProvider;

impl ServiceProvider for CibPaymentServiceProvider {
    fn config(&self, config: &mut Settings, env: &Env) {
        let load = |prefix: &str| {
            let text = |suffix: &str| {
                env.get::<String>(&format!("{prefix}{suffix}"))
                    .unwrap_or_default()
            };
            let mut a = Account::new(
                text("MERCHANT_ID"),
                text("API_PASSWORD"),
                text("WEBHOOK_SECRET"),
            );
            a.sandbox = env
                .get::<bool>(&format!("{prefix}SANDBOX"))
                .unwrap_or(false);
            a
        };
        let mut cfg = Config {
            default: load("CIB_"),
            base_url: env
                .get::<String>("CIB_BASE_URL")
                .unwrap_or_else(|| DEFAULT_BASE_URL.into()),
            version: env
                .get::<String>("CIB_VERSION")
                .map_or(DEFAULT_VERSION, |v| v.parse().unwrap_or(0)),
            ..Config::default()
        };
        for name in env
            .get::<String>("CIB_ACCOUNTS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !name.as_bytes()[0].is_ascii_lowercase()
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                || cfg.accounts.contains_key(name)
            {
                cfg.accounts.insert(name.into(), Account::default());
                continue;
            }
            cfg.accounts.insert(
                name.into(),
                load(&format!("CIB_{}_", name.to_ascii_uppercase())),
            );
        }
        for code in ["HUF", "EUR", "USD"] {
            if let Some(name) = env.get::<String>(&format!("CIB_{code}_ACCOUNT")) {
                cfg.currency_accounts.insert(code.into(), name);
            }
        }
        config.set(cfg);
    }
    fn register(&self, app: &mut Registrar) {
        app.singleton(async |app: Container| {
            Ok(Client::new(app.config().section::<Config>().clone())?)
        });
    }
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config().section::<Config>().validate()?;
        Ok(())
    }
}
