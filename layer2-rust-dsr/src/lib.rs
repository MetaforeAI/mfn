//! MFN layer 2: the learned mapping over each pool's vector space. It keeps
//! pools and one mapping per caller vector pool, learns from what is active
//! together and answers activations and startup warm-up. It keeps no memory,
//! record, embedding of a memory or memory id. WAL receipts and committed LMDB
//! checkpoints; reached over its private v2 socket.
pub mod v2;

pub use v2::{DsrStore, StoreConfig, StoreError, StoreStats};
