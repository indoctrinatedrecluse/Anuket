//! Protocol interoperability for Anuket.
//!
//! * [`jsonrpc`] — minimal newline-delimited JSON-RPC 2.0 helpers shared by
//!   the MCP client and the ACP server.
//! * [`mcp`] — Model Context Protocol client over stdio (initialize,
//!   `tools/list`, `tools/call`) with `.anuket/mcp.json` configuration.
//! * [`browser`] — browser automation hooks: Playwright detection and headless
//!   Chromium/Chrome/Edge command builders (screenshots, DOM dumps).

pub mod browser;
pub mod jsonrpc;
pub mod mcp;
