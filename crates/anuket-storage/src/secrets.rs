//! OS credential store bridge (§19.12).
//!
//! API keys and secrets are stored in the platform keyring (Windows
//! Credential Manager, macOS Keychain, freedesktop Secret Service), never in
//! SQLite or plaintext config. Wired behind the `keyring-store` feature so
//! the default build stays lean.

#[cfg(feature = "keyring-store")]
pub fn get_secret(service: &str, account: &str) -> anyhow::Result<Option<String>> {
    let entry = keyring::Entry::new(service, account)
        .map_err(|e| anyhow::anyhow!("open keyring entry failed: {e}"))?;
    match entry.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::anyhow!("read keyring entry failed: {e}")),
    }
}

#[cfg(feature = "keyring-store")]
pub fn set_secret(service: &str, account: &str, secret: &str) -> anyhow::Result<()> {
    let entry = keyring::Entry::new(service, account)
        .map_err(|e| anyhow::anyhow!("open keyring entry failed: {e}"))?;
    entry
        .set_password(secret)
        .map_err(|e| anyhow::anyhow!("write keyring entry failed: {e}"))
}

#[cfg(feature = "keyring-store")]
pub fn delete_secret(service: &str, account: &str) -> anyhow::Result<bool> {
    let entry = keyring::Entry::new(service, account)
        .map_err(|e| anyhow::anyhow!("open keyring entry failed: {e}"))?;
    match entry.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(e) => Err(anyhow::anyhow!("delete keyring entry failed: {e}")),
    }
}

#[cfg(not(feature = "keyring-store"))]
pub fn get_secret(_service: &str, _account: &str) -> anyhow::Result<Option<String>> {
    Ok(None)
}

#[cfg(not(feature = "keyring-store"))]
pub fn set_secret(_service: &str, _account: &str, _secret: &str) -> anyhow::Result<()> {
    anyhow::bail!("keyring-store feature is not enabled")
}

#[cfg(not(feature = "keyring-store"))]
pub fn delete_secret(_service: &str, _account: &str) -> anyhow::Result<bool> {
    anyhow::bail!("keyring-store feature is not enabled")
}
