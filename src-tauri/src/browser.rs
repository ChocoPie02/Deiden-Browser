use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use utoipa::ToSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ProxySettings {
  pub proxy_type: String,
  pub host: String,
  pub port: u16,
  pub username: Option<String>,
  pub password: Option<String>,
  /// The share link of a `vless`, `vmess`, `trojan` or `hysteria2` proxy. It
  /// holds the whole server configuration; the name predates the other three.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub vless_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum BrowserType {
  /// Fury core: Chromium with its fingerprint set from a persona and a
  /// per-profile seed (`src/fury/`).
  Fury,
}

impl BrowserType {
  pub fn as_str(&self) -> &'static str {
    match self {
      BrowserType::Fury => "fury",
    }
  }

  /// Brand name for user-facing strings. `as_str` is the internal id and is
  /// the wrong thing to put in a message the user reads.
  pub fn display_name(&self) -> &'static str {
    match self {
      BrowserType::Fury => "Fury",
    }
  }

  pub fn from_str(s: &str) -> Result<Self, String> {
    match s {
      "fury" => Ok(BrowserType::Fury),
      _ => Err(format!("Unknown browser type: {s}")),
    }
  }
}

#[allow(dead_code)]
pub trait Browser: Send + Sync {
  fn get_executable_path(&self, install_dir: &Path) -> Result<PathBuf, Box<dyn std::error::Error>>;
  fn is_version_downloaded(&self, version: &str, binaries_dir: &Path) -> bool;
  fn prepare_executable(&self, executable_path: &Path) -> Result<(), Box<dyn std::error::Error>>;
}

pub struct FuryBrowser;

impl Browser for FuryBrowser {
  fn get_executable_path(&self, install_dir: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    crate::fury::install::executable_in(install_dir)
      .ok_or_else(|| crate::fury::install::not_installed().into())
  }

  fn is_version_downloaded(&self, version: &str, binaries_dir: &Path) -> bool {
    let Some(executable) =
      crate::fury::install::executable_in(&binaries_dir.join("fury").join(version))
    else {
      return false;
    };
    // A lone chrome.exe without its libraries cannot start (os error 14001).
    !cfg!(target_os = "windows") || has_sibling_dll(&executable)
  }

  fn prepare_executable(&self, executable_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let mut permissions = std::fs::metadata(executable_path)?.permissions();
      permissions.set_mode(permissions.mode() | 0o755);
      std::fs::set_permissions(executable_path, permissions)?;
    }
    #[cfg(not(unix))]
    let _ = executable_path;
    Ok(())
  }
}

pub struct BrowserFactory;

impl BrowserFactory {
  fn new() -> Self {
    Self
  }

  pub fn instance() -> &'static BrowserFactory {
    &BROWSER_FACTORY
  }

  pub fn create_browser(&self, browser_type: BrowserType) -> Box<dyn Browser> {
    match browser_type {
      BrowserType::Fury => Box::new(FuryBrowser),
    }
  }
}

/// Whether the directory holding `exe_path` also contains at least one `.dll`.
///
/// A Chromium build on Windows cannot start without its sibling libraries
/// (`chrome.dll` and friends) and its `.manifest`; a lone `.exe` is a gutted
/// install, and launching it fails inside the Windows loader with os error
/// 14001 (`ERROR_SXS_CANT_GEN_ACTCTX`, "side-by-side configuration is
/// incorrect"). Treating such a directory as downloaded is what made that state
/// permanent: the registry rescan re-added it as a healthy install, so no
/// re-download was ever offered. The check is scoped to the executable's own
/// directory because the payload may sit at the version root or in a
/// subdirectory such as `chrome-win/`.
fn has_sibling_dll(exe_path: &Path) -> bool {
  let Some(dir) = exe_path.parent() else {
    return false;
  };
  let Ok(entries) = std::fs::read_dir(dir) else {
    return false;
  };
  entries.flatten().any(|entry| {
    entry
      .path()
      .extension()
      .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
  })
}

// Factory function to create browser instances (kept for backward compatibility)
pub fn create_browser(browser_type: BrowserType) -> Box<dyn Browser> {
  BrowserFactory::instance().create_browser(browser_type)
}

