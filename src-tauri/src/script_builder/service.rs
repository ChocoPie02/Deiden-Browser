//! What the Tauri commands and the MCP `scripts` toolset share: the store
//! with coded errors, validation, and a debug run on a running profile.

use super::batch::{self, BatchHost, BatchRequest, BatchStatus};
use super::executor::{self, RunOptions, RunTrace};
use super::mcp_driver::McpToolDriver;
use super::model::ScriptGraph;
use super::redactor::RunRedactor;
use super::store::{self, StoreError};
use super::template::ProfileTemplate;
use super::validator::{self, Report};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub fn store_error(error: StoreError) -> String {
  match error {
    StoreError::NotFound => crate::backend_error("SCRIPT_NOT_FOUND"),
    StoreError::InvalidId => crate::backend_error("INVALID_SCRIPT_ID"),
    StoreError::NewerSchema(schema) => {
      serde_json::json!({ "code": "SCRIPT_NEWER_SCHEMA", "params": { "schema": schema.to_string() } })
        .to_string()
    }
    StoreError::Corrupt(detail) => crate::backend_error_with_detail("SCRIPT_UNREADABLE", detail),
    StoreError::Io(detail) => crate::backend_error_with_detail("INTERNAL_ERROR", detail),
  }
}

/// A script given as JSON by a caller: the stored shape, or why not.
pub fn parse_graph(value: serde_json::Value) -> Result<ScriptGraph, String> {
  serde_json::from_value(value)
    .map_err(|e| crate::backend_error_with_detail("SCRIPT_INVALID_JSON", e.to_string()))
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ScriptSummary {
  pub id: String,
  pub name: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
  pub tags: Vec<String>,
  pub node_count: usize,
  pub inputs: Vec<String>,
  pub updated_at: u64,
}

fn summary(graph: &ScriptGraph) -> ScriptSummary {
  ScriptSummary {
    id: graph.id.clone(),
    name: graph.name.clone(),
    description: graph.description.clone(),
    tags: graph.tags.clone(),
    node_count: graph.nodes.len(),
    inputs: graph.inputs.iter().map(|input| input.key.clone()).collect(),
    updated_at: graph.updated_at,
  }
}

pub fn list(root: &std::path::Path) -> Result<Vec<ScriptSummary>, String> {
  Ok(
    store::list(root)
      .map_err(store_error)?
      .iter()
      .map(summary)
      .collect(),
  )
}

pub fn get(root: &std::path::Path, id: &str) -> Result<ScriptGraph, String> {
  store::load(root, id).map_err(store_error)
}

#[derive(Debug, Clone, Serialize)]
pub struct Saved {
  pub script: ScriptGraph,
  /// A script is saved even when it does not validate, so work in progress
  /// is never lost; a run refuses it until it does.
  pub validation: Report,
}

/// Save `graph`; an empty id gets a new one. With `must_exist`, refuses to
/// create a script under an id that has none (an update of a deleted script).
pub fn save(
  root: &std::path::Path,
  mut graph: ScriptGraph,
  must_exist: bool,
) -> Result<Saved, String> {
  if graph.id.trim().is_empty() {
    graph.id = uuid::Uuid::new_v4().to_string();
  } else if must_exist {
    let existing = store::load(root, &graph.id).map_err(store_error)?;
    graph.created_at = existing.created_at;
  }
  if graph.name.trim().is_empty() {
    return Err(crate::backend_error("NAME_CANNOT_BE_EMPTY"));
  }
  store::save(root, &mut graph).map_err(store_error)?;
  log::info!(
    "Script saved script={} nodes={}",
    graph.id,
    graph.nodes.len()
  );
  let validation = validator::validate(&graph);
  Ok(Saved {
    script: graph,
    validation,
  })
}

pub fn delete(root: &std::path::Path, id: &str) -> Result<(), String> {
  store::delete(root, id).map_err(store_error)?;
  log::info!("Script deleted script={id}");
  Ok(())
}

pub fn validate(graph: &ScriptGraph) -> Report {
  validator::validate(graph)
}

#[derive(Debug, Clone, Default)]
pub struct DebugRun {
  pub vars: BTreeMap<String, String>,
  pub breakpoint_node_id: Option<String>,
  pub step_limit: Option<u32>,
}

/// Run a stored script once on a profile whose browser is open here, through
/// the MCP tool engine, and return its trace with every secret masked.
pub async fn debug_run(
  root: &std::path::Path,
  script_id: &str,
  profile_id: &str,
  run: DebugRun,
) -> Result<RunTrace, String> {
  let graph = get(root, script_id)?;
  let options = RunOptions {
    stop_before: run.breakpoint_node_id,
    step_limit: run.step_limit,
    ..RunOptions::default()
  };
  log::info!("Script debug run started script={script_id} profile={profile_id}");
  let trace = run_on_profile(
    root,
    &graph,
    profile_id,
    run.vars,
    BTreeMap::new(),
    options,
    &CancellationToken::new(),
  )
  .await?;
  log::info!(
    "Script debug run ended script={script_id} profile={profile_id} status={:?} steps={} elapsed_ms={}",
    trace.status,
    trace.steps.len(),
    trace.duration_ms
  );
  Ok(trace)
}

/// One run of `graph` on a profile open here, its trace redacted. Pictures
/// go to `<root>/runs/<script>/` and sub-flows load from `root`.
async fn run_on_profile(
  root: &std::path::Path,
  graph: &ScriptGraph,
  profile_id: &str,
  vars: BTreeMap<String, String>,
  row: BTreeMap<String, String>,
  mut options: RunOptions,
  cancel: &CancellationToken,
) -> Result<RunTrace, String> {
  let profile = crate::profile::ProfileManager::instance()
    .list_profiles()
    .map_err(|e| crate::wrap_backend_error(e, "Failed to list profiles"))?
    .into_iter()
    .find(|profile| profile.id.to_string() == profile_id)
    .ok_or_else(|| crate::backend_error("PROFILE_NOT_FOUND"))?;
  let redactor = Arc::new(RunRedactor::new());
  let template = ProfileTemplate::load(&profile, vars, redactor.clone())?.with_row(row);
  let mut driver = McpToolDriver::new(crate::mcp_server::McpServer::instance(), profile_id);
  options.artifact_dir = Some(root.join("runs").join(&graph.id));
  options.library = Some(root.to_path_buf());
  let mut trace = executor::run(graph, &mut driver, &template, &options, cancel).await;
  redactor.redact_trace(&mut trace);
  Ok(trace)
}

/// Batches on the profiles of this computer, through the MCP tool engine.
pub struct LocalHost {
  root: std::path::PathBuf,
}

impl LocalHost {
  async fn tool(&self, tool: &str, profile_id: &str) -> Result<serde_json::Value, String> {
    use super::mcp_driver::ToolCaller;
    crate::mcp_server::McpServer::instance()
      .call_tool(tool, serde_json::json!({ "profile_id": profile_id }))
      .await
      .map(|answer| super::mcp_driver::payload(&answer))
      .map_err(|failure| match failure.code {
        Some(code) => format!("{code}: {}", failure.message),
        None => failure.message,
      })
  }
}

#[async_trait::async_trait]
impl BatchHost for LocalHost {
  async fn is_running(&self, profile_id: &str) -> Result<bool, String> {
    let answer = self.tool("get_profile_status", profile_id).await?;
    Ok(
      answer
        .get("is_running_locally")
        .and_then(serde_json::Value::as_bool)
        == Some(true),
    )
  }

  async fn launch(&self, profile_id: &str) -> Result<(), String> {
    self.tool("run_profile", profile_id).await.map(drop)
  }

  async fn stop(&self, profile_id: &str) -> Result<(), String> {
    self.tool("kill_profile", profile_id).await.map(drop)
  }

  async fn run(
    &self,
    graph: &ScriptGraph,
    profile_id: &str,
    vars: BTreeMap<String, String>,
    row: BTreeMap<String, String>,
    cancel: &CancellationToken,
  ) -> Result<RunTrace, String> {
    run_on_profile(
      &self.root,
      graph,
      profile_id,
      vars,
      row,
      RunOptions::default(),
      cancel,
    )
    .await
  }
}

/// Start a batch of a stored script on this computer's profiles.
pub fn start_batch(root: &std::path::Path, request: BatchRequest) -> Result<BatchStatus, String> {
  let graph = get(root, &request.script_id)?;
  start_batch_of(root, graph, request)
}

/// Start a batch of `graph`, stored or not; sub-flows load from `root`.
pub fn start_batch_of(
  root: &std::path::Path,
  graph: ScriptGraph,
  request: BatchRequest,
) -> Result<BatchStatus, String> {
  if !validator::validate(&graph).valid {
    return Err(crate::backend_error("SCRIPT_NOT_VALID"));
  }
  let host = Arc::new(LocalHost {
    root: root.to_path_buf(),
  });
  batch::start(host, graph, request)
    .map_err(|reason| crate::backend_error_with_detail("SCRIPT_BATCH_INVALID", reason))
}

pub fn batch_status(batch_id: &str, include_traces: bool) -> Result<BatchStatus, String> {
  batch::status(batch_id, include_traces)
    .ok_or_else(|| crate::backend_error("SCRIPT_BATCH_NOT_FOUND"))
}

pub fn abort_batch(batch_id: &str) -> Result<BatchStatus, String> {
  if !batch::abort(batch_id) {
    return Err(crate::backend_error("SCRIPT_BATCH_NOT_FOUND"));
  }
  batch_status(batch_id, false)
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::model::{NodeKind, ScriptEdge, ScriptNode};

  fn sample() -> ScriptGraph {
    let mut graph = ScriptGraph::new("Login");
    graph.id = String::new();
    graph.nodes.push(ScriptNode::new(
      "go",
      NodeKind::Navigate {
        url: "https://example.com".into(),
        wait_until: Default::default(),
      },
    ));
    graph.edges.push(ScriptEdge::new("e1", "start", None, "go"));
    graph
  }

  #[test]
  fn save_list_get_delete_with_coded_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("scripts");
    let saved = save(&root, sample(), false).unwrap();
    assert!(
      uuid::Uuid::parse_str(&saved.script.id).is_ok(),
      "an empty id gets one"
    );
    assert!(saved.validation.valid, "{:?}", saved.validation);

    let listed = list(&root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].node_count, 2);
    assert_eq!(get(&root, &saved.script.id).unwrap().name, "Login");

    let mut broken = saved.script.clone();
    broken.nodes.retain(|node| node.id != "start");
    let resaved = save(&root, broken, true).unwrap();
    assert!(
      !resaved.validation.valid,
      "saved even when it does not validate"
    );
    assert_eq!(resaved.script.created_at, saved.script.created_at);

    delete(&root, &saved.script.id).unwrap();
    assert!(get(&root, &saved.script.id)
      .unwrap_err()
      .contains("SCRIPT_NOT_FOUND"));
    assert!(save(&root, saved.script.clone(), true)
      .unwrap_err()
      .contains("SCRIPT_NOT_FOUND"));
    assert!(get(&root, "../x")
      .unwrap_err()
      .contains("INVALID_SCRIPT_ID"));

    let mut nameless = sample();
    nameless.name = " ".into();
    assert!(save(&root, nameless, false)
      .unwrap_err()
      .contains("NAME_CANNOT_BE_EMPTY"));
    assert!(parse_graph(serde_json::json!({ "name": 1 }))
      .unwrap_err()
      .contains("SCRIPT_INVALID_JSON"));
  }
}
