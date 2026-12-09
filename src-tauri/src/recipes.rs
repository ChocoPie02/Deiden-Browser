//! Recipes: named step lists an agent or a recording made, kept on this
//! computer (`<data_dir>/recipes/<id>.json`) and replayed here as a script
//! (`script_builder::recipe_import`), one profile at a time through the batch
//! runner. Nothing here talks to the cloud (B8); a recipe becomes a full
//! script with `convert_agent_recipe_to_script`.

use crate::script_builder::batch::BatchRequest;
use crate::script_builder::{recipe_import, service, store};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type RecipeStep = serde_json::Value;

const RECIPE_STEP_TYPES: [&str; 10] = [
  "navigate",
  "click",
  "hold",
  "type",
  "waitFor",
  "extract",
  "pressKey",
  "scroll",
  "screenshot",
  "sleep",
];

const RECIPE_TARGETED_TYPES: [&str; 5] = ["click", "hold", "type", "waitFor", "extract"];

const MAX_RECIPE_STEPS: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRecipe {
  pub id: String,
  #[serde(default)]
  pub name: String,
  #[serde(default)]
  pub steps: Vec<RecipeStep>,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub updated_at: Option<String>,
}

fn default_root() -> PathBuf {
  crate::app_dirs::data_subdir().join("recipes")
}

fn now() -> String {
  chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Only a UUID names a file, so an id can never point outside the folder.
fn file_for(root: &Path, id: &str) -> Result<PathBuf, String> {
  let id =
    uuid::Uuid::parse_str(id.trim()).map_err(|_| crate::backend_error("AGENT_RECIPE_NOT_FOUND"))?;
  Ok(root.join(format!("{id}.json")))
}

fn io_error(e: impl std::fmt::Display) -> String {
  crate::backend_error_with_detail("INTERNAL_ERROR", e)
}

pub fn list_recipes(root: &Path) -> Result<Vec<AgentRecipe>, String> {
  let entries = match std::fs::read_dir(root) {
    Ok(entries) => entries,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
    Err(e) => return Err(io_error(e)),
  };
  let mut recipes = Vec::new();
  for entry in entries.flatten() {
    let path = entry.path();
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
      continue;
    }
    match std::fs::read_to_string(&path)
      .map_err(|e| e.to_string())
      .and_then(|text| serde_json::from_str::<AgentRecipe>(&text).map_err(|e| e.to_string()))
    {
      Ok(recipe) => recipes.push(recipe),
      Err(e) => log::warn!(
        "Recipe file skipped file={:?} err=\"{e}\"",
        path.file_name().unwrap_or_default()
      ),
    }
  }
  recipes.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.name.cmp(&b.name)));
  Ok(recipes)
}

pub fn get_recipe(root: &Path, id: &str) -> Result<AgentRecipe, String> {
  let text = std::fs::read_to_string(file_for(root, id)?).map_err(|e| {
    if e.kind() == std::io::ErrorKind::NotFound {
      crate::backend_error("AGENT_RECIPE_NOT_FOUND")
    } else {
      io_error(e)
    }
  })?;
  serde_json::from_str(&text).map_err(io_error)
}

fn write(root: &Path, recipe: &AgentRecipe) -> Result<(), String> {
  use std::io::Write as _;
  let file = file_for(root, &recipe.id)?;
  std::fs::create_dir_all(root).map_err(io_error)?;
  let json = serde_json::to_vec_pretty(recipe).map_err(io_error)?;
  let mut temporary = tempfile::NamedTempFile::new_in(root).map_err(io_error)?;
  temporary.write_all(&json).map_err(io_error)?;
  temporary.as_file().sync_all().map_err(io_error)?;
  temporary.persist(&file).map_err(|e| io_error(e.error))?;
  Ok(())
}

pub fn create_recipe(root: &Path, name: &str, steps: &[RecipeStep]) -> Result<AgentRecipe, String> {
  let (name, steps) = validate_recipe(name, steps)?;
  let at = now();
  let recipe = AgentRecipe {
    id: uuid::Uuid::new_v4().to_string(),
    name,
    steps,
    created_at: Some(at.clone()),
    updated_at: Some(at),
  };
  write(root, &recipe)?;
  Ok(recipe)
}

