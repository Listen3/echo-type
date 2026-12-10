use lru::LruCache;
use std::num::NonZeroUsize;
use std::sync::Mutex;

use crate::config::{AppConfig, OpenAiProfileId, ProviderId};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub provider: ProviderId,
    pub openai_profile: Option<(OpenAiProfileId, u64)>,
    pub source_lang: String,
    pub target_lang: String,
    pub text: String,
}

impl CacheKey {
    pub fn new(config: &AppConfig, source_lang: &str, target_lang: &str, text: &str) -> Self {
        Self {
            provider: config.active_provider,
            openai_profile: (config.active_provider == ProviderId::OpenAiCompat)
                .then_some((config.openai_compat.active_profile, config.openai_compat.revision)),
            source_lang: source_lang.into(),
            target_lang: target_lang.into(),
            text: text.into(),
        }
    }
}

pub struct TranslationCache {
    inner: Mutex<LruCache<CacheKey, String>>,
}

impl TranslationCache {
    pub fn new(capacity: usize) -> Self {
        let cap = NonZeroUsize::new(capacity.max(1)).expect("capacity >= 1");
        Self {
            inner: Mutex::new(LruCache::new(cap)),
        }
    }

    pub fn get(&self, key: &CacheKey) -> Option<String> {
        self.inner.lock().ok()?.get(key).cloned()
    }

    pub fn put(&self, key: CacheKey, translated: String) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.put(key, translated);
        }
    }

    pub fn remove(&self, key: &CacheKey) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.pop(key);
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lru_caches_and_evicts_oldest() {
        let cache = TranslationCache::new(2);
        let k1 = CacheKey {
            provider: ProviderId::Deepl,
            openai_profile: None,
            source_lang: "zh".into(),
            target_lang: "en".into(),
            text: "一".into(),
        };
        let k2 = CacheKey {
            text: "二".into(),
            ..k1.clone()
        };
        let k3 = CacheKey {
            text: "三".into(),
            ..k1.clone()
        };

        cache.put(k1.clone(), "one".into());
        cache.put(k2.clone(), "two".into());
        assert_eq!(cache.get(&k1).as_deref(), Some("one"));
        cache.put(k3.clone(), "three".into());
        // k2 was least recently used because k1 was read
        assert!(cache.get(&k2).is_none());
        assert_eq!(cache.get(&k1).as_deref(), Some("one"));
        assert_eq!(cache.get(&k3).as_deref(), Some("three"));
    }

    #[test]
    fn cached_openai_translations_are_scoped_to_the_active_profile() {
        let cache = TranslationCache::new(2);
        let mut config = AppConfig {
            active_provider: ProviderId::OpenAiCompat,
            ..AppConfig::default()
        };
        let openai = CacheKey::new(&config, "zh", "en", "你好");
        cache.put(openai.clone(), "Hi".into());
        config.openai_compat.active_profile = OpenAiProfileId::Bailian;
        assert!(cache
            .get(&CacheKey::new(&config, "zh", "en", "你好"))
            .is_none());
        assert_eq!(cache.get(&openai).as_deref(), Some("Hi"));
        config.openai_compat.apply_profile(OpenAiProfileId::OpenAi, Default::default());
        assert!(cache
            .get(&CacheKey::new(&config, "zh", "en", "你好"))
            .is_none());
    }
}
