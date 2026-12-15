use laravel_cib_payment::{Account, Client, Config};

// A separate integration test process starts without a global provider.
#[test]
fn client_leaves_the_process_tls_provider_unset() {
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
    Client::new(Config {
        default: Account::new("TESTMERCHANT", "test-password", ""),
        ..Config::default()
    })
    .unwrap();
    assert!(rustls::crypto::CryptoProvider::get_default().is_none());
}
