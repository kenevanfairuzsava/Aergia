//! Shared payload types and input validation for the Tauri IPC commands.
//!
//! These are the single source of truth for every command's input/output
//! shape (documented in `contracts/ipc/v1.md`): the Rust structs here derive
//! `ts-rs` bindings, so the frontend imports generated TypeScript types
//! instead of hand-duplicating them.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SiteSummary {
    pub id: i32,
    pub name: String,
    pub base_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct AddSiteInput {
    pub name: String,
    pub base_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct AllowlistEntryView {
    pub site_id: i32,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SetAllowlistEntryInput {
    pub site_id: i32,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ScheduleView {
    pub id: i32,
    pub account_id: i32,
    pub time_of_day: String,
    pub timezone: String,
    pub days_of_week: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct CreateScheduleInput {
    pub account_id: i32,
    pub time_of_day: String,
    pub timezone: String,
    pub days_of_week: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct RunView {
    pub id: i32,
    pub account_id: i32,
    pub trigger: String,
    pub status: String,
    pub verified: bool,
}

/// Rejects anything that isn't a plausible `http(s)://` URL. This is not a
/// full validator, only enough to reject obviously-wrong input before it
/// reaches the browser automation layer.
fn looks_like_http_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

fn looks_like_time_of_day(value: &str) -> bool {
    let Some((h, m)) = value.split_once(':') else {
        return false;
    };
    let (Ok(h), Ok(m)) = (h.parse::<u8>(), m.parse::<u8>()) else {
        return false;
    };
    h < 24 && m < 60 && h.to_string().len() <= 2 && m.to_string().len() <= 2
}

pub fn validate_add_site(input: &AddSiteInput) -> Result<(), String> {
    if input.name.trim().is_empty() {
        return Err("name must not be empty".into());
    }
    if !looks_like_http_url(&input.base_url) {
        return Err("base_url must start with http:// or https://".into());
    }
    Ok(())
}

pub fn validate_site_id(site_id: i32) -> Result<(), String> {
    if site_id <= 0 {
        return Err("site_id must be a positive id".into());
    }
    Ok(())
}

pub fn validate_account_id(account_id: i32) -> Result<(), String> {
    if account_id <= 0 {
        return Err("account_id must be a positive id".into());
    }
    Ok(())
}

pub fn validate_set_allowlist_entry(input: &SetAllowlistEntryInput) -> Result<(), String> {
    validate_site_id(input.site_id)
}

pub fn validate_create_schedule(input: &CreateScheduleInput) -> Result<(), String> {
    validate_account_id(input.account_id)?;
    if !looks_like_time_of_day(&input.time_of_day) {
        return Err("time_of_day must look like \"HH:MM\"".into());
    }
    if input.timezone.trim().is_empty() {
        return Err("timezone must not be empty".into());
    }
    if input.days_of_week.trim().is_empty() {
        return Err("days_of_week must not be empty".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_site_rejects_blank_name() {
        let input = AddSiteInput {
            name: "   ".into(),
            base_url: "https://example.com".into(),
        };
        assert!(validate_add_site(&input).is_err());
    }

    #[test]
    fn add_site_rejects_non_http_url() {
        let input = AddSiteInput {
            name: "Example".into(),
            base_url: "ftp://example.com".into(),
        };
        assert!(validate_add_site(&input).is_err());
    }

    #[test]
    fn add_site_accepts_valid_input() {
        let input = AddSiteInput {
            name: "Example".into(),
            base_url: "https://example.com".into(),
        };
        assert!(validate_add_site(&input).is_ok());
    }

    #[test]
    fn allowlist_entry_rejects_non_positive_site_id() {
        let input = SetAllowlistEntryInput {
            site_id: 0,
            enabled: true,
        };
        assert!(validate_set_allowlist_entry(&input).is_err());
    }

    #[test]
    fn create_schedule_rejects_bad_time_of_day() {
        let input = CreateScheduleInput {
            account_id: 1,
            time_of_day: "25:99".into(),
            timezone: "Asia/Jakarta".into(),
            days_of_week: "daily".into(),
        };
        assert!(validate_create_schedule(&input).is_err());
    }

    #[test]
    fn create_schedule_accepts_valid_input() {
        let input = CreateScheduleInput {
            account_id: 1,
            time_of_day: "08:30".into(),
            timezone: "Asia/Jakarta".into(),
            days_of_week: "daily".into(),
        };
        assert!(validate_create_schedule(&input).is_ok());
    }
}
