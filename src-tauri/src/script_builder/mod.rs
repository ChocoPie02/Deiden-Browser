//! Local Script Builder: automation scripts as a node graph (`ScriptGraph`),
//! stored on this machine and run natively in Rust against any engine through
//! the `AutomationDriver` trait.
//!
//! Layout:
//! - `model`: the graph, its nodes and edges, as stored and as sent over MCP
//! - `store`: one JSON file per script under `<data_dir>/scripts/`
//! - `validator`: structural checks that need no browser
//! - `driver`: the engine-agnostic `AutomationDriver` trait
//! - `mcp_driver`: `AutomationDriver` over the MCP tool engine
//! - `executor`: walks a graph against a driver and records a `RunTrace`
//! - `template`: `{{profile|vars|secrets|totp.*}}` tokens
//! - `redactor`: masks the secrets and codes a run used (B13)
//!
//! Nothing outside this module calls into it yet: the Tauri commands and the
//! MCP `scripts` toolset come in the next phases (see
//! docs/architecture/06-RENCANA-EKSEKUSI.md, Fase 3 and 4).
#![allow(dead_code)]

pub mod driver;
pub mod executor;
pub mod mcp_driver;
pub mod model;
pub mod redactor;
pub mod store;
pub mod template;
pub mod validator;
