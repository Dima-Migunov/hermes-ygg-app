use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::storage::atomic_file;
use crate::ticket;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientConfig {
    #[serde(default)]
    pub ticket: Option<String>,
}

pub struct ConfigStore {
    path: PathBuf,
    cached: ClientConfig,
    warning: Option<String>,
}

impl ConfigStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            cached: ClientConfig::default(),
            warning: None,
        }
    }

    pub fn load(&mut self) -> Result<ClientConfig, AppError> {
        if !self.path.exists() {
            self.cached = ClientConfig::default();
            return Ok(self.cached.clone());
        }
        let bytes = atomic_file::read_private(&self.path).map_err(|error| {
            AppError::configuration(format!(
                "The saved configuration could not be read ({}).",
                error.kind()
            ))
        })?;
        let config: ClientConfig = serde_json::from_slice(&bytes)
            .map_err(|_| AppError::configuration("The saved configuration is not valid JSON."))?;

        if let Some(ticket) = config.ticket.as_deref() {
            if let Err(error) = ticket::parse(ticket) {
                self.warning = Some(format!(
                    "The saved server ticket is invalid and was ignored. Save a new ticket in Settings. ({})",
                    error.message
                ));
                self.cached = ClientConfig::default();
                return Ok(self.cached.clone());
            }
        }
        self.cached = config;
        Ok(self.cached.clone())
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn get_cached(&self) -> ClientConfig {
        self.cached.clone()
    }

    pub fn save(&mut self, config: ClientConfig) -> Result<ClientConfig, AppError> {
        let ticket = match config.ticket {
            Some(value) => {
                let trimmed = value.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    ticket::parse(trimmed)?;
                    Some(trimmed.to_owned())
                }
            }
            None => None,
        };
        let normalized = ClientConfig { ticket };
        let payload = serde_json::to_vec_pretty(&normalized)
            .map_err(|_| AppError::internal("The configuration could not be encoded."))?;
        atomic_file::write_private(&self.path, &payload).map_err(|error| {
            AppError::internal(format!(
                "The configuration could not be saved ({}).",
                error.kind()
            ))
        })?;
        self.cached = normalized.clone();
        Ok(normalized)
    }
}

pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TICKET: &str = "ygg://[202:24ae:c219:8a4a:de94:eae2:b97e:ac87]:4242?key=3b6a27bcceb6a42d62a3a8d02a6f0d73653215771de243a63ac048a18b59da29";

    #[test]
    fn saves_and_restores_a_valid_ticket() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = config_path(dir.path());
        let mut store = ConfigStore::new(&path);
        store.load().expect("empty load");
        let saved = store
            .save(ClientConfig {
                ticket: Some(TICKET.to_owned()),
            })
            .expect("save");
        assert_eq!(saved.ticket.as_deref(), Some(TICKET));

        let mut restarted = ConfigStore::new(&path);
        let restored = restarted.load().expect("restart");
        assert_eq!(restored.ticket.as_deref(), Some(TICKET));
    }

    #[test]
    fn rejects_an_invalid_ticket_without_saving_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = config_path(dir.path());
        let mut store = ConfigStore::new(&path);
        store
            .save(ClientConfig {
                ticket: Some(TICKET.to_owned()),
            })
            .expect("first save");
        let error = store
            .save(ClientConfig {
                ticket: Some("ygg://nope".to_owned()),
            })
            .expect_err("invalid ticket");
        assert_eq!(error.code, crate::errors::ErrorCode::Ticket);
        assert_eq!(store.get_cached().ticket.as_deref(), Some(TICKET));
        let mut restarted = ConfigStore::new(&path);
        assert_eq!(
            restarted.load().expect("load").ticket.as_deref(),
            Some(TICKET)
        );
    }

    #[test]
    fn ignores_an_invalid_persisted_ticket_with_a_warning() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = config_path(dir.path());
        atomic_file::write_private(&path, br#"{"ticket":"ygg://bad"}"#).expect("write");
        let mut store = ConfigStore::new(&path);
        assert_eq!(store.load().expect("load"), ClientConfig::default());
        assert!(store.warning().expect("warning").contains("invalid"));
    }

    #[test]
    fn clears_a_ticket_with_an_empty_value() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut store = ConfigStore::new(config_path(dir.path()));
        store
            .save(ClientConfig {
                ticket: Some("   ".to_owned()),
            })
            .expect("clear");
        assert_eq!(store.get_cached().ticket, None);
    }
}
