use super::*;
use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use http_body_util::{BodyExt, Full};
use hyper::{
    Request,
    body::{Bytes, Incoming},
    server::conn::http2,
    service::service_fn,
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use ring::{
    rand::SystemRandom,
    signature::{self, ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
};
use serde_json::Value;
use std::{
    convert::Infallible, fs::OpenOptions, io::Write, os::unix::fs::OpenOptionsExt, sync::Arc,
};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer},
};

fn provider() -> (Apns, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("key.p8");
    let config = dir.path().join("config.json");
    let rng = SystemRandom::new();
    let alg = &ECDSA_P256_SHA256_FIXED_SIGNING;
    let der = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
    let public = EcdsaKeyPair::from_pkcs8(alg, der.as_ref(), &rng)
        .unwrap()
        .public_key()
        .as_ref()
        .to_vec();
    let private = |path: &Path| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .unwrap()
    };
    writeln!(
        private(&key),
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        STANDARD.encode(der.as_ref())
    )
    .unwrap();
    serde_json::to_writer(
        private(&config),
        &json!({
            "environment": "sandbox", "topic":"com.example.pilot", "team_id":"ABCDEFGHIJ",
            "key_id":"KLMNOPQRST", "key_file":key
        }),
    )
    .unwrap();
    (Apns::from_file(&config).unwrap(), public)
}

#[test]
fn jwt_is_valid_and_renews_in_apple_window() {
    let (provider, public) = provider();
    let signed = provider.signer.bearer(100).unwrap();
    assert!(signed.is_sensitive());
    let jwt = signed.to_str().unwrap().strip_prefix("bearer ").unwrap();
    let (signed_part, sig) = jwt.rsplit_once('.').unwrap();
    let (header, claims) = signed_part.split_once('.').unwrap();
    let decode = |s| serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(s).unwrap()).unwrap();
    assert_eq!(decode(header), json!({"alg":"ES256","kid":"KLMNOPQRST"}));
    assert_eq!(decode(claims), json!({"iat":100,"iss":"ABCDEFGHIJ"}));
    signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, public)
        .verify(
            signed_part.as_bytes(),
            &URL_SAFE_NO_PAD.decode(sig).unwrap(),
        )
        .unwrap();
    assert_eq!(provider.signer.bearer(1299).unwrap(), signed);
    assert!(provider.signer.bearer(99).is_err());
    assert_ne!(provider.signer.bearer(3699).unwrap(), signed);
}

