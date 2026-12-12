use super::{ImageTranslateProviderId, OpenAiProfileId};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Mutex;

#[cfg(not(target_os = "macos"))]
mod credential_store;
#[cfg(any(target_os = "macos", test))]
mod private_file;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretKind {
    DeeplApiKey,
    TencentSecretId,
    TencentSecretKey,
    YoudaoAppId,
    OpenAiApiKey(OpenAiProfileId),
    ImageTranslateApiKey(ImageTranslateProviderId),
    #[serde(skip)]
    LegacyOpenAiApiKey,
}

impl SecretKind {
    fn account_name(&self) -> &'static str {
        match self {
            SecretKind::DeeplApiKey => "deepl_api_key",
            SecretKind::TencentSecretId => "tencent_secret_id",
            SecretKind::TencentSecretKey => "tencent_secret_key",
            SecretKind::YoudaoAppId => "youdao_image_app_id",
            SecretKind::OpenAiApiKey(OpenAiProfileId::OpenAi) => "openai_api_key_openai",
            SecretKind::OpenAiApiKey(OpenAiProfileId::DeepSeek) => "openai_api_key_deepseek",
            SecretKind::OpenAiApiKey(OpenAiProfileId::SiliconFlow) => "openai_api_key_siliconflow",
            SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian) => "openai_api_key_bailian",
            SecretKind::OpenAiApiKey(OpenAiProfileId::Ollama) => "openai_api_key_ollama",
            SecretKind::OpenAiApiKey(OpenAiProfileId::Custom) => "openai_api_key_custom",
            SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian) => {
                "image_translate_api_key_bailian"
            }
            SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Youdao) => {
                "image_translate_api_key_youdao"
            }
            SecretKind::LegacyOpenAiApiKey => "openai_api_key",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretStatus {
    pub has_deepl_key: bool,
    pub has_tencent_id: bool,
    pub has_tencent_key: bool,
    pub has_youdao_app_id: bool,
    pub openai_key_profiles: BTreeSet<OpenAiProfileId>,
    pub image_translate_key_providers: BTreeSet<ImageTranslateProviderId>,
}

pub struct SecretStore {
    #[cfg(target_os = "macos")]
    private_file: private_file::PrivateFile,
    status_cache: Mutex<Option<SecretStatus>>,
}

impl SecretStore {
    pub fn new(#[cfg(target_os = "macos")] path: PathBuf) -> Self {
        Self {
            #[cfg(target_os = "macos")]
            private_file: private_file::PrivateFile::new(path),
            status_cache: Mutex::new(None),
        }
    }

    pub(crate) fn read(&self, kind: SecretKind) -> Result<Option<String>> {
        #[cfg(target_os = "macos")]
        {
            self.private_file.get(kind)
        }
        #[cfg(not(target_os = "macos"))]
        {
            credential_store::get(kind)
        }
    }

    pub fn get(&self, kind: SecretKind) -> Option<String> {
        self.read(kind).ok().flatten()
    }

    fn write(&self, kind: SecretKind, value: &str) -> Result<()> {
        #[cfg(target_os = "macos")]
        {
            self.private_file.set(kind, value)
        }
        #[cfg(not(target_os = "macos"))]
        {
            credential_store::set(kind, value)
        }
    }

    pub fn set(&self, kind: SecretKind, value: &str) -> Result<()> {
        let mut cache = self
            .status_cache
            .lock()
            .expect("secret status lock poisoned");
        let value = value.trim();
        self.write(kind, value)?;
        if let Some(status) = cache.as_mut() {
            let present = !value.is_empty();
            match kind {
                SecretKind::DeeplApiKey => status.has_deepl_key = present,
                SecretKind::TencentSecretId => status.has_tencent_id = present,
                SecretKind::TencentSecretKey => status.has_tencent_key = present,
                SecretKind::YoudaoAppId => status.has_youdao_app_id = present,
                SecretKind::OpenAiApiKey(id) if present => {
                    status.openai_key_profiles.insert(id);
                }
                SecretKind::OpenAiApiKey(id) => {
                    status.openai_key_profiles.remove(&id);
                }
                SecretKind::ImageTranslateApiKey(id) if present => {
                    status.image_translate_key_providers.insert(id);
                }
                SecretKind::ImageTranslateApiKey(id) => {
                    status.image_translate_key_providers.remove(&id);
                }
                SecretKind::LegacyOpenAiApiKey => {}
            }
        }
        Ok(())
    }

