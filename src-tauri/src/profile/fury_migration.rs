//! Moves Wayfern and Camoufox profiles to Fury, the one engine Deiden ships.
//!
//! A Wayfern profile keeps its Chromium data folder: Fury is Chromium of the
//! same major line and opens it with cookies and logins intact. It gets the
//! built-in persona closest to the OS its Wayfern fingerprint showed, and a
//! seed of its own. A Camoufox profile holds Firefox data Fury cannot read;
//! that folder is kept beside the new, empty one (`profile.camoufox`), never
//! deleted. A profile whose browser is running is left for the next start.

use super::types::BrowserProfile;
use crate::fury::persona::{self, FuryConfig, FuryPersona};
use std::path::Path;

const LEGACY_ENGINES: [&str; 2] = ["wayfern", "camoufox"];
/// Where a Camoufox profile's Firefox data is kept after the move.
pub const CAMOUFOX_DATA_KEPT: &str = "profile.camoufox";

/// The built-in persona for a fingerprint OS (`windows`, `macos`, ...), or
/// for this computer's OS when the profile named none or one Fury lacks.
pub fn persona_for_os(os: Option<&str>) -> FuryPersona {
  let personas = persona::builtin_personas();
  let wanted = match os.unwrap_or(std::env::consts::OS) {
    "macos" | "ios" => "macos",
    _ => "windows",
  };
  personas
    .iter()
    .find(|p| {
      p.os
        .ch_platform
        .to_ascii_lowercase()
        .starts_with(&wanted[..3])
    })
    .or_else(|| personas.first())
    .cloned()
    .expect("at least one built-in persona")
}

/// The profile as Fury runs it. None when it is not a legacy profile.
pub fn migrated(profile: &BrowserProfile) -> Option<BrowserProfile> {
  if !LEGACY_ENGINES.contains(&profile.browser.as_str()) {
    return None;
  }
  let os = profile
    .wayfern_config
    .as_ref()
    .and_then(|c| c.os.as_deref());
  let mut moved = profile.clone();
  moved.browser = "fury".to_string();
  moved.version = crate::fury::release::FURY_VERSION.to_string();
  if moved.fury_config.is_none() {
    moved.fury_config = Some(FuryConfig::new(persona_for_os(os)));
  }
  moved.wayfern_config = None;
  Some(moved)
}

/// Put a Camoufox profile's Firefox data aside so Fury starts clean.
fn keep_camoufox_data(profiles_dir: &Path, profile: &BrowserProfile) -> std::io::Result<()> {
  let data = profile.get_profile_data_path(profiles_dir);
  if !data.exists() {
    return Ok(());
  }
  let kept = data.with_file_name(CAMOUFOX_DATA_KEPT);
  if kept.exists() {
    return Ok(());
  }
  std::fs::rename(&data, &kept)?;
  std::fs::create_dir_all(&data)
}

/// Move every stopped legacy profile. Returns how many moved.
pub fn migrate_all() -> usize {
  let manager = super::ProfileManager::instance();
  let Ok(profiles) = manager.list_profiles() else {
    return 0;
  };
  let profiles_dir = manager.get_profiles_dir();
  let mut moved = 0;
  for profile in profiles {
    let Some(target) = migrated(&profile) else {
      continue;
    };
    if profile
      .process_id
      .is_some_and(crate::proxy_storage::is_process_running)
    {
      log::info!(
        "Fury migration deferred, browser running profile={}",
        profile.id
      );
      continue;
    }
    if profile.browser == "camoufox" {
      if let Err(e) = keep_camoufox_data(&profiles_dir, &profile) {
        log::error!(
          "Fury migration skipped, Camoufox data not moved profile={} err=\"{e}\"",
          profile.id
        );
        continue;
      }
    }
    let from = profile.browser.clone();
    let result = manager.update_stored(&profile.id, |stored| {
      stored.browser = target.browser.clone();
      stored.version = target.version.clone();
      if stored.fury_config.is_none() {
        stored.fury_config = target.fury_config.clone();
      }
      stored.wayfern_config = None;
      true
    });
    match result {
      Ok(_) => {
        moved += 1;
        log::info!("Profile moved to Fury profile={} from={from}", profile.id);
      }
      Err(e) => log::error!(
        "Fury migration failed profile={} err=\"{}\"",
        profile.id,
        crate::log_redaction::text(&e.to_string())
      ),
    }
  }
  moved
}

#[cfg(test)]
mod tests {
  use super::*;

  fn profile(browser: &str, os: Option<&str>) -> BrowserProfile {
    let mut profile: BrowserProfile = serde_json::from_value(serde_json::json!({
      "id": uuid::Uuid::new_v4(),
      "name": "p",
      "browser": browser,
      "version": "1.0",
    }))
    .unwrap();
    if let Some(os) = os {
      profile.wayfern_config = Some(crate::wayfern_manager::WayfernConfig {
        os: Some(os.to_string()),
        ..Default::default()
      });
    }
    profile
  }

  #[test]
  fn a_wayfern_profile_becomes_fury_with_the_persona_of_its_os() {
    let moved = migrated(&profile("wayfern", Some("macos"))).unwrap();
    assert_eq!(moved.browser, "fury");
    assert_eq!(moved.version, crate::fury::release::FURY_VERSION);
    assert!(moved.wayfern_config.is_none());
    let config = moved.fury_config.unwrap();
    assert_eq!(config.persona.os.ch_platform, "macOS");
    assert!(config.seed >= 2);
    let windows = migrated(&profile("wayfern", Some("windows"))).unwrap();
    assert_eq!(
      windows.fury_config.unwrap().persona.os.ch_platform,
      "Windows"
    );
    let android = migrated(&profile("camoufox", Some("android"))).unwrap();
    assert_eq!(android.browser, "fury");
  }

  #[test]
  fn a_fury_profile_and_its_persona_stay() {
    assert!(migrated(&profile("fury", None)).is_none());
    let mut chosen = profile("wayfern", Some("windows"));
    let kept = FuryConfig::new(persona_for_os(Some("macos")));
    chosen.fury_config = Some(kept.clone());
    assert_eq!(migrated(&chosen).unwrap().fury_config, Some(kept));
  }

  #[test]
  fn camoufox_data_is_kept_aside_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let p = profile("camoufox", None);
    let data = p.get_profile_data_path(dir.path());
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("cookies.sqlite"), b"x").unwrap();
    keep_camoufox_data(dir.path(), &p).unwrap();
    assert!(data.exists());
    assert!(!data.join("cookies.sqlite").exists());
    assert!(data
      .with_file_name(CAMOUFOX_DATA_KEPT)
      .join("cookies.sqlite")
      .exists());
    // A second run never overwrites what was kept.
    keep_camoufox_data(dir.path(), &p).unwrap();
    assert!(data
      .with_file_name(CAMOUFOX_DATA_KEPT)
      .join("cookies.sqlite")
      .exists());
  }
}