pub fn update_recipe(
  root: &Path,
  id: &str,
  name: &str,
  steps: &[RecipeStep],
) -> Result<AgentRecipe, String> {
  let (name, steps) = validate_recipe(name, steps)?;
  let mut recipe = get_recipe(root, id)?;
  recipe.name = name;
  recipe.steps = steps;
  recipe.updated_at = Some(now());
  write(root, &recipe)?;
  Ok(recipe)
}

pub fn delete_recipe(root: &Path, id: &str) -> Result<bool, String> {
  match std::fs::remove_file(file_for(root, id)?) {
    Ok(()) => Ok(true),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
    Err(e) => Err(io_error(e)),
  }
}

/// The recipe as a script, not saved.
fn as_script(recipe: &AgentRecipe) -> Result<crate::script_builder::model::ScriptGraph, String> {
  recipe_import::steps_to_script(&recipe.name, &recipe.steps)
    .map_err(|_| crate::backend_error("AGENT_RECIPE_INVALID"))
}

/// Replay a recipe on one profile of this computer, launching it when it is
/// not running. Only `desktop` runs: the remote fleet is a cloud service.
pub fn run_recipe_now(
  root: &Path,
  scripts: &Path,
  recipe_id: &str,
  profile_id: &str,
  target: &str,
) -> Result<serde_json::Value, String> {
  if target != "desktop" {
    return Err(crate::backend_error("AGENT_TARGET_INVALID"));
  }
  if profile_id.trim().is_empty() {
    return Err(crate::backend_error("PROFILE_NOT_FOUND"));
  }
  let recipe = get_recipe(root, recipe_id)?;
  let mut graph = as_script(&recipe)?;
  graph.id = recipe.id.clone();
  let request = BatchRequest {
    script_id: recipe.id.clone(),
    profile_ids: vec![profile_id.trim().to_string()],
    vars: Default::default(),
    dataset: None,
    concurrency: 1,
    stagger_min_ms: 0,
    stagger_max_ms: 0,
    launch: true,
    stop_after: false,
  };
  let status = service::start_batch_of(scripts, graph, request)?;
  log::info!(
    "Recipe run started recipe={} batch={} target=desktop",
    recipe.id,
    status.batch_id
  );
  serde_json::to_value(status).map_err(io_error)
}

fn validate_recipe(name: &str, steps: &[RecipeStep]) -> Result<(String, Vec<RecipeStep>), String> {
  let name = name.trim().to_string();
  if name.is_empty() {
    return Err(crate::backend_error("NAME_CANNOT_BE_EMPTY"));
  }
  if steps.is_empty() || steps.len() > MAX_RECIPE_STEPS {
    return Err(crate::backend_error("AGENT_RECIPE_INVALID"));
  }
  for step in steps {
    let Some(object) = step.as_object() else {
      return Err(crate::backend_error("AGENT_RECIPE_INVALID"));
    };
    let Some(kind) = object.get("type").and_then(serde_json::Value::as_str) else {
      return Err(crate::backend_error("AGENT_RECIPE_INVALID"));
    };
    if !RECIPE_STEP_TYPES.contains(&kind) {
      return Err(crate::backend_error("AGENT_RECIPE_INVALID"));
    }
    if RECIPE_TARGETED_TYPES.contains(&kind) {
      let has_selector = object
        .get("selector")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|selector| !selector.trim().is_empty());
      let has_locator = object
        .get("locator")
        .is_some_and(|locator| locator.as_object().is_some_and(|fields| !fields.is_empty()));
      if has_selector == has_locator {
        return Err(crate::backend_error("AGENT_RECIPE_INVALID"));
      }
    }
  }
  Ok((name, steps.to_vec()))
}

#[tauri::command]
pub async fn get_agent_recipes() -> Result<Vec<AgentRecipe>, String> {
  list_recipes(&default_root())
}

#[tauri::command]
pub async fn create_agent_recipe(
  name: String,
  steps: Vec<RecipeStep>,
) -> Result<AgentRecipe, String> {
  create_recipe(&default_root(), &name, &steps)
}

#[tauri::command]
pub async fn update_agent_recipe(
  id: String,
  name: String,
  steps: Vec<RecipeStep>,
) -> Result<AgentRecipe, String> {
  update_recipe(&default_root(), &id, &name, &steps)
}

#[tauri::command]
pub async fn delete_agent_recipe(id: String) -> Result<bool, String> {
  delete_recipe(&default_root(), &id)
}

