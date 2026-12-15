//! Typed errors returned by Tauri commands and Hub bridge helpers.
//!
//! Commands serialize errors as their display string so the frontend receives
//! the exact error message format it expects.

use std::{error::Error, fmt};

use serde::{Serialize, Serializer};
use serde_json::Value;

use crate::local_file::LocalFileError;

pub(crate) const DEFAULT_HUB_ERROR: &str = "The Hub returned an error";

#[derive(Debug)]
pub(crate) enum CommandError {
    HubNotReady,
    HubUnreachable(ureq::Error),
    HubResponseRead(ureq::Error),
    HubError(String),
    LocalFile(LocalFileError),
    NoActiveLoginSession,
    Login(anyhow::Error),
    TaskJoin(tauri::Error),
}

impl CommandError {
    pub(crate) fn from_hub_error_body(bytes: &[u8]) -> Self {
        let value: Value = serde_json::from_slice(bytes).unwrap_or(Value::Null);
        let message = value["error"]
            .as_str()
            .unwrap_or(DEFAULT_HUB_ERROR)
            .to_string();
        Self::HubError(message)
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HubNotReady => f.write_str("The Hub is not ready"),
            Self::HubUnreachable(error) => write!(f, "Could not reach the Hub: {error}"),
            Self::HubResponseRead(error) => write!(f, "{error}"),
            Self::HubError(message) => f.write_str(message),
            Self::LocalFile(error) => write!(f, "{error}"),
            Self::NoActiveLoginSession => f.write_str("No sign-in session is active"),
            Self::Login(error) => write!(f, "{error:#}"),
            Self::TaskJoin(error) => write!(f, "{error}"),
        }
    }
}

impl Error for CommandError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::HubUnreachable(error) | Self::HubResponseRead(error) => Some(error),
            Self::LocalFile(error) => Some(error),
            Self::Login(error) => Some(error.as_ref()),
            Self::TaskJoin(error) => Some(error),
            Self::HubNotReady | Self::HubError(_) | Self::NoActiveLoginSession => None,
        }
    }
}

impl Serialize for CommandError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl From<LocalFileError> for CommandError {
    fn from(error: LocalFileError) -> Self {
        Self::LocalFile(error)
    }
}

impl From<tauri::Error> for CommandError {
    fn from(error: tauri::Error) -> Self {
        Self::TaskJoin(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_errors_serialize_to_expected_ui_strings() {
        assert_eq!(
            serde_json::to_value(CommandError::HubNotReady).unwrap(),
            serde_json::json!("The Hub is not ready")
        );
        assert_eq!(
            serde_json::to_value(CommandError::HubError("Room not found".into())).unwrap(),
            serde_json::json!("Room not found")
        );
        assert_eq!(
            serde_json::to_value(CommandError::from_hub_error_body(
                br#"{"error":"Confirm Full access for this room"}"#
            ))
            .unwrap(),
            serde_json::json!("Confirm Full access for this room")
        );
        assert_eq!(
            serde_json::to_value(CommandError::from_hub_error_body(b"not json")).unwrap(),
            serde_json::json!(DEFAULT_HUB_ERROR)
        );
        assert_eq!(
            serde_json::to_value(CommandError::NoActiveLoginSession).unwrap(),
            serde_json::json!("No sign-in session is active")
        );
        let login_err = anyhow::anyhow!("inner cause").context("outer context");
        assert_eq!(
            serde_json::to_value(CommandError::Login(login_err)).unwrap(),
            serde_json::json!("outer context: inner cause")
        );
        assert_eq!(
            serde_json::to_value(CommandError::HubUnreachable(ureq::Error::HostNotFound)).unwrap(),
            serde_json::json!(format!(
                "Could not reach the Hub: {}",
                ureq::Error::HostNotFound
            ))
        );
        assert_eq!(
            serde_json::to_value(CommandError::HubResponseRead(ureq::Error::HostNotFound)).unwrap(),
            serde_json::json!(ureq::Error::HostNotFound.to_string())
        );
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::NotAbsolute {
                path: "relative.txt".into()
            }))
            .unwrap(),
            serde_json::json!("Not an absolute path: relative.txt")
        );
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "missing");
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::NotFound {
                path: "/tmp/missing.txt".into(),
                source: io_err,
            }))
            .unwrap(),
            serde_json::json!("File not found: /tmp/missing.txt (missing)")
        );
        let read_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::ReadFailed {
                path: "/tmp/secret.txt".into(),
                source: read_err,
            }))
            .unwrap(),
            serde_json::json!("Can't read /tmp/secret.txt: denied")
        );
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::NotAFile {
                path: "/tmp".into()
            }))
            .unwrap(),
            serde_json::json!("Not a file: /tmp")
        );
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::BinaryFile)).unwrap(),
            serde_json::json!("Binary file, can't preview")
        );
        assert_eq!(
            serde_json::to_value(CommandError::LocalFile(LocalFileError::ImageTooLarge {
                max_mb: 10
            }))
            .unwrap(),
            serde_json::json!("Image is larger than 10 MB, can't preview")
        );
    }
}
