//! GUI・OS に依存しない資格情報の保管。
use crate::SecretString;
use std::{collections::HashMap, sync::Mutex};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("The OS credential store is unavailable or access was denied.")]
pub struct CredentialError;

pub trait CredentialStore: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError>;
    fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError>;
    fn delete(&self, account: &str) -> Result<(), CredentialError>;
}

#[derive(Default)]
pub struct MemoryCredentials(Mutex<HashMap<String, SecretString>>);

impl CredentialStore for MemoryCredentials {
    fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError> {
        Ok(self
            .0
            .lock()
            .map_err(|_| CredentialError)?
            .get(account)
            .cloned())
    }
    fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError> {
        self.0
            .lock()
            .map_err(|_| CredentialError)?
            .insert(account.into(), secret.clone());
        Ok(())
    }
    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        self.0.lock().map_err(|_| CredentialError)?.remove(account);
        Ok(())
    }
}
