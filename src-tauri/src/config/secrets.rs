use serde::{Deserialize, Serialize};
#[cfg(target_os = "macos")]
mod private_file;
#[cfg(target_os = "macos")]
pub use private_file::SecretStore;
#[cfg(not(target_os = "macos"))]
mod credential_store;
#[cfg(not(target_os = "macos"))]
pub use credential_store::SecretStore;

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
