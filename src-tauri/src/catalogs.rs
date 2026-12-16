//! Short-lived, per-target caches for the server's command and model catalogs.
//! A prompt or a model switch invalidates the model entry; a new local port is
//! a new target and never reuses an older target's catalog.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::protocol::{CommandCatalog, ModelCatalog};

const DEFAULT_TTL: Duration = Duration::from_secs(15);
const MAX_MODEL_ENTRIES: usize = 16;

struct Cached<T> {
    port: u16,
    fetched: Instant,
    value: T,
}

pub struct CatalogCache {
    ttl: Duration,
    commands: Mutex<Option<Cached<CommandCatalog>>>,
    models: Mutex<HashMap<String, Cached<ModelCatalog>>>,
}

impl Default for CatalogCache {
    fn default() -> Self {
        Self::new()
    }
}

impl CatalogCache {
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_TTL)
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            commands: Mutex::new(None),
            models: Mutex::new(HashMap::new()),
        }
    }

    fn fresh<T>(cached: &Cached<T>, port: u16, ttl: Duration) -> bool {
        cached.port == port && cached.fetched.elapsed() < ttl
    }

    pub fn commands(&self, port: u16) -> Option<CommandCatalog> {
        let cache = self
            .commands
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .as_ref()
            .filter(|entry| Self::fresh(entry, port, self.ttl))
            .map(|entry| entry.value.clone())
    }

    pub fn store_commands(&self, port: u16, catalog: CommandCatalog) {
        *self
            .commands
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Cached {
            port,
            fetched: Instant::now(),
            value: catalog,
        });
    }

    fn model_key(port: u16, session_id: &str) -> String {
        format!("{port}:{session_id}")
    }

    pub fn models(&self, port: u16, session_id: &str) -> Option<ModelCatalog> {
        let cache = self
            .models
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache
            .get(&Self::model_key(port, session_id))
            .filter(|entry| Self::fresh(entry, port, self.ttl))
            .map(|entry| entry.value.clone())
    }

    pub fn store_models(&self, port: u16, session_id: &str, catalog: ModelCatalog) {
        let mut cache = self
            .models
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.len() >= MAX_MODEL_ENTRIES {
            cache.clear();
        }
        cache.insert(
            Self::model_key(port, session_id),
            Cached {
                port,
                fetched: Instant::now(),
                value: catalog,
            },
        );
    }

    /// Drops every model entry for one session, so a switch is visible at once.
    pub fn invalidate_models(&self, session_id: &str) {
        let suffix = format!(":{session_id}");
        let mut cache = self
            .models
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cache.retain(|key, _| !key.ends_with(&suffix));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(current: &str) -> ModelCatalog {
        ModelCatalog {
            providers: Vec::new(),
            current_model: current.to_owned(),
            current_provider: "openai".to_owned(),
            current_mode: None,
        }
    }

    fn commands() -> CommandCatalog {
        CommandCatalog {
            commands: Vec::new(),
        }
    }

    #[test]
    fn caches_per_target_and_honors_the_ttl() {
        let cache = CatalogCache::with_ttl(Duration::from_secs(60));
        assert!(cache.models(1, "s1").is_none());
        cache.store_models(1, "s1", models("a"));
        assert_eq!(cache.models(1, "s1").expect("hit").current_model, "a");
        assert!(cache.models(2, "s1").is_none());
        cache.invalidate_models("s1");
        assert!(cache.models(1, "s1").is_none());

        let expired = CatalogCache::with_ttl(Duration::ZERO);
        expired.store_models(1, "s1", models("a"));
        std::thread::sleep(Duration::from_millis(1));
        assert!(expired.models(1, "s1").is_none());
    }

    #[test]
    fn caches_the_command_catalog_per_target() {
        let cache = CatalogCache::with_ttl(Duration::from_secs(60));
        assert!(cache.commands(1).is_none());
        cache.store_commands(1, commands());
        assert!(cache.commands(1).is_some());
        assert!(cache.commands(2).is_none());
    }
}
