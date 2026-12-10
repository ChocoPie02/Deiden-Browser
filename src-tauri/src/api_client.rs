//! Version ordering for browser builds, and the on-disk version cache.

use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionComponent {
  pub major: u32,
  pub minor: u32,
  pub patch: u32,
  pub build: u32,
  /// The rebuild of one Chromium version: "155.0.8059.79-2" is revision 2, a plain version is 1.
  pub revision: u32,
}

impl VersionComponent {
  pub fn parse(version: &str) -> Self {
    let version = version.trim();
    let version = if version.starts_with('v') || version.starts_with('V') {
      &version[1..]
    } else {
      version
    };

    let (version, revision) = Self::split_revision(version);
    let numeric_part = Self::numeric_prefix(version);

    let parts: Vec<u32> = numeric_part
      .split('.')
      .filter_map(|part| part.parse().ok())
      .collect();

    VersionComponent {
      major: parts.first().copied().unwrap_or(0),
      minor: parts.get(1).copied().unwrap_or(0),
      patch: parts.get(2).copied().unwrap_or(0),
      build: parts.get(3).copied().unwrap_or(0),
      revision,
    }
  }

  /// Splits a trailing "-<digits>" rebuild revision off a version; a version without one is
  /// revision 1.
  fn split_revision(version: &str) -> (&str, u32) {
    if let Some((base, tail)) = version.rsplit_once('-') {
      if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(revision) = tail.parse() {
          return (base, revision);
        }
      }
    }
    (version, 1)
  }

  fn numeric_prefix(version: &str) -> String {
    let version = version.to_lowercase();
    for (i, ch) in version.char_indices() {
      if ch.is_alphabetic() && i > 0 {
        return version[..i].to_string();
      }
    }
    version
  }
}

impl PartialOrd for VersionComponent {
  fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
    Some(self.cmp(other))
  }
}

impl Ord for VersionComponent {
  fn cmp(&self, other: &Self) -> std::cmp::Ordering {
    (
      self.major,
      self.minor,
      self.patch,
      self.build,
      self.revision,
    )
      .cmp(&(
        other.major,
        other.minor,
        other.patch,
        other.build,
        other.revision,
      ))
  }
}

pub fn compare_versions(version1: &str, version2: &str) -> std::cmp::Ordering {
  let version_a = VersionComponent::parse(version1);
  let version_b = VersionComponent::parse(version2);
  version_a.cmp(&version_b)
}

pub fn is_version_newer(version1: &str, version2: &str) -> bool {
  let version_a = VersionComponent::parse(version1);
  let version_b = VersionComponent::parse(version2);
  version_a > version_b
}

pub struct ApiClient;

impl ApiClient {
  pub fn instance() -> &'static ApiClient {
    &API_CLIENT
  }

  fn get_cache_dir() -> Result<PathBuf, Box<dyn std::error::Error + Send + Sync>> {
    let cache_dir = crate::app_dirs::cache_dir().join("version_cache");
    fs::create_dir_all(&cache_dir)?;
    Ok(cache_dir)
  }

  pub fn clear_all_cache(&self) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let cache_dir = Self::get_cache_dir()?;

    if cache_dir.exists() {
      for entry in fs::read_dir(&cache_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_file() {
          fs::remove_file(&path)?;
          log::debug!("Version cache file removed path={path:?}");
        }
      }
      log::info!("Version cache cleared");
    }

    Ok(())
  }
}

static API_CLIENT: ApiClient = ApiClient;

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_rebuild_revision_orders_after_the_same_chromium_version() {
    let rebuilt = VersionComponent::parse("155.0.8059.79-2");
    assert_eq!((rebuilt.build, rebuilt.revision), (79, 2));
    assert_eq!(VersionComponent::parse("155.0.8059.79").revision, 1);
    assert_eq!(VersionComponent::parse("155").revision, 1);
    assert!(is_version_newer("155.0.8059.79-2", "155.0.8059.79"));
    assert!(!is_version_newer("155.0.8059.79", "155.0.8059.79-2"));
    assert!(is_version_newer("155.0.8059.79-3", "155.0.8059.79-2"));
    assert!(is_version_newer("156.0.7000.1", "155.0.8059.79-3"));
    assert_eq!(
      compare_versions("155.0.8059.79-1", "155.0.8059.79"),
      std::cmp::Ordering::Equal
    );
    // A revision suffix does not move a build below its major version.
    assert_ne!(
      compare_versions("155.0.8059.79-2", "155"),
      std::cmp::Ordering::Less
    );
  }

  #[test]
  fn test_version_parsing() {
    let v1 = VersionComponent::parse("1.2.3");
    assert_eq!(v1.major, 1);
    assert_eq!(v1.minor, 2);
    assert_eq!(v1.patch, 3);

    let v2 = VersionComponent::parse("138.0.7204.50");
    assert_eq!(v2.major, 138);
    assert_eq!(v2.minor, 0);
    assert_eq!(v2.patch, 7204);
    assert_eq!(v2.build, 50);

    let v3 = VersionComponent::parse("137.0b5");
    assert_eq!(v3.major, 137);
    assert_eq!(v3.minor, 0);
    assert_eq!(v3.patch, 0);
  }

  #[test]
  fn test_version_comparison() {
    assert!(VersionComponent::parse("1.2.4") > VersionComponent::parse("1.2.3"));
    assert!(VersionComponent::parse("2.0.0") > VersionComponent::parse("1.9.9"));
    assert!(VersionComponent::parse("138.0.7204.50") > VersionComponent::parse("138.0.7204.49"));
  }
}