    pub fn delete(&self, kind: SecretKind) -> Result<()> {
        self.set(kind, "")
    }

    pub fn status(&self) -> SecretStatus {
        let mut cache = self
            .status_cache
            .lock()
            .expect("secret status lock poisoned");
        let has = |kind| self.get(kind).is_some();
        cache
            .get_or_insert_with(|| SecretStatus {
                has_deepl_key: has(SecretKind::DeeplApiKey),
                has_tencent_id: has(SecretKind::TencentSecretId),
                has_tencent_key: has(SecretKind::TencentSecretKey),
                has_youdao_app_id: has(SecretKind::YoudaoAppId),
                openai_key_profiles: OpenAiProfileId::ALL
                    .into_iter()
                    .filter(|&id| has(SecretKind::OpenAiApiKey(id)))
                    .collect(),
                image_translate_key_providers: [ImageTranslateProviderId::Bailian, ImageTranslateProviderId::Youdao]
                    .into_iter()
                    .filter(|&id| has(SecretKind::ImageTranslateApiKey(id)))
                    .collect(),
            })
            .clone()
    }

    pub fn migrate_openai_key(&self, id: OpenAiProfileId) -> Result<()> {
        let legacy_kind = SecretKind::LegacyOpenAiApiKey;
        let Some(legacy) = self.read(legacy_kind)? else {
            return Ok(());
        };
        let profile_kind = SecretKind::OpenAiApiKey(id);
        match self.read(profile_kind)? {
            Some(saved) if saved != legacy => return Ok(()),
            Some(_) => {}
            None => self.set(profile_kind, &legacy)?,
        }
        self.delete(legacy_kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_profiles_have_separate_credential_accounts() {
        let accounts: BTreeSet<_> = OpenAiProfileId::ALL
            .into_iter()
            .map(|id| SecretKind::OpenAiApiKey(id).account_name())
            .collect();
        assert_eq!(accounts.len(), OpenAiProfileId::ALL.len());
        assert!(!accounts.contains(SecretKind::LegacyOpenAiApiKey.account_name()));
        assert_eq!(
            serde_json::from_str::<SecretKind>(r#"{"openAiApiKey":"bailian"}"#).unwrap(),
            SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian)
        );
        assert_eq!(
            serde_json::from_str::<SecretKind>(r#"{"imageTranslateApiKey":"bailian"}"#).unwrap(),
            SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian)
        );
        assert_eq!(
            SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian).account_name(),
            "image_translate_api_key_bailian"
        );
    }

    #[test]
    fn image_translate_secret_is_isolated_from_bailian_openai_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let file = private_file::PrivateFile::new(path.clone());
        let text_key = SecretKind::OpenAiApiKey(OpenAiProfileId::Bailian);
        let img_key = SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Bailian);
        let youdao = SecretKind::ImageTranslateApiKey(ImageTranslateProviderId::Youdao);
        assert_eq!(serde_json::to_string(&youdao).unwrap(), r#"{"imageTranslateApiKey":"youdao"}"#);
        assert_eq!(serde_json::to_string(&SecretKind::YoudaoAppId).unwrap(), r#""youdaoAppId""#);
        file.set(text_key, "sk-text-bailian").unwrap();
        file.set(img_key, "sk-img-bailian").unwrap();
        file.set(SecretKind::YoudaoAppId, "app-id").unwrap();
        file.set(youdao, "image-secret").unwrap();

        let reopened = private_file::PrivateFile::new(path);
        assert_eq!(reopened.get(text_key).unwrap().as_deref(), Some("sk-text-bailian"));
        assert_eq!(reopened.get(img_key).unwrap().as_deref(), Some("sk-img-bailian"));
        reopened.set(img_key, "").unwrap();
        assert!(reopened.get(img_key).unwrap().is_none());
        assert_eq!(reopened.get(SecretKind::YoudaoAppId).unwrap().as_deref(), Some("app-id"));
        assert_eq!(reopened.get(youdao).unwrap().as_deref(), Some("image-secret"));
        assert_eq!(reopened.get(text_key).unwrap().as_deref(), Some("sk-text-bailian"));
    }
}
