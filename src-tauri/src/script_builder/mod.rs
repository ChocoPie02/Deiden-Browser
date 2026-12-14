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
//! - `batch`: one script over many profiles, a few at a time, abortable
//! - `recipe_import`: a recording's or a recipe's step list as a script
//! - `schedule`: scripts run on a cron, on chosen profiles, while the app is open
//!
//! - `service`: what the Tauri commands (`commands`) and the MCP `scripts`
//!   toolset (`mcp_server_script_tools.rs`) share
#![allow(dead_code)]

pub mod batch;
pub mod commands;
pub mod driver;
pub mod executor;
pub mod mcp_driver;
pub mod model;
pub mod recipe_import;
pub mod redactor;
pub mod schedule;
pub mod service;
pub mod store;
pub mod template;
pub mod validator;
