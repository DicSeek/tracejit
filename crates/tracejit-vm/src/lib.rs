pub mod cargo;
pub mod check;
pub mod ci;
#[cfg(feature = "fuzzing")]
#[doc(hidden)]
pub mod fuzzing;
pub mod git;
pub mod ir;
pub mod reader;
#[cfg(feature = "experimental")]
pub mod registry;
pub mod stats;

#[cfg(feature = "experimental")]
mod experimental;
#[cfg(feature = "experimental")]
pub use experimental::*;
