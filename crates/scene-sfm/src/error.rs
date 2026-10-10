//! Error type for scene-sfm.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("provider {provider} unavailable: {reason}")]
    Unavailable { provider: &'static str, reason: String },
    #[error("failed to spawn {program}: {source}")]
    Spawn { program: String, source: std::io::Error },
    #[error("{stage} failed (exit {code}): {stderr_tail}")]
    Subprocess { stage: String, code: i32, stderr_tail: String },
    #[error("COLMAP model: {0}")]
    ModelParse(String),
    #[error("reconstruction produced no registered cameras")]
    NoCameras,
    #[error("no JPG frames in {0}")]
    NoFrames(std::path::PathBuf),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
