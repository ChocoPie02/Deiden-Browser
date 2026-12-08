//! Fury, the Chromium core that replaces Wayfern and Camoufox (docs/architecture/07-ENGINE-FURY.md).

pub mod install;
pub mod launch;
pub mod manager;
// The persona picker (6.7) and the core download (6.4c) are their other
// callers; until they land, parts are used by the launcher and the tests only.
#[allow(dead_code)]
pub mod persona;
#[allow(dead_code)]
pub mod release;