// Add GithubRelease and GithubAsset structs to browser.rs if they don't already exist
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GithubRelease {
  pub tag_name: String,
  #[serde(default)]
  pub name: String,
  pub assets: Vec<GithubAsset>,
  #[serde(default)]
  pub published_at: String,
  #[serde(default)]
  pub is_nightly: bool,
  #[serde(default)]
  pub prerelease: bool,
  #[serde(default)]
  pub draft: bool,
  #[serde(default)]
  pub body: Option<String>,
  #[serde(default)]
  pub html_url: Option<String>,
  #[serde(default)]
  pub id: Option<u64>,
  #[serde(default)]
  pub node_id: Option<String>,
  #[serde(default)]
  pub target_commitish: Option<String>,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub tarball_url: Option<String>,
  #[serde(default)]
  pub zipball_url: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct GithubAsset {
  pub name: String,
  pub browser_download_url: String,
  #[serde(default)]
  pub size: u64,
  #[serde(default)]
  pub download_count: Option<u64>,
  #[serde(default)]
  pub id: Option<u64>,
  #[serde(default)]
  pub node_id: Option<String>,
  #[serde(default)]
  pub label: Option<String>,
  #[serde(default)]
  pub content_type: Option<String>,
  #[serde(default)]
  pub state: Option<String>,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub updated_at: Option<String>,
}

// Global singleton instance
static BROWSER_FACTORY: std::sync::LazyLock<BrowserFactory> =
  std::sync::LazyLock::new(BrowserFactory::new);

#[cfg(test)]
mod tests {
  use super::*;

  /// A gutted Windows install (the `.exe` survived a cleanup pass that deleted
  /// every `.dll` and the `.manifest`) must not read as downloaded, otherwise it
  /// is re-registered as healthy and launching it fails with os error 14001.
  /// Runs on every platform because the predicate is platform-independent.
  #[test]
  fn test_lone_exe_is_not_a_valid_windows_install() {
    use tempfile::TempDir;
    let temp = TempDir::new().unwrap();
    let install_dir = temp.path();

    let exe = install_dir.join("chrome.exe");
    std::fs::File::create(&exe).unwrap();
    assert!(
      !has_sibling_dll(&exe),
      "an .exe with no sibling .dll is a gutted install"
    );

    std::fs::File::create(install_dir.join("chrome.dll")).unwrap();
    assert!(
      has_sibling_dll(&exe),
      "an .exe next to its libraries is a complete install"
    );
  }

  /// The DLL check is scoped to the executable's own directory, so the nested
  /// `chrome-win/` layout is not falsely rejected because
  /// the version root happens to hold no libraries.
  #[test]
  fn test_sibling_dll_check_is_scoped_to_the_executable_directory() {
    use tempfile::TempDir;
    let temp = TempDir::new().unwrap();
    let install_dir = temp.path();

    let subdir = install_dir.join("chrome-win");
    std::fs::create_dir_all(&subdir).unwrap();
    let exe = subdir.join("chrome.exe");
    std::fs::File::create(&exe).unwrap();
    std::fs::File::create(subdir.join("CHROME.DLL")).unwrap();

    assert!(
      has_sibling_dll(&exe),
      "libraries beside the executable count regardless of case or nesting"
    );

    let root_exe = install_dir.join("chrome.exe");
    std::fs::File::create(&root_exe).unwrap();
    assert!(
      !has_sibling_dll(&root_exe),
      "libraries in a sibling subdirectory must not validate a bare root .exe"
    );
  }

  #[test]
  fn test_proxy_settings_serialization() {
    let proxy = ProxySettings {
      proxy_type: "http".to_string(),
      host: "127.0.0.1".to_string(),
      port: 8080,
      username: None,
      password: None,
      vless_uri: None,
    };

    // Test that it can be serialized (implements Serialize)
    let json = serde_json::to_string(&proxy).expect("Failed to serialize proxy settings");
    assert!(json.contains("127.0.0.1"), "JSON should contain host IP");
    assert!(json.contains("8080"), "JSON should contain port number");
    assert!(json.contains("http"), "JSON should contain proxy type");

    // Test that it can be deserialized (implements Deserialize)
    let deserialized: ProxySettings =
      serde_json::from_str(&json).expect("Failed to deserialize proxy settings");
    assert_eq!(
      deserialized.proxy_type, proxy.proxy_type,
      "Proxy type should match"
    );
    assert_eq!(deserialized.host, proxy.host, "Host should match");
    assert_eq!(deserialized.port, proxy.port, "Port should match");
  }

  #[test]
  fn test_profile_data_path_is_dynamic() {
    use crate::profile::BrowserProfile;
    let profiles_dir = std::path::PathBuf::from("/fake/profiles");
    let profile = BrowserProfile {
      fury_config: None,
      id: uuid::Uuid::parse_str("12345678-1234-1234-1234-123456789abc").unwrap(),
      name: "test".to_string(),
      browser: "fury".to_string(),
      version: "1.0.0".to_string(),
      proxy_id: None,
      vpn_id: None,
      launch_hook: None,
      process_id: None,
      last_launch: None,
      release_type: "stable".to_string(),
      launch_args: Vec::new(),
      launch_options: Default::default(),
      legacy_wayfern: None,
      group_id: None,
      tags: Vec::new(),
      note: None,
      window_color: None,
      sync_mode: crate::profile::types::SyncMode::Disabled,
      encryption_salt: None,
      last_sync: None,
      host_os: None,
      ephemeral: false,
      temporary: false,
      extension_group_id: None,
      proxy_bypass_rules: Vec::new(),
      created_by_id: None,
      created_by_email: None,
      dns_blocklist: None,
      dns_server: None,
      status_id: None,
      start_urls: Vec::new(),
      password_protected: false,
      clear_on_close: false,
      created_at: None,
      updated_at: None,
    };

    let path = profile.get_profile_data_path(&profiles_dir);
    assert_eq!(
      path,
      profiles_dir
        .join("12345678-1234-1234-1234-123456789abc")
        .join("profile")
    );
  }
}
