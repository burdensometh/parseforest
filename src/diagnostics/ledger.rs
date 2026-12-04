//! Compatibility path for the diagnostic lifecycle ledger API.
//!
//! The implementation lives in [`super::lifecycle`]; this module re-exports
//! it under the shorter `diagnostics::ledger` path.

pub use super::lifecycle::*;
