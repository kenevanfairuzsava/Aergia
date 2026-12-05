//! Aergia core: all business logic (automation, scheduling, storage, security)
//! lives here, with no dependency on Tauri or the frontend shell.

pub mod accounts;
pub mod allowlist;
pub mod automation;
pub mod checkin_steps;
pub mod compliance;
pub mod credential;
pub mod db;
pub mod driver;
pub mod export;
pub mod ipc;
pub mod logging;
pub mod login_config;
pub mod profile;
pub mod replay;
pub mod retry_policy;
pub mod runs;
pub mod scheduler;
pub mod schedules;
pub mod selectors;
pub mod sites;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_not_empty() {
        assert!(!version().is_empty());
    }
}
