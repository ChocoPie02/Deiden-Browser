//! The Fury core release Deiden is pinned to.
//!
//! One version, one hash per asset. A downloaded archive that does not hash to
//! the pinned value is refused: the core is the fingerprint, and an unexpected
//! build is an unexpected fingerprint. Hashes were measured against the
//! release's own `SHA256SUMS` on the 6.0 spike (docs/architecture/07-ENGINE-FURY.md §8.2).

use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;

pub const FURY_VERSION: &str = "0.8.6";
pub const FURY_CHROMIUM_VERSION: &str = "158.0.8127.89";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedAsset {
  pub name: &'static str,
  pub sha256: &'static str,
}

/// The core archive for this platform, if Deiden has pinned one for it.
/// Linux is not a Fury target (K1); Fury publishes no Intel macOS core.
pub fn pinned_core() -> Option<PinnedAsset> {
  core_for(std::env::consts::OS, std::env::consts::ARCH)
}

fn core_for(os: &str, arch: &str) -> Option<PinnedAsset> {
  match (os, arch) {
    ("windows", "x86_64") => Some(PinnedAsset {
      name: "fury-core-0.8.6-windows-x64.tar.xz",
      sha256: "6eab662151715475508bf3f1f2287aa1d0d7cafaa6bee2cd2b6efde9beb95652",
    }),
    ("macos", "aarch64") => Some(PinnedAsset {
      name: "fury-core-0.8.6-macos-arm64.tar.xz",
      sha256: "39cc432f9c98bc903b9634fcc169502155873f26d325e9d28265059dccfbbb28",
    }),
    _ => None,
  }
}

/// Where the release publishes `asset`.
pub fn download_url(asset: &PinnedAsset) -> String {
  format!(
    "https://github.com/furyteamtop/fury-antidetect-browser/releases/download/v{FURY_VERSION}/{}",
    asset.name
  )
}

/// The pinned core for this platform when `version` is the pinned one,
/// otherwise the `FURY_VERSION_NOT_PINNED` error code.
pub fn pinned_core_for_version(version: &str) -> Result<PinnedAsset, String> {
  match pinned_core() {
    Some(asset) if version == FURY_VERSION => Ok(asset),
    _ => Err(
      serde_json::json!({
        "code": "FURY_VERSION_NOT_PINNED",
        "params": { "requested": version, "pinned": FURY_VERSION }
      })
      .to_string(),
    ),
  }
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
  let mut file = std::fs::File::open(path)?;
  let mut hasher = Sha256::new();
  let mut buf = vec![0u8; 1 << 16];
  loop {
    let n = file.read(&mut buf)?;
    if n == 0 {
      break;
    }
    hasher.update(&buf[..n]);
  }
  Ok(
    hasher
      .finalize()
      .iter()
      .map(|b| format!("{b:02x}"))
      .collect(),
  )
}

/// Ok when the file hashes to the pinned value, otherwise the
/// `FURY_CORE_CHECKSUM_MISMATCH` error code.
pub fn verify(path: &Path, asset: &PinnedAsset) -> Result<(), String> {
  let actual = sha256_file(path).map_err(|e| e.to_string())?;
  if actual.eq_ignore_ascii_case(asset.sha256) {
    Ok(())
  } else {
    Err(
      serde_json::json!({
        "code": "FURY_CORE_CHECKSUM_MISMATCH",
        "params": { "asset": asset.name }
      })
      .to_string(),
    )
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn windows_core_is_pinned_and_linux_is_not() {
    let win = core_for("windows", "x86_64").unwrap();
    assert!(win.name.contains(FURY_VERSION));
    assert_eq!(win.sha256.len(), 64);
    assert!(core_for("linux", "x86_64").is_none());
    assert!(core_for("macos", "x86_64").is_none());
    let mac = core_for("macos", "aarch64").unwrap();
    assert_eq!(
      download_url(&mac),
      "https://github.com/furyteamtop/fury-antidetect-browser/releases/download/v0.8.6/fury-core-0.8.6-macos-arm64.tar.xz"
    );
  }

  #[test]
  fn only_the_pinned_version_resolves() {
    let err = pinned_core_for_version("0.8.5").unwrap_err();
    assert!(err.contains("FURY_VERSION_NOT_PINNED"));
    assert_eq!(pinned_core_for_version(FURY_VERSION).ok(), pinned_core());
  }

  #[test]
  fn verify_accepts_the_pinned_hash_and_refuses_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.tar.xz");
    std::fs::write(&path, b"abc").unwrap();
    let good = PinnedAsset {
      name: "core",
      sha256: "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
    };
    assert!(verify(&path, &good).is_ok());
    let bad = PinnedAsset {
      name: "core",
      sha256: "0000000000000000000000000000000000000000000000000000000000000000",
    };
    assert!(verify(&path, &bad)
      .unwrap_err()
      .contains("FURY_CORE_CHECKSUM_MISMATCH"));
  }
}
