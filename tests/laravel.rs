#![cfg(feature = "laravel")]
use laravel::Application;
use laravel_cib_payment::{CibPaymentServiceProvider, Client};
#[laravel::test]
async fn provider() {
    let app = Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(CibPaymentServiceProvider);
        })
        .with_envs([
            ("CIB_MERCHANT_ID", "main"),
            ("CIB_API_PASSWORD", "fixture"),
            ("CIB_ACCOUNTS", "eur"),
            ("CIB_EUR_MERCHANT_ID", "TEST-eu"),
            ("CIB_EUR_API_PASSWORD", "fixture"),
        ])
        .create();
    app.boot().await.unwrap();
    let c = app.resolve::<Client>().await;
    assert!(!c.is_sandbox() && c.for_currency("EUR").unwrap().is_sandbox());
    assert!(std::ptr::eq(&*c, &*app.resolve::<Client>().await));
}
