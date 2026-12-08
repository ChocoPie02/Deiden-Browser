//! Fury, the Chromium core that replaces Wayfern and Camoufox (docs/architecture/07-ENGINE-FURY.md).

// The launcher (6.4) and the persona picker (6.7) are the callers; until they
// land, only the tests use this module.
#![allow(dead_code)]

pub mod launch;
pub mod persona;
pub mod release;
