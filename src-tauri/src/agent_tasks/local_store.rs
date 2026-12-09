//! The cloud's agent storage kept on this device, for the local engine:
//! routines, their runs and schedules, playbooks, and what runs used. One
//! JSON file in the app's data folder. It is used while a local model is
//! configured (`active`), in place of the Deiden cloud routes.

use super::cloud::{Credits, Fire, Routine, RoutineDraft, RoutineRun, StartedBatch, StartedRun};
use super::output::{Table, TableRow};
use super::playbooks::{Playbook, PlaybookDraft};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The most runs kept; the oldest finished ones go first.
const MAX_RUNS: usize = 2_000;
/// A fire this late (the app was closed) is recorded as missed, not run.
const MISSED_AFTER_SECS: i64 = 60 * 60;
const FINAL: [&str; 6] = [
  "done",
  "failed",
  "stopped",
  "no_credits",
  "budget",
  "missed",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct StoredRun {
  routine_id: String,
  run: RoutineRun,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct State {
  #[serde(default)]
  routines: Vec<Routine>,
  #[serde(default)]
  runs: Vec<StoredRun>,
  #[serde(default)]
  playbooks: Vec<Playbook>,
}

/// Whether agent storage stays on this device.
pub fn active() -> bool {
  super::local_engine::wanted()
}

fn path() -> PathBuf {
  crate::app_dirs::data_subdir().join("agent_local.json")
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn load(path: &Path) -> State {
  let mut state: State = std::fs::read(path)
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    .unwrap_or_default();
  // A run left open when the app last stopped will never report.
  let now = Utc::now().to_rfc3339();
  for stored in &mut state.runs {
    if !FINAL.contains(&stored.run.status.as_str()) {
      stored.run.status = "stopped".to_string();
      stored.run.finished_at = Some(now.clone());
    }
  }
  state
}

fn save(path: &Path, state: &State) -> std::io::Result<()> {
  let parent = path
    .parent()
    .ok_or_else(|| std::io::Error::other("agent store path has no parent"))?;
  std::fs::create_dir_all(parent)?;
  let mut temporary = tempfile::Builder::new()
    .prefix(".agent-local-")
    .tempfile_in(parent)?;
  crate::app_dirs::restrict_to_owner(temporary.path());
  temporary.write_all(&serde_json::to_vec(state).map_err(std::io::Error::other)?)?;
  temporary.as_file().sync_all()?;
  temporary.persist(path).map_err(|e| e.error)?;
  Ok(())
}

/// Read the store, change it, and write it back when `change` says so.
fn with<T>(change: impl FnOnce(&mut State) -> (T, bool)) -> T {
  let path = path();
  let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
  let state = guard.get_or_insert_with(|| load(&path));
  let (out, changed) = change(state);
  if changed {
    if let Err(e) = save(&path, state) {
      log::error!("Agent local store not saved err=\"{e}\"");
    }
  }
  out
}

fn read<T>(look: impl FnOnce(&State) -> T) -> T {
  with(|state| (look(state), false))
}

fn not_found() -> String {
  crate::backend_error("AGENT_ROUTINE_NOT_FOUND")
}

fn next_run_at(routine: &Routine, after: DateTime<Utc>) -> Option<String> {
  let schedule = routine.schedule.as_ref().filter(|_| routine.enabled)?;
  super::cron::next_fire(&schedule.cron, &schedule.timezone, after).map(|at| at.to_rfc3339())
}

impl State {
  fn credits(&self) -> Credits {
    let used: u64 = self.runs.iter().filter_map(|s| s.run.credits_used).sum();
    Credits {
      used: used as i64,
      plan: Some("local".to_string()),
      unlimited: true,
      ..Credits::default()
    }
  }

  fn routine(&self, id: &str) -> Result<Routine, String> {
    self
      .routines
      .iter()
      .find(|routine| routine.id == id)
      .cloned()
      .ok_or_else(not_found)
  }

  fn save_routine(
    &mut self,
    id: Option<String>,
    draft: RoutineDraft,
    now: DateTime<Utc>,
  ) -> Result<Routine, String> {
    if let Some(schedule) = &draft.schedule {
      if !super::cron::is_valid(&schedule.cron, &schedule.timezone) {
        return Err(crate::backend_error("AGENT_SCHEDULE_INVALID"));
      }
    }
    let existing = match id.as_deref() {
      Some(id) => Some(
        self
          .routines
          .iter()
          .position(|routine| routine.id == id)
          .ok_or_else(not_found)?,
      ),
      None => None,
    };
    let stamp = now.to_rfc3339();
    let mut routine = Routine {
      id: id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
      name: draft.name,
      prompt: draft.prompt,
      start_url: draft.start_url,
      profile_ids: draft.profile_ids,
      schedule: draft.schedule,
      max_credits_per_run: draft.max_credits_per_run,
      concurrency: draft.concurrency,
      enabled: draft.enabled,
      effort: draft.effort,
      pace: draft.pace,
      caps: draft.caps,
      output: draft.output,
      playbook_ids: draft.playbook_ids,
      hook: None,
      next_run_at: None,
      created_at: existing
        .and_then(|index| self.routines[index].created_at.clone())
        .or_else(|| Some(stamp.clone())),
      updated_at: Some(stamp),
    };
    routine.next_run_at = next_run_at(&routine, now);
    match existing {
      Some(index) => self.routines[index] = routine.clone(),
      None => self.routines.push(routine.clone()),
    }
    Ok(routine)
  }

  fn delete_routine(&mut self, id: &str) -> Result<(), String> {
    let before = self.routines.len();
    self.routines.retain(|routine| routine.id != id);
    if self.routines.len() == before {
      return Err(not_found());
    }
    self.runs.retain(|stored| stored.routine_id != id);
    Ok(())
  }

  fn runs(&self, routine_id: &str) -> Vec<RoutineRun> {
    self
      .runs
      .iter()
      .rev()
      .filter(|stored| stored.routine_id == routine_id)
      .map(|stored| stored.run.clone())
      .collect()
  }

  fn start_runs(
    &mut self,
    routine_id: &str,
    profile_ids: &[String],
    batch_id: Option<&str>,
    now: DateTime<Utc>,
  ) -> StartedBatch {
    // A claimed fire made its runs; the desktop asks for their ids.
    if let Some(batch_id) = batch_id {
      let made: Vec<StartedRun> = self
        .runs
        .iter()
        .filter(|s| s.routine_id == routine_id && s.run.batch_id.as_deref() == Some(batch_id))
        .filter_map(|s| {
          Some(StartedRun {
            run_id: s.run.run_id.clone(),
            profile_id: s.run.profile_id.clone()?,
          })
        })
        .collect();
      if !made.is_empty() {
        return StartedBatch {
          batch_id: batch_id.to_string(),
          runs: made,
        };
      }
    }
    let batch_id = batch_id
      .map(str::to_string)
      .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let stamp = now.to_rfc3339();
    let runs = profile_ids
      .iter()
      .map(|profile_id| {
        let run_id = uuid::Uuid::new_v4().to_string();
        self.runs.push(StoredRun {
          routine_id: routine_id.to_string(),
          run: RoutineRun {
            run_id: run_id.clone(),
            batch_id: Some(batch_id.clone()),
            profile_id: Some(profile_id.clone()),
            status: "pending".to_string(),
            summary: None,
            credits_used: None,
            error: None,
            created_at: Some(stamp.clone()),
            finished_at: None,
            data: None,
          },
        });
        StartedRun {
          run_id,
          profile_id: profile_id.clone(),
        }
      })
      .collect();
    self.trim();
    StartedBatch { batch_id, runs }
  }

  fn trim(&mut self) {
    while self.runs.len() > MAX_RUNS {
      let oldest_final = self
        .runs
        .iter()
        .position(|s| FINAL.contains(&s.run.status.as_str()));
      match oldest_final {
        Some(index) => {
          self.runs.remove(index);
        }
        None => break,
      }
    }
  }

  fn report_run(&mut self, run_id: &str, patch: &Value, now: DateTime<Utc>) -> bool {
    let Some(stored) = self
      .runs
      .iter_mut()
      .find(|s| s.run.run_id == run_id && !FINAL.contains(&s.run.status.as_str()))
    else {
      return false;
    };
    let run = &mut stored.run;
    if let Some(status) = patch.get("status").and_then(Value::as_str) {
      run.status = status.to_string();
      if status != "running" {
        run.finished_at = Some(now.to_rfc3339());
      }
    }
    if let Some(summary) = patch.get("summary").and_then(Value::as_str) {
      run.summary = Some(summary.to_string());
    }
    if let Some(error) = patch.get("error").and_then(Value::as_str) {
      run.error = Some(error.to_string());
    }
    if let Some(credits) = patch.get("creditsUsed").and_then(Value::as_u64) {
      run.credits_used = Some(credits);
    }
    if let Some(data) = patch.get("data").and_then(Value::as_object) {
      run.data = Some(data.clone());
    }
    true
  }

  /// The due fires: each gets a batch and its routine the next fire. A fire
  /// missed while the app was closed is recorded as missed.
  fn claim_fires(&mut self, now: DateTime<Utc>) -> (Vec<Fire>, bool) {
    let due: Vec<(String, Vec<String>, bool)> = self
      .routines
      .iter_mut()
      .filter(|routine| routine.enabled && routine.schedule.is_some())
      .filter_map(|routine| {
        let at = routine
          .next_run_at
          .as_deref()
          .and_then(|at| DateTime::parse_from_rfc3339(at).ok())?
          .with_timezone(&Utc);
        if at > now {
          return None;
        }
        routine.next_run_at = next_run_at(routine, now);
        let missed = (now - at).num_seconds() > MISSED_AFTER_SECS;
        Some((routine.id.clone(), routine.profile_ids.clone(), missed))
      })
      .collect();
    let changed = !due.is_empty();
    let mut fires = Vec::new();
    for (routine_id, profile_ids, missed) in due {
      let batch = self.start_runs(&routine_id, &profile_ids, None, now);
      if missed {
        for stored in self.runs.iter_mut() {
          if stored.run.batch_id.as_deref() == Some(batch.batch_id.as_str()) {
            stored.run.status = "missed".to_string();
            stored.run.error = Some("DESKTOP_OFFLINE".to_string());
            stored.run.finished_at = Some(now.to_rfc3339());
          }
        }
        continue;
      }
      fires.push(Fire {
        routine_id,
        batch_id: batch.batch_id,
        trigger: Some("schedule".to_string()),
        input: None,
      });
    }
    (fires, changed)
  }

  fn table(&self, routine_id: &str, batch_id: Option<&str>) -> Result<Table, String> {
    let routine = self.routine(routine_id)?;
    let runs = self.runs(routine_id);
    let batch = batch_id
      .map(str::to_string)
      .or_else(|| runs.first().and_then(|run| run.batch_id.clone()));
    Ok(Table {
      batch_id: batch.clone(),
      columns: routine.columns(),
      rows: runs
        .into_iter()
        .filter(|run| run.batch_id == batch)
        .map(|run| TableRow {
          run_id: run.run_id,
          profile_id: run.profile_id,
          status: run.status,
          finished_at: run.finished_at,
          data: run.data.unwrap_or_default(),
        })
        .collect(),
    })
  }

  fn save_playbook(
    &mut self,
    id: Option<String>,
    draft: PlaybookDraft,
    now: DateTime<Utc>,
  ) -> Result<Playbook, String> {
    let saved = Playbook {
      id: id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
      name: draft.name,
      instructions: draft.instructions,
      sites: draft.sites,
      shared: false,
      updated_at: Some(now.to_rfc3339()),
      editable: true,
    };
    match id {
      Some(id) => {
        let known = self
          .playbooks
          .iter_mut()
          .find(|playbook| playbook.id == id)
          .ok_or_else(|| crate::backend_error("AGENT_PLAYBOOK_NOT_FOUND"))?;
        *known = saved.clone();
      }
      None => self.playbooks.insert(0, saved.clone()),
    }
    Ok(saved)
  }

  fn delete_playbook(&mut self, id: &str) -> Result<(), String> {
    let before = self.playbooks.len();
    self.playbooks.retain(|playbook| playbook.id != id);
    if self.playbooks.len() == before {
      return Err(crate::backend_error("AGENT_PLAYBOOK_NOT_FOUND"));
    }
    for routine in &mut self.routines {
      routine.playbook_ids.retain(|picked| picked != id);
    }
    Ok(())
  }
}

pub fn credits() -> Credits {
  read(State::credits)
}

pub fn routines() -> Vec<Routine> {
  read(|state| state.routines.clone())
}

pub fn routine(id: &str) -> Result<Routine, String> {
  read(|state| state.routine(id))
}

pub fn save_routine(id: Option<String>, draft: RoutineDraft) -> Result<Routine, String> {
  with(|state| {
    let saved = state.save_routine(id, draft, Utc::now());
    let changed = saved.is_ok();
    (saved, changed)
  })
}

pub fn delete_routine(id: &str) -> Result<(), String> {
  with(|state| {
    let deleted = state.delete_routine(id);
    let changed = deleted.is_ok();
    (deleted, changed)
  })
}

pub fn runs(routine_id: &str) -> Vec<RoutineRun> {
  read(|state| state.runs(routine_id))
}

pub fn start_runs(
  routine_id: &str,
  profile_ids: &[String],
  batch_id: Option<&str>,
) -> StartedBatch {
  with(|state| {
    (
      state.start_runs(routine_id, profile_ids, batch_id, Utc::now()),
      true,
    )
  })
}

pub fn report_run(run_id: &str, patch: &Value) {
  with(|state| ((), state.report_run(run_id, patch, Utc::now())));
}

pub fn claim_fires() -> Vec<Fire> {
  with(|state| state.claim_fires(Utc::now()))
}

pub fn table(routine_id: &str, batch_id: Option<&str>) -> Result<Table, String> {
  read(|state| state.table(routine_id, batch_id))
}

pub fn playbooks() -> Vec<Playbook> {
  read(|state| state.playbooks.clone())
}

pub fn save_playbook(id: Option<String>, draft: PlaybookDraft) -> Result<Playbook, String> {
  with(|state| {
    let saved = state.save_playbook(id, draft, Utc::now());
    let changed = saved.is_ok();
    (saved, changed)
  })
}

pub fn delete_playbook(id: &str) -> Result<(), String> {
  with(|state| {
    let deleted = state.delete_playbook(id);
    let changed = deleted.is_ok();
    (deleted, changed)
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::agent_tasks::cloud::RoutineSchedule;
  use serde_json::json;

  fn at(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
      .unwrap()
      .with_timezone(&Utc)
  }

  fn draft(schedule: Option<&str>) -> RoutineDraft {
    RoutineDraft {
      name: "Check".into(),
      prompt: "Check the inbox".into(),
      start_url: None,
      profile_ids: vec!["p1".into(), "p2".into()],
      schedule: schedule.map(|cron| RoutineSchedule {
        cron: cron.into(),
        timezone: "UTC".into(),
      }),
      max_credits_per_run: None,
      concurrency: None,
      enabled: true,
      effort: None,
      pace: None,
      caps: None,
      output: None,
      playbook_ids: Vec::new(),
    }
  }

  #[test]
  fn a_saved_schedule_gets_its_next_fire_and_a_broken_one_is_refused() {
    let mut state = State::default();
    let now = at("2026-12-09T08:30:00Z");
    let saved = state
      .save_routine(None, draft(Some("0 9 * * *")), now)
      .unwrap();
    assert_eq!(
      saved.next_run_at.as_deref(),
      Some(at("2026-12-09T09:00:00Z").to_rfc3339().as_str())
    );
    assert_eq!(state.routine(&saved.id).unwrap(), saved);
    let err = state
      .save_routine(None, draft(Some("0 25 * * *")), now)
      .unwrap_err();
    assert!(err.contains("AGENT_SCHEDULE_INVALID"));
    let mut off = draft(Some("0 9 * * *"));
    off.enabled = false;
    let off = state
      .save_routine(Some(saved.id.clone()), off, now)
      .unwrap();
    assert_eq!(off.next_run_at, None);
    assert_eq!(off.created_at, saved.created_at);
    assert!(state
      .save_routine(Some("nope".into()), draft(None), now)
      .is_err());
  }

  #[test]
  fn a_due_fire_is_claimed_once_and_a_late_one_is_missed() {
    let mut state = State::default();
    let routine = state
      .save_routine(None, draft(Some("0 9 * * *")), at("2026-12-09T08:30:00Z"))
      .unwrap();
    let (none, changed) = state.claim_fires(at("2026-12-09T08:59:00Z"));
    assert!(none.is_empty() && !changed);
    let (fires, _) = state.claim_fires(at("2026-12-09T09:00:02Z"));
    assert_eq!(fires.len(), 1);
    assert_eq!(fires[0].routine_id, routine.id);
    let started = state.start_runs(
      &routine.id,
      &routine.profile_ids,
      Some(&fires[0].batch_id),
      at("2026-12-09T09:00:03Z"),
    );
    assert_eq!(started.runs.len(), 2);
    assert_eq!(state.runs.len(), 2);
    let (again, _) = state.claim_fires(at("2026-12-09T09:00:30Z"));
    assert!(again.is_empty());
    // The app was closed through the next day's fire.
    let (late, changed) = state.claim_fires(at("2026-12-10T12:00:00Z"));
    assert!(late.is_empty() && changed);
    let runs = state.runs(&routine.id);
    assert_eq!(runs.len(), 4);
    assert!(runs[..2].iter().all(|run| run.status == "missed"));
    assert_eq!(
      state.routine(&routine.id).unwrap().next_run_at.as_deref(),
      Some(at("2026-12-11T09:00:00Z").to_rfc3339().as_str())
    );
  }

  #[test]
  fn reports_finish_a_run_once_and_fill_the_table_and_credits() {
    let mut state = State::default();
    let now = at("2026-12-09T08:30:00Z");
    let routine = state.save_routine(None, draft(None), now).unwrap();
    let batch = state.start_runs(&routine.id, &["p1".into()], None, now);
    let run_id = &batch.runs[0].run_id;
    assert!(state.report_run(run_id, &json!({ "status": "running" }), now));
    assert!(state.report_run(
      run_id,
      &json!({ "status": "done", "summary": "ok", "creditsUsed": 7, "data": { "count": 3 } }),
      now
    ));
    assert!(!state.report_run(run_id, &json!({ "status": "failed" }), now));
    let table = state.table(&routine.id, None).unwrap();
    assert_eq!(table.batch_id.as_deref(), Some(batch.batch_id.as_str()));
    assert_eq!(table.rows.len(), 1);
    assert_eq!(table.rows[0].status, "done");
    assert_eq!(table.rows[0].data.get("count"), Some(&json!(3)));
    let credits = state.credits();
    assert_eq!(credits.used, 7);
    assert!(credits.unlimited);
    state.delete_routine(&routine.id).unwrap();
    assert!(state.runs.is_empty());
  }

  #[test]
  fn runs_left_open_by_a_stopped_app_load_as_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agent_local.json");
    let mut state = State::default();
    let now = at("2026-12-09T08:30:00Z");
    let routine = state.save_routine(None, draft(None), now).unwrap();
    state.start_runs(&routine.id, &["p1".into()], None, now);
    save(&file, &state).unwrap();
    let loaded = load(&file);
    assert_eq!(loaded.routines, state.routines);
    assert_eq!(loaded.runs[0].run.status, "stopped");
    assert!(loaded.runs[0].run.finished_at.is_some());
  }

  #[test]
  fn a_deleted_playbook_leaves_the_routines_that_picked_it() {
    let mut state = State::default();
    let now = at("2026-12-09T08:30:00Z");
    let playbook = state
      .save_playbook(
        None,
        PlaybookDraft {
          name: "Login".into(),
          instructions: "Use the SSO button".into(),
          sites: vec!["example.com".into()],
          shared: true,
        },
        now,
      )
      .unwrap();
    assert!(!playbook.shared);
    let mut picked = draft(None);
    picked.playbook_ids = vec![playbook.id.clone()];
    let routine = state.save_routine(None, picked, now).unwrap();
    state.delete_playbook(&playbook.id).unwrap();
    assert!(state.routine(&routine.id).unwrap().playbook_ids.is_empty());
    assert!(state.delete_playbook(&playbook.id).is_err());
  }
}
