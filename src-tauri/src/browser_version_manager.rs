//! The browser versions Deiden can install. The Fury core is pinned
//! (`fury::release`), so its one version is known without a network call.

use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct BrowserVersionInfo {
  pub version: String,
  pub date: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct BrowserVersionsResult {
  pub versions: Vec<String>,
  pub new_versions_count: Option<usize>,
  pub total_versions_count: usize,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct DownloadInfo {
  pub url: String,
  pub filename: String,
  pub is_archive: bool, // true for .dmg, .zip, etc.
}

pub struct BrowserVersionManager;

impl BrowserVersionManager {
  pub fn instance() -> &'static BrowserVersionManager {
    &BROWSER_VERSION_SERVICE
  }

  /// Check if a browser is supported on the current platform and architecture
  pub fn is_browser_supported(
    &self,
    browser: &str,
  ) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    match browser {
      "fury" => Ok(crate::fury::release::pinned_core().is_some()),
      _ => Err(format!("Unknown browser: {browser}").into()),
    }
  }

  /// Get list of browsers supported on the current platform
  pub fn get_supported_browsers(&self) -> Vec<String> {
    ["fury"]
      .into_iter()
      .filter(|browser| self.is_browser_supported(browser).unwrap_or(false))
      .map(str::to_string)
      .collect()
  }

  /// The versions of `browser` this machine can install: the pinned Fury
  /// core, when it has a build for this platform.
  fn versions(
    &self,
    browser: &str,
  ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    if !self.is_browser_supported(browser).map_err(
      |_| -> Box<dyn std::error::Error + Send + Sync> {
        format!("Unsupported browser: {browser}").into()
      },
    )? {
      return Ok(Vec::new());
    }
    Ok(vec![crate::fury::release::FURY_VERSION.to_string()])
  }

  pub fn get_cached_browser_versions_detailed(
    &self,
    browser: &str,
  ) -> Option<Vec<BrowserVersionInfo>> {
    self.versions(browser).ok().map(detailed)
  }

  pub async fn fetch_browser_versions(
    &self,
    browser: &str,
    _no_caching: bool,
  ) -> Result<Vec<String>, Box<dyn std::error::Error + Send + Sync>> {
    self.versions(browser)
  }

  pub async fn fetch_browser_versions_with_count(
    &self,
    browser: &str,
    _no_caching: bool,
  ) -> Result<BrowserVersionsResult, Box<dyn std::error::Error + Send + Sync>> {
    let versions = self.versions(browser)?;
    Ok(BrowserVersionsResult {
      total_versions_count: versions.len(),
      new_versions_count: None,
      versions,
    })
  }

  pub async fn fetch_browser_versions_detailed(
    &self,
    browser: &str,
    _no_caching: bool,
  ) -> Result<Vec<BrowserVersionInfo>, Box<dyn std::error::Error + Send + Sync>> {
    self.versions(browser).map(detailed)
  }

  /// Get download information for a specific browser and version
  pub fn get_download_info(
    &self,
    browser: &str,
    version: &str,
  ) -> Result<DownloadInfo, Box<dyn std::error::Error + Send + Sync>> {
    match browser {
      "fury" => {
        let asset = crate::fury::release::pinned_core_for_version(version)?;
        Ok(DownloadInfo {
          url: crate::fury::release::download_url(&asset),
          filename: asset.name.to_string(),
          is_archive: true,
        })
      }
      _ => Err(format!("Unsupported browser: {browser}").into()),
    }
  }
}

fn detailed(versions: Vec<String>) -> Vec<BrowserVersionInfo> {
  versions
    .into_iter()
    .map(|version| BrowserVersionInfo {
      version,
      date: String::new(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn an_unknown_browser_is_refused() {
    let result = BrowserVersionManager::instance()
      .fetch_browser_versions("unsupported", false)
      .await;
    assert!(result
      .unwrap_err()
      .to_string()
      .contains("Unsupported browser"));
  }

  #[tokio::test]
  async fn fury_offers_its_pinned_version_where_a_build_exists() {
    let service = BrowserVersionManager::instance();
    let versions = service.fetch_browser_versions("fury", false).await.unwrap();
    if crate::fury::release::pinned_core().is_some() {
      assert_eq!(
        versions,
        vec![crate::fury::release::FURY_VERSION.to_string()]
      );
      let info = service
        .get_download_info("fury", crate::fury::release::FURY_VERSION)
        .unwrap();
      assert!(info.is_archive);
      assert!(info.url.contains(crate::fury::release::FURY_VERSION));
    } else {
      assert!(versions.is_empty());
    }
    assert!(service.get_download_info("testbrowser", "1.0.0").is_err());
  }
}

#[tauri::command]
pub fn get_supported_browsers() -> Result<Vec<String>, String> {
  let service = BrowserVersionManager::instance();
  Ok(service.get_supported_browsers())
}

#[tauri::command]
pub fn is_browser_supported_on_platform(browser_str: String) -> Result<bool, String> {
  let service = BrowserVersionManager::instance();
  service
    .is_browser_supported(&browser_str)
    .map_err(|e| format!("Failed to check browser support: {e}"))
}

#[tauri::command]
pub async fn fetch_browser_versions_cached_first(
  browser_str: String,
) -> Result<Vec<BrowserVersionInfo>, String> {
  let service = BrowserVersionManager::instance();

  service
    .fetch_browser_versions_detailed(&browser_str, false)
    .await
    .map_err(|e| format!("Failed to fetch detailed browser versions: {e}"))
}

#[tauri::command]
pub async fn fetch_browser_versions_with_count_cached_first(
  browser_str: String,
) -> Result<BrowserVersionsResult, String> {
  let service = BrowserVersionManager::instance();

  service
    .fetch_browser_versions_with_count(&browser_str, false)
    .await
    .map_err(|e| format!("Failed to fetch browser versions: {e}"))
}

#[tauri::command]
pub async fn fetch_browser_versions_with_count(
  browser_str: String,
) -> Result<BrowserVersionsResult, String> {
  let service = BrowserVersionManager::instance();
  service
    .fetch_browser_versions_with_count(&browser_str, false)
    .await
    .map_err(|e| format!("Failed to fetch browser versions: {e}"))
}

static BROWSER_VERSION_SERVICE: BrowserVersionManager = BrowserVersionManager;
