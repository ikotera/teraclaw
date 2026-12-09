//! OS の資格情報保管庫。OS の生のエラーは秘密を含みうるので渡さない。
use teraclaw_core::{
    SecretString,
    credentials::{CredentialError, CredentialStore},
};

pub const SERVICE_ENV: &str = "TERACLAW_KEYCHAIN_SERVICE";
pub const DEFAULT_SERVICE: &str = "com.ikotera.teraclaw";
const SUPPORTED: bool = cfg!(any(
    target_os = "macos",
    target_os = "windows",
    target_os = "linux"
));

pub struct OsCredentials {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    service: String,
}

impl OsCredentials {
    pub fn from_env() -> Result<Self, CredentialError> {
        if !SUPPORTED {
            return Err(CredentialError);
        }
        Ok(Self {
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            service: match std::env::var(SERVICE_ENV) {
                Ok(value) if !value.trim().is_empty() => value,
                Err(std::env::VarError::NotPresent) => DEFAULT_SERVICE.into(),
                _ => return Err(CredentialError),
            },
        })
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    fn entry(&self, account: &str) -> Result<keyring::Entry, CredentialError> {
        keyring::Entry::new(&self.service, account).map_err(|_| CredentialError)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
impl CredentialStore for OsCredentials {
    fn get(&self, account: &str) -> Result<Option<SecretString>, CredentialError> {
        match self.entry(account)?.get_password() {
            Ok(value) => Ok(Some(SecretString::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(CredentialError),
        }
    }
    fn set(&self, account: &str, secret: &SecretString) -> Result<(), CredentialError> {
        self.entry(account)?
            .set_password(secret.expose())
            .map_err(|_| CredentialError)
    }
    fn delete(&self, account: &str) -> Result<(), CredentialError> {
        match self.entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(CredentialError),
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
impl CredentialStore for OsCredentials {
    fn get(&self, _: &str) -> Result<Option<SecretString>, CredentialError> {
        Err(CredentialError)
    }
    fn set(&self, _: &str, _: &SecretString) -> Result<(), CredentialError> {
        Err(CredentialError)
    }
    fn delete(&self, _: &str) -> Result<(), CredentialError> {
        Err(CredentialError)
    }
}
