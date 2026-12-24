pub mod build;
pub mod manifest;
pub mod parts;

use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum ReleaseError {
    #[error("{path}: {error}")]
    File { path: PathBuf, error: std::io::Error },
    #[error("{0}")]
    Failed(String),
    #[error("a file is not in the right form: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Cargo.lock is not in the right form: {0}")]
    Lock(#[from] toml::de::Error),
    #[error(transparent)]
    Crypto(#[from] oaktree_crypto::CryptoError),
}

pub type Done<T> = Result<T, ReleaseError>;

pub trait At<T> {
    fn at(self, path: &Path) -> Done<T>;
}

impl<T> At<T> for std::io::Result<T> {
    fn at(self, path: &Path) -> Done<T> {
        self.map_err(|error| ReleaseError::File {
            path: path.to_path_buf(),
            error,
        })
    }
}

pub fn failed<T>(reason: impl Into<String>) -> Done<T> {
    Err(ReleaseError::Failed(reason.into()))
}
