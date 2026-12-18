//! Library root for the demo workspace.
//!
//! The CLI in `main.rs` wires the `agent` loop to the `storage` journal; the
//! modules stay small on purpose so the Anuket graph view has a few clean
//! clusters to lay out.

pub mod agent;
pub mod storage;
