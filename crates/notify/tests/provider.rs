use base64::{Engine, engine::general_purpose::STANDARD};
use meeseeks_notify::{Apns, valid_token};
use ring::{
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair},
};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

fn write_private(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::write(path, bytes).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn tokens_are_variable_length_hex_bytes() {
    assert!(valid_token("abcd"));
    assert!(valid_token(&"FF".repeat(64)));
    for malformed in ["", "0", "a/bc", "ab\ncd", "🔥", "   ", "0123456g"] {
        assert!(!valid_token(malformed));
    }
}

#[test]
fn only_a_private_valid_config_can_enable_sending() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("push.json");
    let key = dir.path().join("synthetic.p8");
    let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())
        .unwrap();
    write_private(
        &key,
        format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            STANDARD.encode(doc.as_ref())
        ),
    );
    let mut config = json!({
        "environment": "sandbox", "topic": "com.example.pilot",
        "team_id": "ABCDEFGHIJ", "key_id": "KLMNOPQRST", "key_file": key
    });
    write_private(&path, config.to_string());
    assert!(Apns::from_file(&path).is_ok());

    for file in [&path, &key] {
        fs::set_permissions(file, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Apns::from_file(&path).is_err());
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let link = dir.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(Apns::from_file(&link).is_err());
    for (field, value) in [
        ("environment", "test"),
        ("topic", "a\r\nb"),
        ("team_id", ""),
        ("key_id", "bogus"),
        ("endpoint", "https://example.invalid"),
    ] {
        let mut bad = config.clone();
        bad[field] = value.into();
        write_private(&path, bad.to_string());
        assert!(Apns::from_file(&path).is_err(), "{field}");
    }
    config["environment"] = "production".into();
    write_private(&path, config.to_string());
    assert!(Apns::from_file(&path).is_ok());
    write_private(&key, "this-is-a-synthetic-invalid-key");
    let error = Apns::from_file(&path).err().unwrap();
    assert!(!format!("{error:#}").contains("synthetic-invalid-key"));
}
