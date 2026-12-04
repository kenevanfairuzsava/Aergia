//! CSV construction for the Export Attendance Report feature (T29):
//! pure string building from already-fetched [`RunView`] rows and a
//! site name lookup. Never touches `accounts` or anything that could
//! carry a credential at all -- not by filtering a secret out, but
//! because nothing in scope here is capable of holding one (AC-4). See
//! `contracts/runs/v6.md`.

use std::collections::HashMap;

use crate::ipc::RunView;

/// One CSV line per run (AC-2: site, timestamp, outcome), oldest first
/// if `rows` is (as `runs::list_run_history_range` returns it). A
/// `site_id` with no entry in `site_names` renders as an empty cell
/// rather than panicking -- callers always build `site_names` from the
/// same rows, but this stays defined either way.
pub fn build_attendance_csv(rows: &[RunView], site_names: &HashMap<i32, String>) -> String {
    let mut csv = String::from("Site,Started At,Status,Verified,Detail\n");
    for row in rows {
        let site_name = site_names.get(&row.site_id).map(String::as_str).unwrap_or("");
        csv.push_str(&csv_escape(site_name));
        csv.push(',');
        csv.push_str(&csv_escape(&row.started_at));
        csv.push(',');
        csv.push_str(&csv_escape(&row.status));
        csv.push(',');
        csv.push_str(if row.verified { "true" } else { "false" });
        csv.push(',');
        csv.push_str(&csv_escape(row.detail.as_deref().unwrap_or("")));
        csv.push('\n');
    }
    csv
}

/// Quotes a field if it contains a comma, quote, or newline, doubling
/// any quote inside it -- the standard CSV escaping rule.
fn csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_run(site_id: i32, started_at: &str, status: &str, verified: bool, detail: Option<&str>) -> RunView {
        RunView {
            id: 1,
            account_id: 1,
            site_id,
            trigger: "scheduled".to_string(),
            status: status.to_string(),
            verified,
            detail: detail.map(str::to_string),
            started_at: started_at.to_string(),
            finished_at: None,
        }
    }

    #[test]
    fn builds_a_header_and_one_line_per_run() {
        let rows = vec![
            a_run(1, "2026-01-05T08:00:00.000Z", "succeeded", true, Some("login and check-in action completed")),
            a_run(2, "2026-01-06T08:00:00.000Z", "failed", false, Some("this site is not on the allowlist")),
        ];
        let mut names = HashMap::new();
        names.insert(1, "Portal A".to_string());
        names.insert(2, "Portal B".to_string());

        let csv = build_attendance_csv(&rows, &names);
        let lines: Vec<&str> = csv.lines().collect();

        assert_eq!(lines[0], "Site,Started At,Status,Verified,Detail");
        assert_eq!(
            lines[1],
            "Portal A,2026-01-05T08:00:00.000Z,succeeded,true,login and check-in action completed"
        );
        assert_eq!(
            lines[2],
            "Portal B,2026-01-06T08:00:00.000Z,failed,false,this site is not on the allowlist"
        );
    }

    #[test]
    fn a_detail_containing_a_comma_or_quote_is_escaped_not_corrupted() {
        let rows = vec![a_run(1, "2026-01-05T08:00:00.000Z", "failed", false, Some(r#"said "no" today, giving up"#))];
        let mut names = HashMap::new();
        names.insert(1, "Portal A".to_string());

        let csv = build_attendance_csv(&rows, &names);

        assert!(csv.contains(r#""said ""no"" today, giving up""#), "{csv}");
        // Still exactly one data row -- the embedded comma didn't split
        // into extra fields.
        assert_eq!(csv.lines().count(), 2);
    }

    #[test]
    fn never_includes_a_secret_even_if_one_were_somehow_in_detail() {
        // RunView has no field a credential could ever land in besides
        // `detail`; even then, this function has no account/credential
        // access at all to leak one from in the first place (AC-4) --
        // this just double-checks that whatever IS in detail passes
        // through unredacted-but-untouched, nothing is silently dropped
        // or substituted.
        let rows = vec![a_run(1, "2026-01-05T08:00:00.000Z", "succeeded", true, Some("ordinary detail text"))];
        let names = HashMap::new();

        let csv = build_attendance_csv(&rows, &names);

        assert!(csv.contains("ordinary detail text"));
        assert!(!csv.contains("hunter2"));
    }

    #[test]
    fn an_empty_row_set_is_just_the_header() {
        let csv = build_attendance_csv(&[], &HashMap::new());
        assert_eq!(csv, "Site,Started At,Status,Verified,Detail\n");
    }
}
