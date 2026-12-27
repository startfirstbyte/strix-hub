use crate::Hub;
use anyhow::{Context, Result, anyhow};
use std::sync::{Arc, Mutex, RwLock};

// keyring encodes Windows passwords as UTF-16 without a terminating NUL.
pub(super) fn check_windows_size(value: &str) -> Result<()> {
    if value.encode_utf16().count() > 1280 {
        tracing::warn!("MCP credential exceeds Windows size limit");
        anyhow::bail!("MCP environment exceeds the Windows credential limit of 2560 UTF-16 bytes");
    }
    Ok(())
}

// The error text can hold credential bytes or names, so only its kind may be logged.
pub(super) fn error_kind(error: &anyhow::Error) -> &'static str {
    use keyring::Error;
    match error.downcast_ref::<Error>() {
        Some(Error::PlatformFailure(_)) => "platform_failure",
        Some(Error::NoStorageAccess(_)) => "no_storage_access",
        Some(Error::NoEntry) => "no_entry",
        Some(Error::BadEncoding(_)) => "bad_encoding",
        Some(Error::TooLong(..)) => "too_long",
        Some(Error::Invalid(..)) => "invalid_attribute",
        Some(Error::Ambiguous(_)) => "ambiguous",
        // `keyring::Error` is non-exhaustive.
        Some(_) | None => "unknown",
    }
}

fn unavailable(operation: &'static str) -> impl FnOnce(anyhow::Error) -> anyhow::Error {
    move |error| {
        tracing::warn!(
            operation,
            kind = error_kind(&error),
            "MCP credential store operation failed"
        );
        anyhow!(ERROR)
    }
}

const KEY: &str = "mcp-mac-key";
const ERROR: &str = "MCP credential store unavailable";
pub(super) trait SecretStore: Send + Sync {
    fn check_size(&self, value: &str) -> Result<()> {
        if cfg!(windows) {
            check_windows_size(value)?;
        }
        Ok(())
    }
    fn get(&self, name: &str) -> Result<Option<String>>;
    fn set(&self, name: &str, value: &str) -> Result<()>;
    fn delete(&self, name: &str) -> Result<()>;
}

#[cfg(not(test))]
struct System;
#[cfg(not(test))]
impl SecretStore for System {
    fn get(&self, name: &str) -> Result<Option<String>> {
        match keyring::Entry::new("Strix MCP", name)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    fn set(&self, name: &str, value: &str) -> Result<()> {
        Ok(keyring::Entry::new("Strix MCP", name)?.set_password(value)?)
    }
    fn delete(&self, name: &str) -> Result<()> {
        match keyring::Entry::new("Strix MCP", name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

pub(crate) struct Secrets {
    backend: Arc<dyn SecretStore>,
    // A startup sweep must never delete a staged entry before its transaction commits.
    pub(super) sweep: RwLock<()>,
}

static KEY_CREATION: Mutex<()> = Mutex::new(());
impl Secrets {
    pub(super) fn new(backend: Arc<dyn SecretStore>) -> Self {
        Self {
            backend,
            sweep: RwLock::new(()),
        }
    }
    pub(super) fn get(&self, name: &str) -> Result<String> {
        self.backend
            .get(name)
            .map_err(unavailable("read"))?
            .context(ERROR)
    }
    pub(super) fn set(&self, name: &str, value: &str) -> Result<()> {
        self.backend.set(name, value).map_err(unavailable("write"))
    }
    pub(super) fn delete(&self, name: &str) -> Result<()> {
        self.backend.delete(name).map_err(unavailable("delete"))
    }
    pub(super) fn check_size(&self, value: &str) -> Result<()> {
        self.backend.check_size(value)
    }

    pub(super) fn existing_key(&self) -> Result<Option<String>> {
        self.backend.get(KEY).map_err(unavailable("read_key"))
    }

    pub(super) fn key(&self, create: bool) -> Result<String> {
        let _guard = crate::lock_or_recover(&KEY_CREATION, "MCP key creation");
        if let Some(key) = self.existing_key()? {
            return Ok(key);
        }
        if !create {
            tracing::warn!("MCP signing key is missing");
            anyhow::bail!("MCP server needs confirmation");
        }
        let key = crate::auth::new_token();
        self.set(KEY, &key)?;
        Ok(key)
    }
}
impl Hub {
    pub(super) fn secrets(&self) -> Result<&Secrets> {
        self.mcp_secrets.get().context(ERROR)
    }
    #[cfg(not(test))]
    pub(crate) fn init_mcp_secrets(self: &Arc<Self>) {
        self.mcp_secrets
            .get_or_init(|| Secrets::new(Arc::new(System)));
        let hub = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            if hub.cleanup_garbage().is_err() {
                tracing::warn!("MCP credential cleanup deferred");
            }
        });
    }
}
