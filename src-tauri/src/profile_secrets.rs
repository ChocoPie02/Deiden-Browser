//! Named secrets a profile's scripts type into pages: `{{secrets.<name>}}`.
//!
//! Stored like the 2FA keys (`profile_totp.rs`): one file per profile, sealed
//! with this installation's vault key, never synced, never exported. The
//! window may list names and replace or delete values; no command, REST route
//! or MCP tool returns a value. Only the script executor reads them, to type
//! into that profile's own browser.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const HEADER: &[u8; 5] = b"DBSEC";
const MAX_SECRETS: usize = 50;
const MAX_NAME_CHARS: usize = 40;
const MAX_VALUE_CHARS: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSecret {
  value: String,
  updated_at: u64,
}

/// What the window may know about a secret: its name and when it was set.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SecretInfo {
  pub name: String,
  pub updated_at: u64,
}

fn magic() -> [u8; 6] {
  let mut magic = [0u8; 6];
  magic[..5].copy_from_slice(HEADER);
  magic[5] = 1;
  magic
}

fn file_for(profile_id: &str) -> Result<std::path::PathBuf, String> {
  // A UUID, so a crafted id can never name a path outside the folder.
  let id =
    uuid::Uuid::parse_str(profile_id).map_err(|_| crate::backend_error("INVALID_PROFILE_ID"))?;
  Ok(
    crate::app_dirs::data_subdir()
      .join("secrets")
      .join(format!("{id}.dat")),
  )
}

fn read(profile_id: &str) -> Result<BTreeMap<String, StoredSecret>, String> {
  match crate::vault::open(&file_for(profile_id)?, &magic())? {
    None => Ok(BTreeMap::new()),
    Some(json) => serde_json::from_str(&json).map_err(|e| format!("secrets are unreadable: {e}")),
  }
}

fn write(profile_id: &str, secrets: &BTreeMap<String, StoredSecret>) -> Result<(), String> {
  let file = file_for(profile_id)?;
  if secrets.is_empty() {
    return match std::fs::remove_file(&file) {
      Ok(()) => Ok(()),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
      Err(e) => Err(e.to_string()),
    };
  }
  if let Some(dir) = file.parent() {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
  }
  let json = serde_json::to_string(secrets).map_err(|e| e.to_string())?;
  crate::vault::seal(&file, &magic(), &json)?;
  crate::app_dirs::restrict_to_owner(&file);
  Ok(())
}

