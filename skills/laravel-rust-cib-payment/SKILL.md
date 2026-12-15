---
name: laravel-rust-cib-payment
description: Integrate or troubleshoot CIB Bank PayNow Hosted Checkout, MPGS REST transactions, browser returns and webhooks in Rust and Laravel Rust using laravel-cib-payment (laravel_cib_payment).
---

# CIB PayNow integration

Read the [SDK examples](https://github.com/Appforge-Solution/laravel-rust-cib-payment#quickstart) and [request fixtures](https://github.com/Appforge-Solution/laravel-rust-cib-payment/blob/main/tests/gateway.json) for the installed version.

- Start with `laravel-cib-payment (laravel_cib_payment)`. Rust 1.99+ (edition 2024), Tokio and Reqwest. Default feature `laravel` enables `laravel-rust 0.3`. For standalone use add `--no-default-features` to the installation command. Prefer Laravel for Rust: register `CibPaymentServiceProvider` and inject `Inject<Client>`. Use `Client::new(Config { .. })` only for standalone Rust.
- Select `for_account()` or `for_currency()` from trusted local configuration. Use the same scoped merchant on return, webhook and transaction routes. Sandbox testing requires CIB-issued TEST credentials.
- Use `initiate_checkout`, `verify_return`, `verify_webhook`, `retrieve_order`, `retrieve_transaction`, `capture`, `refund`, `void`. Set `operation: Operation::Authorize` to authorize first. Pass `None` for gateway selection of the refund target. Match `Error::Gateway { status, cause, explanation, field, validation_type }`. Orders use `Option<Status>` with `Status::Unknown` for unrecognized values. Response monetary fields are decimal strings.
- Calculate the amount server-side and pass a plain number in major units: `Checkout::new("order-42", 14900, "HUF", "Example", return_url)` or `Payment::new(19.95, "EUR")`. Never pass strings. HUF must be whole; EUR/USD allow two decimals; NaN, zero, negatives and `1.001` return `Error::Invalid`. Use `Checkout { operation: Operation::Authorize, ..Checkout::new(...) }` for optional fields. Save a unique payment attempt and its success indicator before returning the session ID. Load the SDK script and call `Checkout.configure({ session: { id } })`.
- Treat resultIndicator as browser feedback. Verify X-Notification-Secret before handling webhook data. Deduplicate notifications and reconcile order ID, currency, captured amount and refunds against the local attempt. Fulfill once inside a database transaction.
- Persist a fresh transaction ID for each financial operation. A refund or void target identifies the earlier transaction. Resolve ambiguous outcomes by retrieving it and the order before any retry.
- Exercise invalid secrets, duplicate deliveries, mismatched totals and partial captures with local fixtures. Run `cargo test --all-features && cargo test --no-default-features` in the SDK checkout. Avoid live financial operations during verification.
