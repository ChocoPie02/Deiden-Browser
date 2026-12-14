//! Tauri commands for local scripts. Same behavior as the MCP `scripts`
//! toolset; both go through `service`.

use super::batch::{BatchRequest, BatchStatus};
use super::executor::RunTrace;
use super::model::ScriptGraph;
use super::service::{self, DebugRun, Saved, ScriptSummary};
use super::store::default_root;
use super::validator::Report;
use std::collections::BTreeMap;

#[tauri::command]
pub fn list_scripts() -> Result<Vec<ScriptSummary>, String> {
  service::list(&default_root())
}

#[tauri::command]
pub fn get_script(script_id: String) -> Result<ScriptGraph, String> {
  service::get(&default_root(), &script_id)
}

/// Create (empty id) or replace a script.
#[tauri::command]
pub fn save_script(script: serde_json::Value) -> Result<Saved, String> {
  let graph = service::parse_graph(script)?;
  let must_exist = !graph.id.trim().is_empty();
  service::save(&default_root(), graph, must_exist)
}

#[tauri::command]
pub fn delete_script(script_id: String) -> Result<(), String> {
  service::delete(&default_root(), &script_id)
}

#[tauri::command]
pub fn validate_script(script: serde_json::Value) -> Result<Report, String> {
  Ok(service::validate(&service::parse_graph(script)?))
}

#[tauri::command]
pub async fn debug_run_script(
  script_id: String,
  profile_id: String,
  vars: Option<BTreeMap<String, String>>,
  breakpoint_node_id: Option<String>,
  step_limit: Option<u32>,
) -> Result<RunTrace, String> {
  service::debug_run(
    &default_root(),
    &script_id,
    &profile_id,
    DebugRun {
      vars: vars.unwrap_or_default(),
      breakpoint_node_id,
      step_limit,
    },
  )
  .await
}

/// Run a saved script on many profiles in the background.
#[tauri::command]
pub fn run_script_batch(request: BatchRequest) -> Result<BatchStatus, String> {
  service::start_batch(&default_root(), request)
}

#[tauri::command]
pub fn get_script_batch_status(
  batch_id: String,
  include_traces: Option<bool>,
) -> Result<BatchStatus, String> {
  service::batch_status(&batch_id, include_traces.unwrap_or(false))
}

#[tauri::command]
pub fn list_script_batches() -> Vec<BatchStatus> {
  super::batch::list()
}

#[tauri::command]
pub fn abort_script_batch(batch_id: String) -> Result<BatchStatus, String> {
  service::abort_batch(&batch_id)
}

/// Save the steps of a recording (or a recipe) as a new script. A password
/// the recording saw is typed as `{{secrets.password}}`, declared as an input.
#[tauri::command]
pub fn save_recording_as_script(
  name: String,
  steps: Vec<serde_json::Value>,
) -> Result<Saved, String> {
  if name.trim().is_empty() {
    return Err(crate::backend_error("NAME_CANNOT_BE_EMPTY"));
  }
  if steps.is_empty() {
    return Err(crate::backend_error_with_detail(
      "SCRIPT_INVALID_JSON",
      "the recording has no steps",
    ));
  }
  let graph = super::recipe_import::steps_to_script(&name, &steps)
    .map_err(|detail| crate::backend_error_with_detail("SCRIPT_INVALID_JSON", detail))?;
  service::save(&default_root(), graph, false)
}

#[tauri::command]
pub fn list_script_schedules() -> Result<Vec<super::schedule::ScriptSchedule>, String> {
  super::schedule::list(&default_root())
}

/// Create (no id) or replace a schedule that runs a script on profiles.
#[tauri::command]
pub fn save_script_schedule(
  schedule_id: Option<String>,
  draft: super::schedule::ScheduleDraft,
) -> Result<super::schedule::ScriptSchedule, String> {
  super::schedule::save(&default_root(), schedule_id.as_deref(), draft)
}

#[tauri::command]
pub fn delete_script_schedule(schedule_id: String) -> Result<(), String> {
  super::schedule::delete(&default_root(), &schedule_id)
}
