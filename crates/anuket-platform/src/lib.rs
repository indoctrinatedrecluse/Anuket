//! Platform capabilities, OS sandbox adapters and updater primitives (§19.13, §19.15).
//!
//! `detect()` reports which confinement backends are actually usable on this
//! host; the `sandbox` module turns a `SandboxPolicy` into a concrete confined
//! launch for child process trees (Windows job objects + restricted token,
//! Linux Landlock, macOS Seatbelt); the `update` module parses GitHub release
//! metadata and selects platform packages for the updater.

pub mod sandbox;
pub mod update;

pub use sandbox::{
    SandboxBackend, SandboxCapabilities, SandboxPlan, SandboxPolicy, SandboxSelfTest, SandboxSpec,
    detect,
};
