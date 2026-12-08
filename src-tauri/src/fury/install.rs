//! Where an installed Fury core keeps its executable.
//!
//! The core lives in `binaries/fury/<version>/`, unpacked from the pinned
//! archive. Archives have put the browser at the top or one folder down, so
//! both are searched.

use std::path::{Path, PathBuf};

#[cfg(target_os = "windows")]
const EXECUTABLE: &str = "chrome.exe";
#[cfg(not(target_os = "windows"))]
const EXECUTABLE: &str = "chrome";

fn candidates(install_dir: &Path) -> Vec<PathBuf> {
  let mut dirs = vec![install_dir.to_path_buf()];
  if let Ok(entries) = std::fs::read_dir(install_dir) {
    let mut subdirs: Vec<PathBuf> = entries
      .filter_map(Result::ok)
      .map(|e| e.path())
      .filter(|p| p.is_dir())
      .collect();
    subdirs.sort();
    dirs.extend(subdirs);
  }
  dirs
}

/// A macOS core is an app bundle; its executable is the one file in
/// `Contents/MacOS`.
fn in_app_bundle(dir: &Path) -> Option<PathBuf> {
  let app = std::fs::read_dir(dir)
    .ok()?
    .filter_map(Result::ok)
    .map(|e| e.path())
    .find(|p| p.extension().is_some_and(|ext| ext == "app"))?;
  let macos = app.join("Contents").join("MacOS");
  std::fs::read_dir(&macos)
    .ok()?
    .filter_map(Result::ok)
    .map(|e| e.path())
    .find(|p| p.is_file())
}

pub fn executable_in(install_dir: &Path) -> Option<PathBuf> {
  candidates(install_dir).into_iter().find_map(|dir| {
    let direct = dir.join(EXECUTABLE);
    if direct.is_file() {
      return Some(direct);
    }
    if cfg!(target_os = "macos") {
      return in_app_bundle(&dir);
    }
    None
  })
}

pub fn not_installed() -> String {
  serde_json::json!({ "code": "FURY_CORE_NOT_INSTALLED" }).to_string()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn fury_is_a_browser_type_driven_over_cdp() {
    let fury = crate::browser::BrowserType::from_str("fury").unwrap();
    assert_eq!(fury.as_str(), "fury");
    assert_eq!(fury.display_name(), "Fury");
    let profile: crate::profile::BrowserProfile = serde_json::from_value(serde_json::json!({
      "id": uuid::Uuid::new_v4(),
      "name": "p",
      "browser": "fury",
      "version": crate::fury::release::FURY_VERSION,
    }))
    .unwrap();
    assert!(profile.drives_over_cdp());
  }

  #[test]
  fn finds_the_core_at_the_top_or_one_folder_down() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(executable_in(dir.path()), None);

    let nested = dir.path().join("fury-core-0.8.6");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join(EXECUTABLE), b"").unwrap();
    assert_eq!(executable_in(dir.path()), Some(nested.join(EXECUTABLE)));

    std::fs::write(dir.path().join(EXECUTABLE), b"").unwrap();
    assert_eq!(executable_in(dir.path()), Some(dir.path().join(EXECUTABLE)));
  }
}
