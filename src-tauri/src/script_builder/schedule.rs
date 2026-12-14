//! Scheduled script runs: a script, the profiles it runs on and a five-field
//! cron in a time zone, kept in `<scripts root>/schedules.json`. While the app
//! is open a ticker starts each due schedule as a batch; the batch launches the
//! profiles that are closed. A fire that comes due while the app is closed is
//! skipped, not made up later.

use super::batch::BatchRequest;
use super::model::now_secs;
use super::service;
use crate::agent_tasks::cron;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const FILE: &str = "schedules.json";
/// How often the ticker looks for due schedules.
const TICK: Duration = Duration::from_secs(20);
/// A fire later than this, because the app was closed or asleep, is skipped.
const MISSED_AFTER_SECS: u64 = 5 * 60;

/// Reads and writes of the file, one at a time.
static LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduleDraft {
  pub script_id: String,
  pub profile_ids: Vec<String>,
  pub cron: String,
  /// An IANA zone, such as `Asia/Jakarta`; `UTC` when empty.
  #[serde(default)]
  pub timezone: String,
  #[serde(default = "yes")]
  pub enabled: bool,
  #[serde(default = "default_concurrency")]
  pub concurrency: u32,
  /// Stop the profiles a run launched once their run ends.
  #[serde(default)]
  pub stop_after: bool,
}

fn yes() -> bool {
  true
}

