use meeseeks_device::{Device, pairing};
use std::fs;

#[tokio::test]
async fn an_older_client_cannot_flush_a_sales_outbox_as_chad() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("phone");
    pairing::local(&dir, home.path())?;
    let old = dir.join("pairing.json");
    let new = dir.join("pairing-v2.json");
    fs::rename(&new, &old)?;
    let lock = fs::File::open(&old)?;
    lock.try_lock()?;
    assert!(Device::open(&dir).await.is_err());
    assert!(old.exists());
    drop(lock);
    let device = Device::open(&dir).await?;
    assert!(
        !old.exists(),
        "An old device can still open the shared credential"
    );
    assert!(new.exists());
    drop(device);
    Device::open(&dir).await?;
    Ok(())
}

#[tokio::test]
async fn sign_out_has_exclusive_access_to_the_credential_and_cache() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join("phone");
    pairing::local(&dir, home.path())?;
    let pairing = dir.join("pairing-v2.json");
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
