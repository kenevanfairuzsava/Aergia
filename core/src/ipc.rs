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

/// T26: independent of [`AllowlistEntryView`] -- see
/// `contracts/compliance/v1.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ComplianceFlagView {
    pub site_id: i32,
    pub prohibited: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SetComplianceFlagInput {
    pub site_id: i32,
    pub prohibited: bool,
}

/// T25: a site with no row at all gets `max_retries: 0,
/// retry_delay_seconds: 60` -- see `contracts/retry-policy/v1.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct RetryPolicyView {
    pub site_id: i32,
    pub max_retries: i32,
    pub retry_delay_seconds: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SetRetryPolicyInput {
    pub site_id: i32,
    pub max_retries: i32,
    pub retry_delay_seconds: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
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
    /// The account's site (T27): always resolved by joining `accounts`,
    /// never read from `runs` itself, which doesn't carry it.
    pub site_id: i32,
    pub trigger: String,
    pub status: String,
    pub verified: bool,
    /// The run's own message/evidence (T16's `RunResult::message`, or a
    /// setup/automation error's text) -- `None` only for rows a pre-T18
    /// mock ever produced, never for a real one (T18).
    pub detail: Option<String>,
    /// `runs.started_at`, RFC 3339 text (T27, AC-1: history is shown
    /// reverse-chronologically by this).
    pub started_at: String,
    /// `runs.finished_at` -- `None` while a run is still `'running'`.
    pub finished_at: Option<String>,
}

/// T32: one line of a run's audit trail (T28), read back out of the log
/// file for the Step-by-Step Action Replay view -- see `core::replay`.
/// Never backed by its own table: parsed fresh from the log each time,
/// so it only ever reflects what was actually written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ReplayStepView {
    /// This step's position in the run, starting at 0 -- display order,
    /// not a log line number (rotated files are concatenated first).
    pub seq: i32,
    /// The log line's own timestamp (RFC 3339, as `core::logging` writes it).
    pub timestamp: String,
    /// The tracing level that recorded it: `"INFO"`, `"DEBUG"`, or `"WARN"`.
    pub level: String,
    /// AC-4: true for a `WARN`-level step (a human-verification pause/
    /// timeout, or a check-in the page never confirmed) -- T28 already
    /// chose `warn` for exactly the moments worth flagging here, so this
    /// needs no separate classification of its own.
    pub is_problem: bool,
    /// The step's message, with whatever fields T28 logged inline (e.g.
    /// `"filling login username selector=#username"`) -- shown verbatim
    /// rather than split apart, since it's already the human-readable
    /// line a developer would read straight from the log file.
    pub text: String,
}

/// T22: the outcome of a "test this setup" dry run -- the same
/// `status`/`verified`/`detail` shape [`RunView`] carries, but never
/// backed by a `runs` row (AC-2: a dry run is never written into
/// attendance execution history, so there is no id/account_id/site_id/
/// trigger/started_at/finished_at to report).
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct DryRunResult {
    pub status: String,
    pub verified: bool,
    pub detail: String,
}

/// Payload for the `run_progress` Tauri event (T18, AC-2): emitted once per
/// [`crate::driver::RunPhase`] a triggered run moves through, so the
/// frontend can show live status without polling anything. `phase` is
/// [`crate::driver::phase_label`]'s string ("running", "checking", "paused",
/// or "verified").
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct RunProgressEvent {
    pub account_id: i32,
    pub phase: String,
}

/// Payload for the `schedule_missed` Tauri event (T19, AC-4): emitted once
/// per account per calendar day when the background scheduler finds a
/// schedule whose fire time passed (by more than
/// `crate::scheduler::MISSED_GRACE`) with no run recorded for it -- the app
/// almost certainly wasn't running through it. Never emitted to silently
/// skip a miss, and the miss is never fired late either.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ScheduleMissedEvent {
    pub account_id: i32,
}

/// Payload for the `compliance_reminder` Tauri event (T26, AC-2): emitted
/// by the scheduler when a schedule's fire time comes for a site flagged
/// as prohibiting automation -- instead of ever launching the browser
/// driver for it. Same lightweight shape as [`ScheduleMissedEvent`]: no
/// `runs` row is implied by this event alone.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ComplianceReminderEvent {
    pub account_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SelectorView {
    pub site_id: i32,
    pub kind: String,
    pub selector_value: String,
    pub confirmed_at: Option<String>,
}

