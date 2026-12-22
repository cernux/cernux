//! Application error type.
//!
//! Error messages are shown in the UI. They must never contain secrets
//! (passwords, tokens, session keys, decrypted payloads or CLI stdout).

use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("The application is locked.")]
    Locked,
    #[error("No local vault exists yet.")]
    NotInitialised,
    #[error("A local vault already exists.")]
    AlreadyExists,
    /// Deliberately generic: does not reveal whether the file or the password was wrong.
    #[error("Unable to unlock with this password.")]
    BadPassword,
    #[error("The local vault failed an integrity check. It was not opened.")]
    Integrity,
    #[error("{0}")]
    Invalid(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("This action is not allowed from this window.")]
    Forbidden,
    #[error("Storage error: {0}")]
    Io(String),
    #[error("Cancelled.")]
    Cancelled,
    /// The user has to confirm it first (the message says why).
    #[error("{0}")]
    Confirm(String),
    #[error("{0}")]
    Other(String),
}

impl AppError {
    pub fn kind(&self) -> &'static str {
        match self {
            AppError::Locked => "locked",
            AppError::NotInitialised => "not_initialised",
            AppError::AlreadyExists => "already_exists",
            AppError::BadPassword => "bad_password",
            AppError::Integrity => "integrity",
            AppError::Invalid(_) => "invalid",
            AppError::NotFound(_) => "not_found",
            AppError::Forbidden => "forbidden",
            AppError::Io(_) => "io",
            AppError::Cancelled => "cancelled",
            AppError::Confirm(_) => "confirm",
            AppError::Other(_) => "other",
        }
    }

    pub fn invalid(msg: impl Into<String>) -> Self {
        AppError::Invalid(msg.into())
    }
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        // io::Error messages contain paths at most, never secret material.
        AppError::Io(e.kind().to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut st = s.serialize_struct("AppError", 2)?;
        st.serialize_field("kind", self.kind())?;
        st.serialize_field("message", &self.to_string())?;
        st.end()
    }
}

pub type AppResult<T> = Result<T, AppError>;