fn default_concurrency() -> u32 {
  2
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScriptSchedule {
  pub id: String,
  #[serde(flatten)]
  pub draft: ScheduleDraft,
  /// Unix seconds of the next fire; none while disabled.
  #[serde(default)]
  pub next_fire_at: Option<u64>,
  #[serde(default)]
  pub last_fired_at: Option<u64>,
  #[serde(default)]
  pub last_batch_id: Option<String>,
  /// The error code of the last fire that could not start.
  #[serde(default)]
  pub last_error: Option<String>,
  pub created_at: u64,
  pub updated_at: u64,
}

fn next_fire(draft: &ScheduleDraft, after: u64) -> Option<u64> {
  if !draft.enabled {
    return None;
  }
  let after = DateTime::<Utc>::from_timestamp(after as i64, 0)?;
  cron::next_fire(&draft.cron, zone(&draft.timezone), after).map(|at| at.timestamp() as u64)
}

fn zone(timezone: &str) -> &str {
  match timezone.trim() {
    "" => "UTC",
    zone => zone,
  }
}

fn check(draft: &ScheduleDraft) -> Result<(), String> {
  if draft.profile_ids.is_empty() {
    return Err(crate::backend_error_with_detail(
      "SCRIPT_BATCH_INVALID",
      "no profiles",
    ));
  }
  if !cron::is_valid(&draft.cron, zone(&draft.timezone)) {
    return Err(crate::backend_error("SCRIPT_SCHEDULE_INVALID"));
  }
  Ok(())
}

fn not_found() -> String {
  crate::backend_error("SCRIPT_SCHEDULE_NOT_FOUND")
}

/// Add (`id` none) or replace a schedule in `list`.
fn upsert(
  list: &mut Vec<ScriptSchedule>,
  id: Option<&str>,
  draft: ScheduleDraft,
  now: u64,
) -> Result<ScriptSchedule, String> {
  check(&draft)?;
  let index = match id {
    Some(id) => Some(
      list
        .iter()
        .position(|schedule| schedule.id == id)
        .ok_or_else(not_found)?,
    ),
    None => None,
  };
  let next_fire_at = next_fire(&draft, now);
  let schedule = match index {
    Some(index) => {
      let existing = &mut list[index];
      existing.draft = draft;
      existing.next_fire_at = next_fire_at;
      existing.updated_at = now;
      existing.clone()
    }
    None => {
      let schedule = ScriptSchedule {
        id: uuid::Uuid::new_v4().to_string(),
        draft,
        next_fire_at,
        last_fired_at: None,
        last_batch_id: None,
        last_error: None,
        created_at: now,
        updated_at: now,
      };
      list.push(schedule.clone());
      schedule
    }
  };
  Ok(schedule)
}

/// The schedules due at `now`. Each gets its next fire; a fire missed by more
/// than `MISSED_AFTER_SECS` is not returned.
fn claim_due(list: &mut [ScriptSchedule], now: u64) -> Vec<ScriptSchedule> {
  let mut due = Vec::new();
  for schedule in list.iter_mut() {
    let Some(at) = schedule.next_fire_at.filter(|_| schedule.draft.enabled) else {
      continue;
    };
    if at > now {
      continue;
    }
    schedule.next_fire_at = next_fire(&schedule.draft, now);
    if now - at > MISSED_AFTER_SECS {
      log::info!(
        "Script schedule fire missed schedule={} late_secs={}",
        schedule.id,
        now - at
      );
      continue;
    }
    schedule.last_fired_at = Some(now);
    due.push(schedule.clone());
  }
  due
}

fn file(root: &Path) -> PathBuf {
  root.join(FILE)
}

fn load(root: &Path) -> Result<Vec<ScriptSchedule>, String> {
  match std::fs::read_to_string(file(root)) {
    Ok(text) => serde_json::from_str(&text)
      .map_err(|e| crate::backend_error_with_detail("SCRIPT_UNREADABLE", e.to_string())),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
    Err(e) => Err(e.to_string()),
  }
}

fn store(root: &Path, list: &[ScriptSchedule]) -> Result<(), String> {
  std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
  let json = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
  let mut temporary = tempfile::NamedTempFile::new_in(root).map_err(|e| e.to_string())?;
  temporary.write_all(&json).map_err(|e| e.to_string())?;
  temporary.as_file().sync_all().map_err(|e| e.to_string())?;
  temporary
    .persist(file(root))
    .map_err(|e| e.error.to_string())?;
  Ok(())
}

/// Read the list, change it, and write it back when `change` says so.
fn with<T>(
  root: &Path,
  change: impl FnOnce(&mut Vec<ScriptSchedule>) -> Result<(T, bool), String>,
) -> Result<T, String> {
  let _guard = LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
  let mut list = load(root)?;
  let (out, changed) = change(&mut list)?;
  if changed {
    store(root, &list)?;
  }
  Ok(out)
}

pub fn list(root: &Path) -> Result<Vec<ScriptSchedule>, String> {
  with(root, |list| Ok((list.clone(), false)))
}

pub fn save(root: &Path, id: Option<&str>, draft: ScheduleDraft) -> Result<ScriptSchedule, String> {
  service::get(root, &draft.script_id)?;
  let id = id.filter(|id| !id.trim().is_empty());
  with(root, |list| {
    Ok((upsert(list, id, draft, now_secs())?, true))
  })
}

pub fn delete(root: &Path, id: &str) -> Result<(), String> {
  with(root, |list| {
    let before = list.len();
    list.retain(|schedule| schedule.id != id);
    if list.len() == before {
      return Err(not_found());
    }
    Ok(((), true))
  })
}

/// Start the due schedules of `root` as batches and record how each went.
pub fn fire_due(root: &Path) {
  let due = match with(root, |list| {
    let due = claim_due(list, now_secs());
    let changed = !due.is_empty();
    Ok((due, changed))
  }) {
    Ok(due) => due,
    Err(e) => {
      log::warn!("Script schedules not read err=\"{e}\"");
      return;
    }
  };
  for schedule in due {
    let request = BatchRequest {
      script_id: schedule.draft.script_id.clone(),
      profile_ids: schedule.draft.profile_ids.clone(),
      vars: Default::default(),
      dataset: None,
      concurrency: schedule.draft.concurrency.clamp(1, 10),
      stagger_min_ms: 1_000,
      stagger_max_ms: 3_000,
      launch: true,
      stop_after: schedule.draft.stop_after,
    };
    let started = service::start_batch(root, request);
    match &started {
      Ok(batch) => log::info!(
        "Script schedule fired schedule={} script={} batch={} profiles={}",
        schedule.id,
        schedule.draft.script_id,
        batch.batch_id,
        schedule.draft.profile_ids.len()
      ),
      Err(e) => log::error!(
        "Script schedule fire failed schedule={} script={} err={e}",
        schedule.id,
        schedule.draft.script_id
      ),
    }
    let _ = with(root, |list| {
      let Some(stored) = list.iter_mut().find(|s| s.id == schedule.id) else {
        return Ok(((), false));
      };
      match &started {
        Ok(batch) => {
          stored.last_batch_id = Some(batch.batch_id.clone());
          stored.last_error = None;
        }
        Err(e) => {
          stored.last_error = Some(error_code(e));
        }
      }
      Ok(((), true))
    });
  }
}

/// The `code` of a backend error, or the text itself.
fn error_code(error: &str) -> String {
  serde_json::from_str::<serde_json::Value>(error)
    .ok()
    .and_then(|value| value.get("code")?.as_str().map(str::to_string))
    .unwrap_or_else(|| error.to_string())
}

/// Called once at startup.
pub fn start() {
  tauri::async_runtime::spawn(async {
    loop {
      tokio::time::sleep(TICK).await;
      let root = super::store::default_root();
      if let Err(e) = tokio::task::spawn_blocking(move || fire_due(&root)).await {
        log::error!("Script schedule tick failed err=\"{e}\"");
      }
    }
  });
}

#[cfg(test)]
mod tests {
  use super::*;

  fn draft(cron: &str) -> ScheduleDraft {
    ScheduleDraft {
      script_id: "s1".into(),
      profile_ids: vec!["p1".into()],
      cron: cron.into(),
      timezone: "Asia/Jakarta".into(),
      enabled: true,
      concurrency: 2,
      stop_after: true,
    }
  }

  /// 2026-12-14 00:00:00 UTC, 07:00 in Jakarta.
  const MIDNIGHT_UTC: u64 = 1_797_206_400;

  #[test]
  fn a_saved_schedule_gets_its_next_fire_in_its_zone() {
    let mut list = Vec::new();
    let saved = upsert(&mut list, None, draft("30 8 * * *"), MIDNIGHT_UTC).unwrap();
    // 08:30 in Jakarta is 01:30 UTC.
    assert_eq!(saved.next_fire_at, Some(MIDNIGHT_UTC + 90 * 60));
    assert_eq!(list.len(), 1);

    let mut off = draft("30 8 * * *");
    off.enabled = false;
    let edited = upsert(&mut list, Some(&saved.id), off, MIDNIGHT_UTC).unwrap();
    assert_eq!(edited.next_fire_at, None);
    assert_eq!(list.len(), 1);
  }

  #[test]
  fn a_broken_schedule_is_refused() {
    let mut list = Vec::new();
    assert!(upsert(&mut list, None, draft("61 * * * *"), MIDNIGHT_UTC)
      .unwrap_err()
      .contains("SCRIPT_SCHEDULE_INVALID"));
    let mut nobody = draft("* * * * *");
    nobody.profile_ids.clear();
    assert!(upsert(&mut list, None, nobody, MIDNIGHT_UTC)
      .unwrap_err()
      .contains("SCRIPT_BATCH_INVALID"));
    assert!(
      upsert(&mut list, Some("nope"), draft("* * * * *"), MIDNIGHT_UTC)
        .unwrap_err()
        .contains("SCRIPT_SCHEDULE_NOT_FOUND")
    );
    let mut bad_zone = draft("* * * * *");
    bad_zone.timezone = "Mars/Olympus".into();
    assert!(upsert(&mut list, None, bad_zone, MIDNIGHT_UTC).is_err());
  }

  #[test]
  fn a_due_fire_is_claimed_once_and_a_late_one_is_skipped() {
    let mut list = Vec::new();
    let saved = upsert(&mut list, None, draft("0 * * * *"), MIDNIGHT_UTC).unwrap();
    let at = saved.next_fire_at.unwrap();
    assert!(claim_due(&mut list, at - 1).is_empty());
    let due = claim_due(&mut list, at + 10);
    assert_eq!(due.len(), 1);
    assert_eq!(list[0].next_fire_at, Some(at + 3600));
    assert!(claim_due(&mut list, at + 20).is_empty(), "claimed once");

    let late = list[0].next_fire_at.unwrap() + MISSED_AFTER_SECS + 1;
    assert!(claim_due(&mut list, late).is_empty());
    assert!(list[0].next_fire_at.unwrap() > late, "moved past the miss");
  }

  #[test]
  fn schedules_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut list = Vec::new();
    upsert(&mut list, None, draft("0 9 * * 1-5"), MIDNIGHT_UTC).unwrap();
    store(root, &list).unwrap();
    assert_eq!(load(root).unwrap(), list);
    assert!(load(&root.join("missing")).unwrap().is_empty());
  }

  #[test]
  fn an_error_keeps_only_its_code() {
    assert_eq!(
      error_code(r#"{"code":"SCRIPT_NOT_VALID"}"#),
      "SCRIPT_NOT_VALID"
    );
    assert_eq!(error_code("disk full"), "disk full");
  }
}
