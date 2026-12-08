//! Core library for the FH6 Car Extractor.
//!
//! Read-only against the game installation. Handles configuration, locating the
//! Forza Horizon 6 install, enumerating cars, extracting car archives and (later)
//! parsing the ForzaTech asset formats.

pub mod assets;
pub mod animation;
pub mod cars;
pub mod carbin;
pub mod car_audio;
pub mod audio_decode;
pub mod mod_pack;
pub mod mod_assets;
pub mod config;
pub mod engine_profile;
pub mod export;
pub mod extract;
pub mod grub;
pub mod install;
pub mod lamp;
pub mod projectors;
pub mod panels;
pub mod texture;
pub(crate) mod wheels;
pub mod surface;

pub use cars::{list_cars, CarEntry};
pub use config::Config;
pub use extract::{extract_car, ExtractManifest};
pub use install::GameInstall;

/// Errors shared across the crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("zip error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("not a Forza Horizon 6 installation: {0}")]
    NotAnInstall(String),

    #[error("car not found: {0}")]
    CarNotFound(String),

    #[error("unsafe archive entry path: {0}")]
    UnsafeEntry(String),

    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// Fingerprint of this exporter's sources, recorded in caches and export packs.
pub const BUILD_ID: &str = env!("FH6_BUILD_ID");

/// Fingerprint of the audio decoder sources. Decoded audio caches are keyed by it.
pub const AUDIO_DECODER_ID: &str = env!("FH6_AUDIO_DECODER_ID");

