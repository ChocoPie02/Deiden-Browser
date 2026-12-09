//! Fury, the Chromium core that replaces Wayfern and Camoufox (docs/architecture/07-ENGINE-FURY.md).

pub mod install;
pub mod launch;
pub mod manager;
// The persona picker (6.7) is their other caller; until it lands, parts are
// used by the launcher, the downloader and the tests only.
#[allow(dead_code)]
pub mod persona;
#[allow(dead_code)]
pub mod release;
