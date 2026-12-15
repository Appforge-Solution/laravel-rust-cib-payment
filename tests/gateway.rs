use base64::{Engine, engine::general_purpose::STANDARD};
use laravel_cib_payment::*;
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

const SECRET: &str = "0123456789abcdef0123456789abcdef";

async fn serve(listener: TcpListener) {
    let cases: Vec<Value> = serde_json::from_str(include_str!("gateway.json")).unwrap();
    for case in cases {
        let (socket, _) = listener.accept().await.unwrap();
        let mut stream = BufReader::new(socket);
        let mut line = String::new();
        stream.read_line(&mut line).await.unwrap();
        assert_eq!(
            line,
            format!(
                "{} /proxy/api/rest/version/99/merchant/TEST%2Feu/{} HTTP/1.1\r\n",
                case["method"].as_str().unwrap(),
                case["path"].as_str().unwrap()
            )
        );
        let mut size = 0;
        let mut auth = false;
        loop {
            line.clear();
            assert_ne!(stream.read_line(&mut line).await.unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            let (k, v) = line.trim().split_once(": ").unwrap();
            if k.eq_ignore_ascii_case("content-length") {
                size = v.parse().unwrap()
            }
            if k.eq_ignore_ascii_case("authorization") {
                auth = v
                    == format!(
                        "Basic {}",
                        STANDARD.encode("merchant.TEST/eu:fixture-password")
                    )
            }
        }
        assert!(auth);
        let mut bytes = vec![0; size];
        stream.read_exact(&mut bytes).await.unwrap();
        let payload = if size == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        assert_eq!(payload, case["body"]);
        let body = case["response"].to_string();
        let status = case["status"].as_u64().unwrap();
        let location = if status == 307 {
            "Location: /unexpected\r\n"
        } else {
            ""
        };
        let reply = format!(
            "HTTP/1.1 {status} Test\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(reply.as_bytes()).await.unwrap();
    }
}

#[tokio::test]
async fn gateway_contract() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/proxy", listener.local_addr().unwrap());
    let server = tokio::spawn(serve(listener));
    let cfg = Config {
        default: Account::new("main", "fixture-password", SECRET),
        accounts: [(
            "eu".into(),
            Account::new("TEST/eu", "fixture-password", SECRET),
        )]
        .into(),
        currency_accounts: [("EUR".into(), "eu".into())].into(),
        base_url: format!("{base}/"),
        version: 99,
    };
    let original = Client::new(cfg).unwrap();
    let c = original.for_currency("EUR").unwrap();
    assert!(c.is_sandbox() && !original.is_sandbox());
    assert!(!format!("{c:?}").contains(SECRET) && !format!("{c:?}").contains("fixture-password"));
    let session = c
        .initiate_checkout(Checkout {
            order_id: "A/B",
            amount: "12.3",
            currency: "EUR",
            merchant_name: "Example",
            return_url: "https://example.org/return",
            operation: Operation::Authorize,
            merchant_url: Some("https://example.org"),
            cancel_url: Some("https://example.org/cancel"),
            timeout_url: Some("https://example.org/timeout"),
            locale: Some("hu_HU"),
            description: Some("Order"),
            reference: Some("r"),
        })
        .await
        .unwrap();
    assert_eq!(session.session_id, "S");
    assert_eq!(session.session_version.as_deref(), Some("v"));
    assert_eq!(session.checkout_mode.as_deref(), Some("WEBSITE"));
    assert_eq!(
        session.checkout_script_url,
        format!("{base}/static/checkout/checkout.min.js")
    );
    assert!(verify_return(&session.success_indicator, "expected"));
    let order = c.retrieve_order("A/B").await.unwrap();
    assert_eq!(order.status, Some(Status::PartiallyCaptured));
    assert_eq!(order.total_authorized_amount.as_deref(), Some("12.30"));
    assert_eq!(order.total_captured_amount.as_deref(), Some("10"));
    assert_eq!(order.transactions[0].transaction.id, "t/1");
    assert_eq!(
        c.retrieve_transaction("A/B", "t/1")
            .await
            .unwrap()
            .response
            .unwrap()
            .gateway_code
            .as_deref(),
        Some("APPROVED")
    );
    let payment = || Payment {
        amount: "10",
        currency: "EUR",
        reference: Some("r"),
    };
    c.capture("A/B", "t/2", payment()).await.unwrap();
    c.refund("A/B", "t/3", payment(), Some("t/2"))
        .await
        .unwrap();
    c.void("A/B", "t/4", "t/2").await.unwrap();
    let Error::Gateway {
        status,
        cause,
        field,
        validation_type,
        explanation,
    } = c.retrieve_order("error").await.unwrap_err()
    else {
        panic!("gateway error")
    };
    assert_eq!(status, 400);
    assert_eq!(cause, "INVALID_REQUEST");
    assert_eq!(field, "order.amount");
    assert_eq!(validation_type, "INVALID");
    assert_eq!(explanation, "[redacted] [redacted]");
    assert!(matches!(
        c.retrieve_order("redirect").await,
        Err(Error::Gateway { status: 307, .. })
    ));
    assert!(matches!(
        c.retrieve_order("bad").await,
        Err(Error::Response)
    ));
    assert!(matches!(c.retrieve_order("..").await, Err(Error::Invalid)));
    let purchase = c
        .initiate_checkout(Checkout {
            order_id: "B",
            amount: "14900.00",
            currency: "HUF",
            merchant_name: "Example",
            return_url: "https://example.org/return",
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(purchase.session_id, "HUF-SESSION");
    assert_eq!(purchase.session_version, None);
    assert!(
        matches!(c.retrieve_order("envelope").await,Err(Error::Gateway{status:200,cause,..}) if cause=="SERVER_FAILED")
    );
    server.await.unwrap();
}
#[test]
fn verification() {
    assert!(!verify_return("", "") && !verify_return("a", "b"));
    let mut account = Account::new("main", "fixture", SECRET);
    account.sandbox = true;
    let c = Client::new(Config {
        default: account,
        ..Default::default()
    })
    .unwrap();
    assert!(c.is_sandbox());
    let body = br#"{"order":{"id":"a"},"transaction":{"id":"t"},"result":"SUCCESS"}"#;
    let mut h = HeaderMap::new();
    assert!(c.verify_webhook(&h, body).is_err());
    h.insert("X-Notification-Secret", SECRET.parse().unwrap());
    h.insert("X-Notification-Id", "001".parse().unwrap());
    h.insert("X-Notification-Attempt", "2".parse().unwrap());
    let n = c.verify_webhook(&h, body).unwrap();
    assert_eq!(n.notification_id.as_deref(), Some("001"));
    assert_eq!(n.attempt, Some(2));
    assert_eq!(n.event.transaction.id, "t");
    assert!(c.verify_webhook(&h, b"invalid").is_err());
    h.insert("X-Notification-Attempt", "-1".parse().unwrap());
    assert!(c.verify_webhook(&h, body).is_err());
    h.insert("X-Notification-Attempt", "2".parse().unwrap());
    h.insert("X-Notification-Secret", "x".repeat(32).parse().unwrap());
    assert!(c.verify_webhook(&h, body).is_err());
    h.append("X-Notification-Secret", SECRET.parse().unwrap());
    assert!(c.verify_webhook(&h, body).is_err());
    assert!(
        Client::new(Config {
            default: Account::new("m", "fixture", "short"),
            ..Default::default()
        })
        .is_err()
    );
}
#[test]
fn amounts() {
    for s in [
        "0",
        "-1",
        "1.1",
        "1e3",
        "1,5",
        " 1",
        "1.",
        "1.000",
        "1000000000001",
    ] {
        assert!(format_amount(s, "HUF").is_err())
    }
    assert_eq!(format_amount("001.00", "HUF").unwrap(), "1");
    assert_eq!(format_amount("0.1", "USD").unwrap(), "0.10");
}
