//! Everything the app remembers, and the rules around it.

mod model;
mod store;

pub use model::*;
pub use store::Store;

use std::fmt;

/// An error whose message can be shown to the user.
#[derive(Debug)]
pub struct Error(pub String);
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}

macro_rules! from_error {
    ($($source:ty => $context:literal),*) => {$(
        impl From<$source> for Error {
            fn from(e: $source) -> Self {
                Error(format!(concat!($context, ": {}"), e))
            }
        }
    )*};
}
from_error!(rusqlite::Error => "Database error", std::io::Error => "File error", serde_json::Error => "Invalid data");

pub(crate) fn fail<T>(message: impl Into<String>) -> Result<T> {
    Err(Error(message.into()))
}
