use lru::LruCache;
use std::num::NonZeroUsize;
use std::sync::Mutex;

use crate::config::ProviderId;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub provider: ProviderId,
    pub source_lang: String,
    pub target_lang: String,
    pub text: String,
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
}