#[tokio::test]
async fn encrypted_alerts_are_private_merged_and_outcomes_are_distinct() -> Result<()> {
    let (mut provider, _) = provider();
    let cert = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()])?;
    let mut tls = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.cert.der().clone()],
            PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()).into(),
        )?;
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    provider.origin = format!("https://{}", listener.local_addr()?);
    provider.http = Apns::client()
        .tls_built_in_root_certs(false)
        .add_root_certificate(reqwest::Certificate::from_der(cert.cert.der())?)
        .build()?;
    let (tx, mut requests) = mpsc::channel(1);
    let service = service_fn(move |req: Request<Incoming>| {
        let tx = tx.clone();
        async move {
            let (head, data) = req.into_parts();
            let body =
                serde_json::from_slice::<Value>(&data.collect().await.unwrap().to_bytes()).unwrap();
            let (status, reason) = match body["job"].as_str().unwrap() {
                "1" | "2" | "3" => (200, ""),
                "4" => (400, "BadDeviceToken"),
                "5" => (400, "BadTopic"),
                "6" => (410, "Unregistered"),
                "7" => (429, "TooManyRequests"),
                "8" => (503, "ServiceUnavailable"),
                "9" => (403, "InvalidProviderToken"),
                "10" => (307, ""),
                "12" => (429, "TooManyProviderTokenUpdates"),
                "13" => (400, "DeviceTokenNotForTopic"),
                _ => (200, "mismatched id"),
            };
            let mut reply = hyper::Response::builder().status(status);
            if reason != "mismatched id" {
                reply = reply.header("apns-id", &head.headers["apns-id"]);
            }
            if status == 307 {
                reply = reply.header("location", "/redirect");
            }
            tx.send((head, body)).await.unwrap();
            let bytes = if reason.is_empty() {
                Bytes::new()
            } else {
                Bytes::from(json!({"reason":reason}).to_string())
            };
            Ok::<_, Infallible>(reply.body(Full::new(bytes)).unwrap())
        }
    });
    let server = tokio::spawn(async move {
        let (socket, _) = listener.accept().await.unwrap();
        let stream = TlsAcceptor::from(Arc::new(tls))
            .accept(socket)
            .await
            .unwrap();
        assert_eq!(stream.get_ref().1.alpn_protocol(), Some(b"h2".as_slice()));
        http2::Builder::new(TokioExecutor::new())
            .serve_connection(TokioIo::new(stream), service)
            .await
            .unwrap();
    });
    let route = "a".repeat(64);
    assert_eq!(
        provider.send("invalid!", 1, Alert::Complete, &route).await,
        Delivery::InvalidToken
    );
    assert_eq!(
        provider.send("ab", 0, Alert::Complete, &route).await,
        Delivery::Rejected
    );
    for invalid in ["", &"G".repeat(64)] {
        assert_eq!(
            provider.send("ab", 1, Alert::Complete, invalid).await,
            Delivery::Rejected
        );
    }
    let mut ids = Vec::new();
    for (job, kind, expected) in [
        (1, Alert::Complete, Delivery::Accepted),
        (1, Alert::Complete, Delivery::Accepted),
        (1, Alert::Attention, Delivery::Accepted),
        (2, Alert::Attention, Delivery::Accepted),
        (3, Alert::Failed, Delivery::Accepted),
        (4, Alert::Complete, Delivery::InvalidToken),
        (5, Alert::Failed, Delivery::Rejected),
        (6, Alert::Complete, Delivery::InvalidToken),
        (
            7,
            Alert::Complete,
            Delivery::RetryAfter(Duration::from_secs(60)),
        ),
        (
            8,
            Alert::Complete,
            Delivery::RetryAfter(Duration::from_secs(900)),
        ),
        (9, Alert::Complete, Delivery::Rejected),
        (10, Alert::Complete, Delivery::Rejected),
        (11, Alert::Complete, Delivery::Uncertain),
        (
            12,
            Alert::Attention,
            Delivery::RetryAfter(Duration::from_secs(1200)),
        ),
        (13, Alert::Complete, Delivery::InvalidToken),
        (1, Alert::Reminder, Delivery::Accepted),
    ] {
        assert_eq!(
            provider.send("ABcd", job, kind, &route).await,
            expected,
            "job {job}"
        );
        let (head, body) = requests.recv().await.unwrap();
        assert_eq!(head.method, "POST");
        assert_eq!(head.uri.path(), "/3/device/abcd");
        assert_eq!(head.version, Version::HTTP_2);
        assert_eq!(head.headers["apns-topic"], "com.example.pilot");
        assert_eq!(head.headers["apns-push-type"], "alert");
        assert!(head.headers[AUTHORIZATION].to_str()?.starts_with("bearer "));
        assert_eq!(head.headers["apns-id"], head.headers["apns-collapse-id"]);
        assert_eq!(head.headers["apns-priority"], "10");
        ids.push(head.headers["apns-id"].clone());
        assert_eq!(body["job"], job.to_string());
        assert_eq!(body["route"], route);
        if matches!(kind, Alert::Complete | Alert::Reminder) {
            let expected = if kind == Alert::Reminder {
                assert_ne!(ids.last().unwrap(), &ids[0]);
                "You have a reminder."
            } else {
                "Your result is ready."
            };
            assert_eq!(
                body,
                json!({"job":job.to_string(), "route":route, "aps":{
                    "alert":{"title":"Meeseeks","body":expected},
                    "sound":"default", "thread-id":"meeseeks"
                }})
            );
        }
    }
    assert_eq!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_ne!(ids[7], ids[8]);
    let fresh = "b".repeat(64);
    assert_eq!(
        provider.send("ABcd", 1, Alert::Complete, &fresh).await,
        Delivery::Accepted
    );
    let (head, body) = requests.recv().await.unwrap();
    assert_eq!(body["route"], fresh);
    assert_ne!(head.headers["apns-collapse-id"], ids[0]);
    assert!(requests.try_recv().is_err());
    server.abort();
    Ok(())
}