/// One step of a site's custom check-in sequence (T21). `Click` ignores
/// `value`; `Fill` requires it -- enforced by [`validate_checkin_steps`],
/// not by the type itself, so the frontend can build a step with a blank
/// value as the user types without fighting a `null` default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
#[serde(rename_all = "snake_case")]
pub enum CheckinStepAction {
    Click,
    Fill,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct CheckinStep {
    pub action: CheckinStepAction,
    pub selector: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct SaveCheckinStepsInput {
    pub site_id: i32,
    pub steps: Vec<CheckinStep>,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct AccountSummary {
    pub id: i32,
    pub site_id: i32,
    pub label: String,
    pub username: String,
}

/// Never logged or printed with its real `secret`: this type's `Debug` impl
/// is hand-written below to redact it, since a derived `Debug` would print
/// the plaintext credential verbatim.
#[derive(Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct CreateAccountInput {
    pub site_id: i32,
    pub label: String,
    pub username: String,
    pub secret: String,
}

impl std::fmt::Debug for CreateAccountInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreateAccountInput")
            .field("site_id", &self.site_id)
            .field("label", &self.label)
            .field("username", &self.username)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct LoginConfigView {
    pub site_id: i32,
    pub account_id: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct ConfigureLoginWorkflowInput {
    pub site_id: i32,
    pub account_id: i32,
}

/// Whether a site's login is ready to run (AC-3 of T11): a configured
/// account that still exists, and every login-related selector (T12)
/// confirmed. `missing` lists each unmet reason in plain language, for the
/// frontend to show as-is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../src/lib/bindings/")]
pub struct LoginReadinessView {
    pub site_id: i32,
    pub ready: bool,
    pub missing: Vec<String>,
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

/// T32: `run_id` is a `runs.id`, so the same positive-id rule applies.
pub fn validate_run_id(run_id: i32) -> Result<(), String> {
    if run_id <= 0 {
        return Err("run_id must be a positive id".into());
    }
    Ok(())
}

pub fn validate_set_allowlist_entry(input: &SetAllowlistEntryInput) -> Result<(), String> {
    validate_site_id(input.site_id)
}

pub fn validate_set_compliance_flag(input: &SetComplianceFlagInput) -> Result<(), String> {
    validate_site_id(input.site_id)
}

pub fn validate_set_retry_policy(input: &SetRetryPolicyInput) -> Result<(), String> {
    validate_site_id(input.site_id)?;
    if input.max_retries < 0 {
        return Err("max_retries must not be negative".into());
    }
    if input.retry_delay_seconds < 0 {
        return Err("retry_delay_seconds must not be negative".into());
    }
    Ok(())
}

/// Never logs `input` itself (it carries a plaintext secret): checks each
/// field individually instead of `{:?}`-formatting the whole struct.
pub fn validate_create_account(input: &CreateAccountInput) -> Result<(), String> {
    validate_site_id(input.site_id)?;
    if input.label.trim().is_empty() {
        return Err("label must not be empty".into());
    }
    if input.username.trim().is_empty() {
        return Err("username must not be empty".into());
    }
    if input.secret.is_empty() {
        return Err("secret must not be empty".into());
    }
    Ok(())
}

pub fn validate_configure_login_workflow(input: &ConfigureLoginWorkflowInput) -> Result<(), String> {
    validate_site_id(input.site_id)?;
    validate_account_id(input.account_id)
}

/// A step list is valid if every `Fill` step names a non-empty `value` and
/// every step names a non-empty `selector` -- a `Click` step's `value`, if
/// any, is simply ignored by the driver, so it isn't checked here. An
/// empty list is always valid (AC-3: it means "no custom sequence").
pub fn validate_checkin_steps(steps: &[CheckinStep]) -> Result<(), String> {
    for (i, step) in steps.iter().enumerate() {
        if step.selector.trim().is_empty() {
            return Err(format!("step {}: selector must not be empty", i + 1));
        }
        if step.action == CheckinStepAction::Fill && step.value.as_deref().unwrap_or("").is_empty() {
            return Err(format!("step {}: a fill step needs a non-empty value", i + 1));
        }
    }
    Ok(())
}

pub fn validate_save_checkin_steps(input: &SaveCheckinStepsInput) -> Result<(), String> {
    validate_site_id(input.site_id)?;
    validate_checkin_steps(&input.steps)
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
    fn configure_login_workflow_rejects_non_positive_ids() {
        let input = ConfigureLoginWorkflowInput {
            site_id: 0,
            account_id: 1,
        };
        assert!(validate_configure_login_workflow(&input).is_err());
    }

    #[test]
    fn configure_login_workflow_accepts_valid_input() {
        let input = ConfigureLoginWorkflowInput {
            site_id: 1,
            account_id: 1,
        };
        assert!(validate_configure_login_workflow(&input).is_ok());
    }

    #[test]
    fn checkin_steps_rejects_a_fill_step_with_no_value() {
        let steps = vec![CheckinStep {
            action: CheckinStepAction::Fill,
            selector: "#amount".into(),
            value: None,
        }];
        assert!(validate_checkin_steps(&steps).is_err());
    }

    #[test]
    fn checkin_steps_rejects_an_empty_selector() {
        let steps = vec![CheckinStep {
            action: CheckinStepAction::Click,
            selector: "   ".into(),
            value: None,
        }];
        assert!(validate_checkin_steps(&steps).is_err());
    }

    #[test]
    fn checkin_steps_accepts_a_click_step_with_no_value() {
        let steps = vec![CheckinStep {
            action: CheckinStepAction::Click,
            selector: "#confirm".into(),
            value: None,
        }];
        assert!(validate_checkin_steps(&steps).is_ok());
    }

    #[test]
    fn checkin_steps_accepts_an_empty_list() {
        assert!(validate_checkin_steps(&[]).is_ok());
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

    #[test]
    fn create_account_rejects_empty_secret() {
        let input = CreateAccountInput {
            site_id: 1,
            label: "Main".into(),
            username: "alice".into(),
            secret: "".into(),
        };
        assert!(validate_create_account(&input).is_err());
    }

    #[test]
    fn create_account_accepts_valid_input() {
        let input = CreateAccountInput {
            site_id: 1,
            label: "Main".into(),
            username: "alice".into(),
            secret: "hunter2".into(),
        };
        assert!(validate_create_account(&input).is_ok());
    }

    #[test]
    fn create_account_input_debug_never_shows_the_plaintext_secret() {
        let input = CreateAccountInput {
            site_id: 1,
            label: "Main".into(),
            username: "alice".into(),
            secret: "super-secret-password".into(),
        };
        let debug_output = format!("{input:?}");
        assert!(!debug_output.contains("super-secret-password"));
        assert!(debug_output.contains("REDACTED"));
    }
}
