use super::SecretKind;
use anyhow::{Context, Result};
use keyring::{Entry, Error};

// Keep the original credential service so upgrades can read existing Windows keys.
const SERVICE_NAME: &str = "com.echotype.app";

fn entry(kind: SecretKind) -> Result<Entry> {
    Entry::new(SERVICE_NAME, kind.account_name())
        .with_context(|| format!("Failed to create keyring entry for {}", kind.account_name()))
}

pub(super) fn get(kind: SecretKind) -> Result<Option<String>> {
    match entry(kind)?.get_password() {
        Ok(value) => Ok(Some(value).filter(|value| !value.trim().is_empty())),
        Err(Error::NoEntry) => Ok(None),
        Err(err) => {
            Err(err).with_context(|| format!("Failed to read secret {}", kind.account_name()))
        }
    }
}

pub(super) fn set(kind: SecretKind, value: &str) -> Result<()> {
    let entry = entry(kind)?;
    let result = if value.is_empty() {
        match entry.delete_credential() {
            Err(Error::NoEntry) => Ok(()),
            result => result,
        }
    } else {
        entry.set_password(value)
    };
    result.with_context(|| format!("Failed to update secret {}", kind.account_name()))
}
