pub mod policy;
#[cfg(not(feature = "devnet-sandbox"))]
mod program;
#[cfg(feature = "devnet-sandbox")]
mod sandbox;
#[cfg(not(feature = "devnet-sandbox"))]
mod venue;

#[cfg(not(feature = "devnet-sandbox"))]
pub use program::{ID, process_instruction};
#[cfg(feature = "devnet-sandbox")]
pub use sandbox::{ID, process_instruction};
