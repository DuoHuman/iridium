//! Engine errors. No panics in production paths (AGENTS.md §2).
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VibeError {
    #[error("audio device: {0}")]
    Audio(String),
    #[error("decode {path}: {msg}")]
    Decode { path: String, msg: String },
    #[error("manifest: {0}")]
    Manifest(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("command queue full")]
    QueueFull,
}
