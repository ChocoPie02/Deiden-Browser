pub mod activity;
pub mod clear_on_close;
pub mod encryption;
pub mod fury_migration;
pub mod manager;
pub mod origin;
pub mod password;
pub mod patch;
pub mod portable;
pub mod trash;
pub mod types;

pub use manager::ProfileManager;
pub use types::{BrowserProfile, LaunchOptions};
