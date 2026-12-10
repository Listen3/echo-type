use super::SecretKind;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::PathBuf;
use tempfile::NamedTempFile;

type Credentials = BTreeMap<String, String>;

pub(super) struct PrivateFile {
    path: PathBuf,
}

impl PrivateFile {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { path }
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

    pub(super) fn set(&self, kind: SecretKind, value: &str) -> Result<()> {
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

    pub(super) fn get(&self, kind: SecretKind) -> Result<Option<String>> {
        Ok(self.read()?.remove(kind.account_name()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::OpenAiProfileId;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn credentials_survive_restart_and_are_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let store = PrivateFile::new(path.clone());
        assert!(store.get(SecretKind::DeeplApiKey).unwrap().is_none());
        assert!(!path.exists());
        store.set(SecretKind::DeeplApiKey, " example ").unwrap();
        store.set(SecretKind::LegacyOpenAiApiKey, "other").unwrap();
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let reopened = PrivateFile::new(path.clone());
        assert_eq!(
            reopened.get(SecretKind::DeeplApiKey).unwrap().as_deref(),
            Some("example")
        );
        reopened.set(SecretKind::DeeplApiKey, "").unwrap();
        assert!(reopened
            .get(SecretKind::LegacyOpenAiApiKey)
            .unwrap()
            .is_some());
        reopened.set(SecretKind::LegacyOpenAiApiKey, "").unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn private_file_keeps_openai_profile_keys_separate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let deepseek = SecretKind::OpenAiApiKey(OpenAiProfileId::DeepSeek);
        let bailian = SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian);

        let store = PrivateFile::new(path.clone());
        store.set(deepseek, "test-deepseek").unwrap();
        store.set(bailian, "test-bailian").unwrap();

        let reopened = PrivateFile::new(path);
        assert_eq!(
            reopened.get(deepseek).unwrap().as_deref(),
            Some("test-deepseek")
        );
        assert_eq!(
            reopened.get(bailian).unwrap().as_deref(),
            Some("test-bailian")
        );
        reopened.set(deepseek, "").unwrap();
        assert!(reopened.get(deepseek).unwrap().is_none());
        assert_eq!(
            reopened.get(bailian).unwrap().as_deref(),
            Some("test-bailian")
        );
    }

    #[test]
    fn saving_preserves_an_unreadable_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        fs::write(&path, b"invalid").unwrap();
        let store = PrivateFile::new(path.clone());
        assert!(store.set(SecretKind::DeeplApiKey, "example").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
    }
}
