//! Platform capabilities and OS sandbox adapters (§19.13).
//!
//! `detect()` reports which confinement backends are actually usable on this
//! host; the `sandbox` module turns a `SandboxPolicy` into a concrete confined
//! launch for child process trees (Windows job objects + restricted token,
//! Linux Landlock, macOS Seatbelt).

pub mod sandbox;

pub use sandbox::{
    SandboxBackend, SandboxCapabilities, SandboxPlan, SandboxPolicy, SandboxSelfTest, SandboxSpec,
    detect,
};
