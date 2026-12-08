use anyhow::{Context, Result};
use keyring::Entry;
use serde::{Deserialize, Serialize};
use std::sync::RwLock;

const SERVICE_NAME: &str = "com.echotype.app";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    DeeplApiKey,
    TencentSecretId,
    TencentSecretKey,
    OpenAiApiKey,
}

impl SecretKind {
    fn account_name(&self) -> &'static str {
        match self {
            SecretKind::DeeplApiKey => "deepl_api_key",
            SecretKind::TencentSecretId => "tencent_secret_id",
            SecretKind::TencentSecretKey => "tencent_secret_key",
            SecretKind::OpenAiApiKey => "openai_api_key",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretStatus {
    pub has_deepl_key: bool,
    pub has_tencent_id: bool,
    pub has_tencent_key: bool,
    pub has_openai_key: bool,
}

#[derive(Default)]
pub struct SecretStore {
    status_cache: RwLock<Option<SecretStatus>>,
}

impl SecretStore {
    pub fn new() -> Self {
        Self {
            status_cache: RwLock::new(None),
        }
    }

    fn update_cached_flag(&self, kind: SecretKind, present: bool) {
        if let Ok(mut guard) = self.status_cache.write() {
            if let Some(ref mut s) = *guard {
                match kind {
                    SecretKind::DeeplApiKey => s.has_deepl_key = present,
                    SecretKind::TencentSecretId => s.has_tencent_id = present,
                    SecretKind::TencentSecretKey => s.has_tencent_key = present,
                    SecretKind::OpenAiApiKey => s.has_openai_key = present,
                }
            }
        }
    }

    fn entry(kind: SecretKind) -> Result<Entry> {
        Entry::new(SERVICE_NAME, kind.account_name())
            .with_context(|| format!("Failed to create keyring entry for {}", kind.account_name()))
    }

    pub fn set(&self, kind: SecretKind, value: &str) -> Result<()> {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return self.delete(kind);
        }
        let entry = Self::entry(kind)?;
        entry
            .set_password(trimmed)
            .with_context(|| format!("Failed to save secret {}", kind.account_name()))?;
        self.update_cached_flag(kind, true);
        Ok(())
    }

    pub fn get(&self, kind: SecretKind) -> Option<String> {
        let entry = Self::entry(kind).ok()?;
        match entry.get_password() {
            Ok(val) if !val.trim().is_empty() => Some(val),
            _ => None,
        }
    }

    pub fn delete(&self, kind: SecretKind) -> Result<()> {
        let entry = Self::entry(kind)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {
                self.update_cached_flag(kind, false);
                Ok(())
            }
            Err(e) => Err(anyhow::anyhow!("Failed to delete secret: {}", e)),
        }
    }

    pub fn status(&self) -> SecretStatus {
        if let Ok(guard) = self.status_cache.read() {
            if let Some(ref cached) = *guard {
                return cached.clone();
            }
        }
        let fresh = SecretStatus {
            has_deepl_key: self.get(SecretKind::DeeplApiKey).is_some(),
            has_tencent_id: self.get(SecretKind::TencentSecretId).is_some(),
            has_tencent_key: self.get(SecretKind::TencentSecretKey).is_some(),
            has_openai_key: self.get(SecretKind::OpenAiApiKey).is_some(),
        };
        if let Ok(mut guard) = self.status_cache.write() {
            *guard = Some(fresh.clone());
        }
        fresh
    }
}
