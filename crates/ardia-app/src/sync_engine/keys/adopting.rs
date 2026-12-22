use crate::sync_engine::keys::{FileKeyStore, KeyStore};
use std::path::Path;
use zeroize::Zeroizing;

pub(crate) struct AdoptingKeyStore {
    secure: Box<dyn KeyStore>,
    legacy: FileKeyStore,
}

impl AdoptingKeyStore {
    pub(crate) fn new(secure: Box<dyn KeyStore>, legacy_directory: &Path) -> Self {
        AdoptingKeyStore {
            secure,
            legacy: FileKeyStore::new(legacy_directory),
        }
    }
}

impl KeyStore for AdoptingKeyStore {
    fn lookup(&self, account: &str) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        if let Some(found) = self.secure.lookup(account)? {
            if self
                .legacy
                .load(account)
                .is_some_and(|legacy| legacy.as_slice() == found.as_slice())
            {
                self.legacy.delete(account);
            }
            return Ok(Some(found));
        }
        let Some(legacy) = self.legacy.lookup(account)? else {
            return Ok(None);
        };
        let adopted = self.secure.save(&legacy, account)
            && self
                .secure
                .load(account)
                .is_some_and(|stored| stored.as_slice() == legacy.as_slice());
        if adopted {
            self.legacy.delete(account);
        } else {
            log::warn!("[sync] the sync key couldn't move into the system's secret store yet");
        }
        Ok(Some(legacy))
    }

    fn save(&self, secret: &[u8], account: &str) -> bool {
        let saved = self.secure.save(secret, account);
        if saved {
            self.legacy.delete(account);
        }
        saved
    }

    fn reachable(&self, account: &str) -> bool {
        self.secure.reachable(account)
    }

    fn delete(&self, account: &str) {
        self.secure.delete(account);
        self.legacy.delete(account);
    }
}
