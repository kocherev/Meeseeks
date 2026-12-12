use meeseeks_device::{Device, pairing};
use std::fs;

#[tokio::test]
async fn sign_out_has_exclusive_access_to_the_credential_and_cache() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("phone");
    pairing::local(&dir, home.path())?;
    let pairing = dir.join("pairing.json");
    let owner = fs::File::open(&pairing)?;
    owner.try_lock()?;
    // A client retiring the device may already be clearing the credential.
    fs::write(pairing, b"")?;
    let Err(error) = Device::open(&dir).await else {
        panic!("A second client opened the locked device");
    };
    assert!(error.to_string().contains("Another client"), "{error}");
    assert!(!dir.join("cache.db").exists());
    Ok(())
}
