//! Provider identity (`ProviderId` + spec table), fetch context, errors and the `Provider` trait

mod context;
mod error;
mod id;
pub mod pace_dispatch;
mod setup;
mod sign_in;
mod spec;
mod traits;

pub use context::*;
pub use error::*;
pub use id::*;
pub use setup::*;
pub use sign_in::*;
pub use spec::{ProviderMetadata, TokenAccountRoute};
pub use traits::*;
