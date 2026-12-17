//! Provider identity (`ProviderId` + spec table), fetch context, errors and the `Provider` trait

mod context;
mod error;
mod id;
pub(crate) mod pace_dispatch;
mod setup;
mod spec;
mod traits;

pub use context::*;
pub use error::*;
pub use id::*;
pub use setup::*;
pub use spec::ProviderMetadata;
pub use traits::*;
