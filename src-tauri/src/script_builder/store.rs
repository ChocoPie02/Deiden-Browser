//! Scripts on disk: one JSON file per script, `<root>/<id>.json`.
//!
//! The root is `<data_dir>/scripts` in the app. Every function takes the root
//! explicitly so tests run against a temporary folder.

use super::model::{now_secs, ScriptGraph, SCHEMA_VERSION};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Where the app keeps its scripts.
pub fn default_root() -> PathBuf {
  crate::app_dirs::data_subdir().join("scripts")
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum StoreError {
  #[error("SCRIPT_NOT_FOUND")]
  NotFound,
  #[error("INVALID_SCRIPT_ID")]
  InvalidId,
  #[error("script was written by a newer version (schema {0})")]
  NewerSchema(u32),
  #[error("script file is unreadable: {0}")]
  Corrupt(String),
  #[error("{0}")]
  Io(String),
}

impl From<std::io::Error> for StoreError {
  fn from(error: std::io::Error) -> Self {
    StoreError::Io(error.to_string())
  }
}

/// Only a UUID names a file, so a crafted id can never point outside the
/// folder.
fn file_for(root: &Path, id: &str) -> Result<PathBuf, StoreError> {
  let id = uuid::Uuid::parse_str(id).map_err(|_| StoreError::InvalidId)?;
  Ok(root.join(format!("{id}.json")))
}

pub fn load(root: &Path, id: &str) -> Result<ScriptGraph, StoreError> {
  let file = file_for(root, id)?;
  let text = match std::fs::read_to_string(&file) {
    Ok(text) => text,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(StoreError::NotFound),
    Err(e) => return Err(e.into()),
  };
  parse(&text)
}

fn parse(text: &str) -> Result<ScriptGraph, StoreError> {
  let graph: ScriptGraph =
    serde_json::from_str(text).map_err(|e| StoreError::Corrupt(e.to_string()))?;
  if graph.schema_version > SCHEMA_VERSION {
    return Err(StoreError::NewerSchema(graph.schema_version));
  }
  Ok(graph)
}

/// Every readable script, newest edit first. A file that does not parse is
/// skipped with a warning rather than hiding the rest.
pub fn list(root: &Path) -> Result<Vec<ScriptGraph>, StoreError> {
  let entries = match std::fs::read_dir(root) {
    Ok(entries) => entries,
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
    Err(e) => return Err(e.into()),
  };
  let mut scripts = Vec::new();
  for entry in entries.flatten() {
    let path = entry.path();
    if path.extension().and_then(|e| e.to_str()) != Some("json") {
      continue;
    }
    let parsed = std::fs::read_to_string(&path)
      .map_err(StoreError::from)
      .and_then(|text| parse(&text));
    match parsed {
      Ok(graph) => scripts.push(graph),
      Err(error) => log::warn!(
        "Script skipped file={} err=\"{error}\"",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("?")
      ),
    }
  }
  scripts.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.name.cmp(&b.name)));
  Ok(scripts)
}

/// Write `graph`, stamping `updated_at` (and `created_at` on first save). The
/// file is replaced atomically: a crash mid-write leaves the old version.
pub fn save(root: &Path, graph: &mut ScriptGraph) -> Result<(), StoreError> {
  let file = file_for(root, &graph.id)?;
  std::fs::create_dir_all(root)?;
  let now = now_secs();
  if graph.created_at == 0 {
    graph.created_at = now;
  }
  graph.updated_at = now;
  graph.schema_version = SCHEMA_VERSION;
  let json = serde_json::to_vec_pretty(graph).map_err(|e| StoreError::Io(e.to_string()))?;
  let mut temporary = tempfile::NamedTempFile::new_in(root)?;
  temporary.write_all(&json)?;
  temporary.as_file().sync_all()?;
  temporary
    .persist(&file)
    .map_err(|e| StoreError::Io(e.error.to_string()))?;
  Ok(())
}

pub fn delete(root: &Path, id: &str) -> Result<(), StoreError> {
  match std::fs::remove_file(file_for(root, id)?) {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(StoreError::NotFound),
    Err(e) => Err(e.into()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::script_builder::model::ScriptGraph;

  #[test]
  fn save_load_list_delete() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("scripts");
    assert!(list(&root).unwrap().is_empty(), "a missing folder is empty");

    let mut first = ScriptGraph::new("first");
    first.created_at = 0;
    save(&root, &mut first).unwrap();
    assert!(first.created_at > 0 && first.updated_at >= first.created_at);
    assert_eq!(load(&root, &first.id).unwrap(), first);

    let mut second = ScriptGraph::new("second");
    save(&root, &mut second).unwrap();
    let names: Vec<_> = list(&root).unwrap().into_iter().map(|s| s.name).collect();
    assert_eq!(names.len(), 2);

    delete(&root, &first.id).unwrap();
    assert_eq!(load(&root, &first.id), Err(StoreError::NotFound));
    assert_eq!(delete(&root, &first.id), Err(StoreError::NotFound));
    assert_eq!(list(&root).unwrap().len(), 1);
  }

  #[test]
  fn an_id_that_is_not_a_uuid_never_names_a_file() {
    let dir = tempfile::tempdir().unwrap();
    for id in ["../escape", "a/b", "", "not-a-uuid"] {
      assert_eq!(load(dir.path(), id), Err(StoreError::InvalidId), "{id}");
      assert_eq!(delete(dir.path(), id), Err(StoreError::InvalidId), "{id}");
    }
    let mut graph = ScriptGraph::new("x");
    graph.id = "../../etc/passwd".to_string();
    assert_eq!(save(dir.path(), &mut graph), Err(StoreError::InvalidId));
  }

  #[test]
  fn a_corrupt_file_is_skipped_by_list_and_reported_by_load() {
    let dir = tempfile::tempdir().unwrap();
    let mut good = ScriptGraph::new("good");
    save(dir.path(), &mut good).unwrap();
    let bad_id = uuid::Uuid::new_v4().to_string();
    std::fs::write(dir.path().join(format!("{bad_id}.json")), "{ nope").unwrap();

    assert_eq!(list(dir.path()).unwrap().len(), 1);
    assert!(matches!(
      load(dir.path(), &bad_id),
      Err(StoreError::Corrupt(_))
    ));
  }

  #[test]
  fn a_script_from_a_newer_schema_is_not_silently_downgraded() {
    let dir = tempfile::tempdir().unwrap();
    let mut graph = ScriptGraph::new("future");
    save(dir.path(), &mut graph).unwrap();
    let file = dir.path().join(format!("{}.json", graph.id));
    let text = std::fs::read_to_string(&file).unwrap().replace(
      &format!("\"schema_version\": {SCHEMA_VERSION}"),
      "\"schema_version\": 99",
    );
    std::fs::write(&file, text).unwrap();
    assert_eq!(
      load(dir.path(), &graph.id),
      Err(StoreError::NewerSchema(99))
    );
  }
}