/// A name a template can spell: letters, digits and `_`, not starting with a
/// digit.
pub fn valid_name(name: &str) -> bool {
  !name.is_empty()
    && name.chars().count() <= MAX_NAME_CHARS
    && !name.starts_with(|c: char| c.is_ascii_digit())
    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn ensure_profile(profile_id: &str) -> Result<(), String> {
  let exists = crate::profile::ProfileManager::instance()
    .list_profiles()
    .map_err(|e| crate::wrap_backend_error(e, "Failed to list profiles"))?
    .iter()
    .any(|profile| profile.id.to_string() == profile_id);
  if exists {
    Ok(())
  } else {
    Err(crate::backend_error("PROFILE_NOT_FOUND"))
  }
}

pub fn list(profile_id: &str) -> Result<Vec<SecretInfo>, String> {
  Ok(
    read(profile_id)?
      .into_iter()
      .map(|(name, secret)| SecretInfo {
        name,
        updated_at: secret.updated_at,
      })
      .collect(),
  )
}

fn store(profile_id: &str, name: &str, value: &str) -> Result<SecretInfo, String> {
  let name = name.trim();
  if !valid_name(name) {
    return Err(
      serde_json::json!({ "code": "SECRET_NAME_INVALID", "params": { "max": MAX_NAME_CHARS.to_string() } })
        .to_string(),
    );
  }
  if value.is_empty() {
    return Err(crate::backend_error("SECRET_VALUE_EMPTY"));
  }
  if value.chars().count() > MAX_VALUE_CHARS {
    return Err(
      serde_json::json!({ "code": "SECRET_VALUE_TOO_LONG", "params": { "max": MAX_VALUE_CHARS.to_string() } })
        .to_string(),
    );
  }
  let mut secrets = read(profile_id)?;
  if !secrets.contains_key(name) && secrets.len() >= MAX_SECRETS {
    return Err(
      serde_json::json!({ "code": "SECRET_LIMIT_REACHED", "params": { "max": MAX_SECRETS.to_string() } })
        .to_string(),
    );
  }
  let updated_at = crate::proxy_manager::now_secs();
  secrets.insert(
    name.to_string(),
    StoredSecret {
      value: value.to_string(),
      updated_at,
    },
  );
  write(profile_id, &secrets)?;
  log::info!("Secret set profile={profile_id} secrets={}", secrets.len());
  Ok(SecretInfo {
    name: name.to_string(),
    updated_at,
  })
}

pub fn set(profile_id: &str, name: &str, value: &str) -> Result<SecretInfo, String> {
  ensure_profile(profile_id)?;
  store(profile_id, name, value)
}

pub fn remove(profile_id: &str, name: &str) -> Result<(), String> {
  let mut secrets = read(profile_id)?;
  if secrets.remove(name).is_none() {
    return Err(crate::backend_error("SECRET_NOT_FOUND"));
  }
  write(profile_id, &secrets)?;
  log::info!(
    "Secret removed profile={profile_id} secrets={}",
    secrets.len()
  );
  Ok(())
}

/// Every value by name, for the script executor typing into this profile's
/// own browser. Nothing else may call it.
#[allow(dead_code)] // The executor's template step (Fase 3.3) is the caller.
pub(crate) fn values(profile_id: &str) -> Result<BTreeMap<String, String>, String> {
  Ok(
    read(profile_id)?
      .into_iter()
      .map(|(name, secret)| (name, secret.value))
      .collect(),
  )
}

/// With the profile itself: its secrets must not outlive it.
pub fn forget_profile(profile_id: &str) {
  if let Ok(file) = file_for(profile_id) {
    match std::fs::remove_file(&file) {
      Ok(()) => log::info!("Secrets erased profile={profile_id}"),
      Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
      Err(e) => log::warn!("Secrets not erased profile={profile_id} err=\"{e}\""),
    }
  }
}

#[tauri::command]
pub fn list_profile_secrets(profile_id: String) -> Result<Vec<SecretInfo>, String> {
  list(&profile_id)
}

#[tauri::command]
pub fn set_profile_secret(
  profile_id: String,
  name: String,
  value: String,
) -> Result<SecretInfo, String> {
  set(&profile_id, &name, &value)
}

#[tauri::command]
pub fn delete_profile_secret(profile_id: String, name: String) -> Result<(), String> {
  remove(&profile_id, &name)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn values_are_sealed_on_disk_and_only_names_come_back() {
    let dir = tempfile::tempdir().unwrap();
    let _data = crate::app_dirs::set_test_data_dir(dir.path().to_path_buf());
    let profile = uuid::Uuid::new_v4().to_string();

    store(&profile, "password", "hunter2-correct-horse").unwrap();
    store(&profile, "pin", "4321").unwrap();
    let raw = std::fs::read(file_for(&profile).unwrap()).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("hunter2"));

    let listed = list(&profile).unwrap();
    let names: Vec<&str> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["password", "pin"]);
    assert!(!serde_json::to_string(&listed).unwrap().contains("hunter2"));
    assert_eq!(
      values(&profile).unwrap()["password"],
      "hunter2-correct-horse"
    );

    store(&profile, "pin", "9999").unwrap();
    assert_eq!(values(&profile).unwrap()["pin"], "9999");
    assert_eq!(
      list(&profile).unwrap().len(),
      2,
      "replacing keeps one entry"
    );

    remove(&profile, "password").unwrap();
    remove(&profile, "pin").unwrap();
    assert!(!file_for(&profile).unwrap().exists());
    assert!(remove(&profile, "pin")
      .unwrap_err()
      .contains("SECRET_NOT_FOUND"));
  }

  #[test]
  fn names_must_fit_a_template_and_values_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let _data = crate::app_dirs::set_test_data_dir(dir.path().to_path_buf());
    let profile = uuid::Uuid::new_v4().to_string();
    for bad in [
      "",
      "has space",
      "1st",
      "dot.ted",
      "x".repeat(41).as_str(),
      "nama-ku",
    ] {
      assert!(
        store(&profile, bad, "v")
          .unwrap_err()
          .contains("SECRET_NAME_INVALID"),
        "{bad:?}"
      );
    }
    assert!(valid_name("api_key_2"));
    assert!(store(&profile, "a", "")
      .unwrap_err()
      .contains("SECRET_VALUE_EMPTY"));
    assert!(store(&profile, "a", &"v".repeat(MAX_VALUE_CHARS + 1))
      .unwrap_err()
      .contains("SECRET_VALUE_TOO_LONG"));
    for i in 0..MAX_SECRETS {
      store(&profile, &format!("s{i}"), "v").unwrap();
    }
    assert!(store(&profile, "one_more", "v")
      .unwrap_err()
      .contains("SECRET_LIMIT_REACHED"));
    store(&profile, "s0", "replaced").unwrap();
  }

  #[test]
  fn a_profile_id_must_be_a_uuid() {
    assert!(file_for("../../etc/passwd")
      .unwrap_err()
      .contains("INVALID_PROFILE_ID"));
  }
}
