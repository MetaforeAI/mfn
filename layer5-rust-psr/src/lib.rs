//! Layer 5, the pure structural shape registry (Format 5): learns recurring
//! L3 (`together`) + L4 (`then`) subgraph geometries over unlabelled vertex
//! indices and scores candidate frontier completions. Zero Layer 2 codes,
//! zero embeddings, zero memory IDs.
pub mod v2;

pub use v2::{PsrStore, StoreConfig};