/// Run a saved recipe on one profile of this computer. `platform` and `name`
/// are kept for callers written for the cloud fleet, which is not offered.
#[tauri::command]
pub async fn run_agent_recipe_now(
  recipe_id: String,
  profile_id: String,
  target: String,
  platform: Option<String>,
  name: String,
) -> Result<serde_json::Value, String> {
  let _ = (platform, name);
  run_recipe_now(
    &default_root(),
    &store::default_root(),
    &recipe_id,
    &profile_id,
    &target,
  )
}

/// Save a recipe as a new local script, for the script editor.
#[tauri::command]
pub async fn convert_agent_recipe_to_script(recipe_id: String) -> Result<service::Saved, String> {
  let recipe = get_recipe(&default_root(), &recipe_id)?;
  service::save(&store::default_root(), as_script(&recipe)?, false)
}

#[cfg(test)]
mod tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn recipes_are_kept_on_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("recipes");
    assert!(list_recipes(&root).unwrap().is_empty());
    let navigate = json!({ "type": "navigate", "url": "https://example.com" });
    let created = create_recipe(&root, " Nightly ", std::slice::from_ref(&navigate)).unwrap();
    assert_eq!(created.name, "Nightly");
    assert!(uuid::Uuid::parse_str(&created.id).is_ok());
    let click = json!({ "type": "click", "selector": "#buy" });
    let updated = update_recipe(&root, &created.id, "Nightly", &[navigate, click]).unwrap();
    assert_eq!(updated.steps.len(), 2);
    assert_eq!(updated.created_at, created.created_at);
    assert_eq!(list_recipes(&root).unwrap(), vec![updated.clone()]);
    assert_eq!(get_recipe(&root, &created.id).unwrap(), updated);
    assert!(as_script(&updated).is_ok());
    assert!(delete_recipe(&root, &created.id).unwrap());
    assert!(!delete_recipe(&root, &created.id).unwrap());
    assert!(get_recipe(&root, &created.id)
      .unwrap_err()
      .contains("AGENT_RECIPE_NOT_FOUND"));
    assert!(get_recipe(&root, "../../etc/passwd")
      .unwrap_err()
      .contains("AGENT_RECIPE_NOT_FOUND"));
  }

  #[test]
  fn a_run_is_on_this_desktop_only() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("recipes");
    let scripts = dir.path().join("scripts");
    assert!(run_recipe_now(&root, &scripts, "r", "p", "fleet")
      .unwrap_err()
      .contains("AGENT_TARGET_INVALID"));
    assert!(run_recipe_now(&root, &scripts, "r", " ", "desktop")
      .unwrap_err()
      .contains("PROFILE_NOT_FOUND"));
    assert!(run_recipe_now(
      &root,
      &scripts,
      uuid::Uuid::new_v4().to_string().as_str(),
      "p",
      "desktop"
    )
    .unwrap_err()
    .contains("AGENT_RECIPE_NOT_FOUND"));
  }

  #[test]
  fn a_recipe_needs_a_name_and_steps_the_api_will_accept() {
    let navigate = serde_json::json!({"type": "navigate", "url": "https://example.com"});
    assert!(validate_recipe("  ", std::slice::from_ref(&navigate))
      .unwrap_err()
      .contains("NAME_CANNOT_BE_EMPTY"));
    assert!(validate_recipe("nightly", &[])
      .unwrap_err()
      .contains("AGENT_RECIPE_INVALID"));

    for rejected in [
      serde_json::json!("open the shop"),
      serde_json::json!({"url": "https://example.com"}),
      serde_json::json!({"type": "teleport", "url": "https://example.com"}),
      serde_json::json!({"type": "click"}),
      serde_json::json!({"type": "click", "selector": "#buy", "locator": {"role": "button"}}),
      serde_json::json!({"type": "hold", "durationMs": 5000}),
    ] {
      assert!(
        validate_recipe("nightly", std::slice::from_ref(&rejected))
          .unwrap_err()
          .contains("AGENT_RECIPE_INVALID"),
        "{rejected} must be refused"
      );
    }

    let click = serde_json::json!({"type": "click", "locator": {"role": "button", "name": "Buy"}});
    let hold = serde_json::json!({"type": "hold", "durationMs": 8000, "selector": "#px-captcha"});
    let (name, steps) = validate_recipe(
      "  nightly  ",
      &[navigate.clone(), click.clone(), hold.clone()],
    )
    .unwrap();
    assert_eq!(name, "nightly");
    assert_eq!(steps, vec![navigate, click, hold]);
  }
}
