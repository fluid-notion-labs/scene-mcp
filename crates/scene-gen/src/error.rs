//! Error type for the generative-massing provider API.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("no images provided")]
    NoImages,

    #[error("multiview needs at least 2 images; use `single` for one")]
    TooFewForMultiview,

    #[error("multiview accepts at most 4 images (front, left, back, right)")]
    TooManyForMultiview,

    #[error("no API key: set {0}")]
    NoApiKey(&'static str),

    #[error("api error: {0}")]
    Api(String),

    #[error("task {0} failed: {1}")]
    TaskFailed(String, String),

    #[error("task {0} timed out after {1}s (last status: {2})")]
    Timeout(String, u64, String),

    #[error("io: {0}")]
    Io(#[from] std::io::Error),

    #[error("json: {0}")]
    Json(#[from] serde_json::Error),

    #[error("http: {0}")]
    Http(String),
}

pub type Result<T> = std::result::Result<T, Error>;
