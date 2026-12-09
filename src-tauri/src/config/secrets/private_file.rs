use super::{SecretKind, SecretStatus};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use tempfile::NamedTempFile;

type Credentials = BTreeMap<String, String>;

pub struct SecretStore {
    path: PathBuf,
    write_lock: Mutex<()>,
}

impl SecretStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            write_lock: Mutex::new(()),
        }
    }

    fn read(&self) -> Result<Credentials> {
        match fs::read(&self.path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("密钥文件格式无效"))
            }
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(Credentials::new()),
            Err(err) => Err(err).context("无法读取本机密钥文件"),
        }
    }

    pub fn set(&self, kind: SecretKind, value: &str) -> Result<()> {
        let _guard = self
            .write_lock
            .lock()
            .map_err(|_| anyhow::anyhow!("密钥文件写入失败"))?;
        let mut entries = self.read()?;
        let value = value.trim();
        if value.is_empty() {
            if entries.remove(kind.account_name()).is_none() {
                return Ok(());
            }
        } else {
            entries.insert(kind.account_name().into(), value.into());
        }

        if entries.is_empty() {
            fs::remove_file(&self.path).context("无法删除本机密钥文件")?;
        } else {
            // NamedTempFile creates the file with mode 0600 before any data is written.
            let mut temp =
                NamedTempFile::new_in(self.path.parent().context("密钥文件缺少父目录")?)?;
            serde_json::to_writer(&mut temp, &entries)?;
            temp.flush()?;
            temp.as_file().sync_all()?;
            temp.persist(&self.path).context("无法保存本机密钥文件")?;
        }
        Ok(())
    }

    pub fn get(&self, kind: SecretKind) -> Option<String> {
        self.read().ok()?.remove(kind.account_name())
    }

    pub fn delete(&self, kind: SecretKind) -> Result<()> {
        self.set(kind, "")
    }

    pub fn status(&self) -> SecretStatus {
        let entries = self.read().unwrap_or_default();
        let has = |kind: SecretKind| entries.contains_key(kind.account_name());
        SecretStatus {
            has_deepl_key: has(SecretKind::DeeplApiKey),
            has_tencent_id: has(SecretKind::TencentSecretId),
            has_tencent_key: has(SecretKind::TencentSecretKey),
            has_openai_key: has(SecretKind::OpenAiApiKey),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn credentials_survive_restart_and_are_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let store = SecretStore::new(path.clone());
        assert!(!store.status().has_deepl_key);
        assert!(!path.exists());
        store.set(SecretKind::DeeplApiKey, " example ").unwrap();
        store.set(SecretKind::OpenAiApiKey, "other").unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let reopened = SecretStore::new(path.clone());
        assert_eq!(
            reopened.get(SecretKind::DeeplApiKey).as_deref(),
            Some("example")
        );
        reopened.delete(SecretKind::DeeplApiKey).unwrap();
        assert!(reopened.status().has_openai_key);
        reopened.delete(SecretKind::OpenAiApiKey).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn saving_preserves_an_unreadable_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        fs::write(&path, b"invalid").unwrap();
        let store = SecretStore::new(path.clone());
        assert!(store.set(SecretKind::DeeplApiKey, "example").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
    }
}
