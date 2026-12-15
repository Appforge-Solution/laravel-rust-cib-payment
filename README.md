# CIB Bank PayNow payment gateway for Rust and Laravel for Rust

[![CI](https://github.com/Appforge-Solution/laravel-rust-cib-payment/actions/workflows/ci.yml/badge.svg)](https://github.com/Appforge-Solution/laravel-rust-cib-payment/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/laravel-cib-payment.svg)](https://crates.io/crates/laravel-cib-payment)
[![docs.rs](https://docs.rs/laravel-cib-payment/badge.svg)](https://docs.rs/laravel-cib-payment)
[![Rust 1.99+](https://img.shields.io/badge/Rust-1.99%2B-b7410e)](Cargo.toml)
[![MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

Accept Hungarian online payments through CIB PayNow Hosted Checkout. This independent SDK uses Mastercard Payment Gateway Services (MPGS) REST v100 to initiate purchases or authorizations, retrieve orders and transactions, capture funds, refund payments and void eligible transactions. Card details stay on the hosted payment page.

Rust 1.99+ (edition 2024), Tokio and Reqwest. Default feature `laravel` enables `laravel-rust 0.3`. For standalone use add `--no-default-features` to the installation command.

## Quickstart

Install from the package registry once published.

```sh
cargo add laravel-cib-payment
```

Set `CIB_MERCHANT_ID` and `CIB_API_PASSWORD` in your server environment. For webhook verification set `CIB_WEBHOOK_SECRET` to the 32-character notification secret configured in Merchant Administration. Start with a CIB-issued `TEST` merchant.

### Laravel for Rust

Register `CibPaymentServiceProvider` with the application builder. It reads the environment above, validates it at boot and binds one shared `Client`. Inject it into handlers and jobs with `Inject<Client>`.

```rust
use laravel::{Application, container::Inject};
use laravel_cib_payment::{CibPaymentServiceProvider, Checkout, Client, Session};

let app = Application::configure()
    .with_providers(|providers| {
        providers.add(CibPaymentServiceProvider);
    })
    .create();

async fn checkout(client: Inject<Client>) -> laravel::Result<Session> {
    Ok(client
        .initiate_checkout(Checkout::new(
            "order-42", 14900, "HUF", "Example", "https://example.org/payments/return",
        ))
        .await?)
}
```

Use the application's `Config` section for programmatic overrides.

### Standalone Rust

Disable the default feature with `cargo add laravel-cib-payment --no-default-features`, then construct the client once and reuse it.

```rust
use laravel_cib_payment::{Account, Checkout, Client, Config, Error, Session};

async fn start() -> Result<Session, Error> {
    let read = |key| std::env::var(key).unwrap_or_default();
    let client = Client::new(Config {
        default: Account::new(
            read("CIB_MERCHANT_ID"),
            read("CIB_API_PASSWORD"),
            read("CIB_WEBHOOK_SECRET"),
        ),
        ..Config::default()
    })?;
    client.initiate_checkout(Checkout::new(
        "order-42", 19.95, "EUR", "Example", "https://example.org/payments/return",
    )).await
}
```

### Amounts

Pass plain numbers in major units: `14900` for HUF, `19.95` for EUR or USD. Every integer type and `f64` convert into `laravel_cib_payment::Amount`, so `Checkout::new(...)`, `Payment::new(...)` and `format_amount(...)` take literals directly. The SDK sends an exact decimal string (`"14900"`, `"19.95"`, `"12.30"`) and returns `Error::Invalid` for `NaN`, infinities, zero, negatives, fractional forints such as `14900.5` and excess precision such as `1.001`, before any request is made. Override optional fields with struct update syntax: `Checkout { operation: Operation::Authorize, ..Checkout::new(...) }`.

### Browser checkout

Use a unique order ID for each payment attempt. Store the success indicator, order ID, account, currency and expected amount on the server. Pass the session ID to the browser using your framework's safe JSON encoder. Load the script from the SDK's checkout URL helper.

```html
<script src="https://cibpaynow.gateway.mastercard.com/static/checkout/checkout.min.js"></script>
<script>
  function openCheckout(id) {
    Checkout.configure({ session: { id } })
    Checkout.showPaymentPage()
  }
</script>
```

Call `openCheckout(id)` from your checkout action. Keep the success indicator and credentials out of page source.

### Returns and webhooks

```rust
let eur = client.for_currency("EUR")?;
let store = client.for_account("eu")?;
let matches = laravel_cib_payment::verify_return(&stored_indicator, &result_indicator);
let notification = client.verify_webhook(&headers, &body)?;
```

Handle the return and webhook separately. Pass a `laravel_cib_payment::HeaderMap` and body bytes. The verified notification exposes `notification_id`, `attempt`, and `event` containing `order`, `transaction` and `result`.

## Accounts and gateway settings

The provider reads the default credentials above. To route HUF through the default merchant and EUR through a dedicated account, set the following values and supply `CIB_EU_MERCHANT_ID`, `CIB_EU_API_PASSWORD` and the matching webhook secret separately.

```dotenv
CIB_ACCOUNTS=eu
CIB_HUF_ACCOUNT=default
CIB_EUR_ACCOUNT=eu
CIB_VERSION=100
CIB_BASE_URL=https://cibpaynow.gateway.mastercard.com
```

- List named accounts as comma-separated lowercase names. For each name use `CIB_<NAME>_MERCHANT_ID`, `API_PASSWORD`, `WEBHOOK_SECRET` and optional `SANDBOX` under the same prefix.
- Select a scoped client with `for_account()` or `for_currency()`. Currency selection looks for the configured mapping or the lowercase code (`huf`, `eur`, `usd`). Missing accounts fail closed. Keep using the selected client for callbacks and reconciliation.
- `is_sandbox()` and `checkout_script_url()` report the current mode and script URL. The `TEST` prefix or `CIB_SANDBOX=true` sets the sandbox indicator. A flag alone cannot turn live credentials into test credentials. Both profiles use the same host.
- The API root is `/api/rest/version/{version}/merchant/{merchantId}`. Only configure a trusted HTTPS proxy. Loopback HTTP is supported for local tests. The SDK supplies Basic authentication as `merchant.{merchantId}` with the API password and rejects redirects.

## Transactions

These are independent calls. Choose the operation for the current payment state. Use fresh transaction IDs for each write and persist them before sending the request.

```rust
use laravel_cib_payment::Payment;

let order = client.retrieve_order("order-42").await?;
let tx = client.retrieve_transaction("order-42", "auth-1").await?;
let capture = client
    .capture("order-42", "cap-1", Payment::new(14900, "HUF").with_reference("invoice-42"))
    .await?;
let refund = client
    .refund("order-42", "ref-1", Payment::new(900, "HUF").with_reference("return-42"), Some("cap-1"))
    .await?;
let eur_refund = eur
    .refund("order-43", "ref-2", Payment::new(9.95, "EUR"), None)
    .await?;
let voided = client.void("order-42", "void-1", "auth-1").await?;
```

Set `operation: Operation::Authorize` to authorize first. Pass `None` for gateway selection of the refund target. Match `Error::Gateway { status, cause, explanation, field, validation_type }`. Orders use `Option<Status>` with `Status::Unknown` for unrecognized values. Response monetary fields are exact decimal strings; compare them with exact decimal arithmetic.

Request amounts are positive major units. HUF uses whole forints up to 1,000,000,000,000. EUR and USD allow at most two decimals.

## Reconciliation and webhook delivery

1. Match the return route to the stored attempt and compare `resultIndicator` with the stored `successIndicator` in constant time. Use the result for browser feedback.
2. On the HTTPS notification route, verify `X-Notification-Secret` before using the payload. The verifier rejects missing or duplicate secrets and parses `X-Notification-Id` and `X-Notification-Attempt`. This is a shared header secret. Deduplicate deliveries and handle out-of-order events.
3. Before fulfillment, retrieve the order under the original merchant. Check the ID, currency, captured and refunded totals and status against local records. An authorization alone does not collect funds. Make fulfillment atomic and idempotent across both routes.
4. Check the transaction result even after HTTP success. On timeouts or unknown outcomes, retrieve the original transaction and order before considering another write. The SDK makes no application-level retries.

## Development

The [gateway fixtures](tests/gateway.json) drive local HTTP tests with synthetic credentials. Run from a source checkout.

```sh
cargo test --all-features && cargo test --no-default-features
```

See [security guidance](SECURITY.md) and [the integration index](llms.txt). Install the optional coding skill with `npx skills add Appforge-Solution/laravel-rust-cib-payment`.

### Official gateway references

[Initiate Checkout](https://cibpaynow.gateway.mastercard.com/api/documentation/apiDocumentation/rest-json/version/100/operation/Hosted%20Checkout%3A%20Initiate%20Checkout.html) · [Retrieve Order](https://cibpaynow.gateway.mastercard.com/api/documentation/apiDocumentation/rest-json/version/100/operation/Transaction%3A%20%20Retrieve%20Order.html) · [CIB gateway authentication](https://cibpaynow.gateway.mastercard.com/api/documentation/integrationGuidelines/directPayment/sendTransactionRequest.html?locale=en_US)

### More AppForge packages

Other CIB SDKs · [PHP and Laravel](https://github.com/Appforge-Solution/laravel-cib-payment) · [Go and Laravel Go](https://github.com/Appforge-Solution/laravel-go-cib-payment)

[OTP SimplePay](https://github.com/Appforge-Solution/laravel-simplepay) · [Hungarian shipping carriers](https://github.com/Appforge-Solution/laravel-rust-hu-carriers)

<sub>Maintained by [AppForge Solution Kft.](https://appforge.hu) — custom enterprise ERP, e-commerce, and production AI engineering in Budapest & the EU.</sub>
