//! Step-by-Step Action Replay (T32): turns the audit trail T28 already
//! writes into tracing's log file back into an ordered, structured
//! sequence of steps for one run, so a debugging view can show "exactly
//! where a failed setup went wrong" without ever touching the live
//! website again.
//!
//! There is no separate `run_steps` table -- T28 deliberately only added
//! tracing events, not a new schema (`contracts/runs/v3.md`,
//! `contracts/browser-driver/v8.md`). This reads the same rotating log
//! file [`crate::logging::log_directory`] already writes, rather than
//! adding a second write path (a new DB table, or a second `tracing`
//! `Layer`) that T28's existing instrumentation would have to be
//! threaded through.
//!
//! `core::logging::init_logging_in` builds its layers with
//! `.with_target(false)`, so one line of the log this parses looks like:
//!
//! ```text
//! 2026-12-04T16:02:16.576644Z  INFO run_workflow{account_id=1 trigger="manual" run_id=1}: navigating to site url=https://example.com
//! ```
//!
//! `<RFC3339 timestamp>  <LEVEL> <span name>{<span fields>}: <message and
//! inline event fields>`. Every event inside `runs::run_workflow`/
//! `run_workflow_with_retry` carries the same `run_id=<n>` span field
//! (T28), which is what lets [`parse_run_steps`] pick exactly one run's
//! lines out of a log file shared by every run and every site.

use std::fs;
use std::io;
use std::path::Path;

use crate::ipc::ReplayStepView;

/// One log line's parsed shape, before deciding whether it belongs to
/// the run being replayed.
struct ParsedLine<'a> {
    timestamp: &'a str,
    level: &'a str,
    span_fields: &'a str,
    rest: &'a str,
}

/// Splits one log line into its timestamp, level, span `{...}` fields,
/// and the message+fields after it -- `None` for a line with no
/// `name{...}:` span prefix at all (e.g. `run_dry_run`'s un-instrumented
/// events), since those were never tagged with any `run_id` and can't
/// belong to any run's replay.
fn parse_line(line: &str) -> Option<ParsedLine<'_>> {
    let mut words = line.split_whitespace();
    let timestamp = words.next()?;
    let level = words.next()?;

    // Find where `level` ends in the *original* line rather than
    // rebuilding from split_whitespace() tokens: that would collapse
    // runs of spaces, mangling values like `status_text=Checked in at
    // 08:01` (T28 logs that one with Display, not Debug, formatting, so
    // it's never quoted and its spaces are significant).
    let after_timestamp = &line[timestamp.len()..];
    let level_offset = after_timestamp.find(level)?;
    let after_level = after_timestamp[level_offset + level.len()..].trim_start();

    let open = after_level.find('{')?;
    let close = after_level[open..].find('}').map(|i| i + open)?;
    let span_fields = &after_level[open + 1..close];
    let rest = after_level[close + 1..].strip_prefix(':')?.trim_start();

    Some(ParsedLine { timestamp, level: level.trim(), span_fields, rest })
}

/// Whether a span's `{...}` contents name this exact `run_id` -- matched
/// as a whole `run_id=<n>` token, never a substring, so run 1 never
/// matches run 15 (or run 1 matching inside a longer-lived field value).
fn span_has_run_id(span_fields: &str, run_id: i32) -> bool {
    let needle = format!("run_id={run_id}");
    span_fields.split_whitespace().any(|tok| tok == needle)
}

/// `with_span_events(FmtSpan::CLOSE)` (`core::logging`) makes every
/// instrumented span log one extra bookkeeping line when it closes --
/// useful for seeing a call's total duration in the real log, but not a
/// step anyone performed. `time.busy`/`time.idle` are the pair tracing
/// itself always attaches to that synthetic event, and no step this
/// module logs anywhere else ever uses either field name.
fn is_span_close_bookkeeping(rest: &str) -> bool {
    rest.contains("time.busy=") && rest.contains("time.idle=")
}

/// A step's tracing `level` alone is enough for AC-4: every `warn` T28
/// emits already means "this step didn't go as expected" (a human-
/// verification pause/timeout, or a check-in the page never confirmed) --
/// see `contracts/browser-driver/v8.md`. `ERROR` would mean the same, were
/// it ever used.
fn is_problem_level(level: &str) -> bool {
    matches!(level, "WARN" | "ERROR")
}

/// Parses `log_text` (one log file's full contents) into every step that
/// belongs to `run_id`, in the order they appear in the text. Pure and
/// filesystem-free so it's directly unit-testable against recorded
/// sample output -- [`read_run_steps`] is the only caller that touches a
/// real file.
pub fn parse_run_steps(log_text: &str, run_id: i32) -> Vec<ReplayStepView> {
    log_text
        .lines()
        .filter_map(parse_line)
        .filter(|parsed| span_has_run_id(parsed.span_fields, run_id))
        .filter(|parsed| !is_span_close_bookkeeping(parsed.rest))
        .enumerate()
        .map(|(seq, parsed)| ReplayStepView {
            seq: seq as i32,
            timestamp: parsed.timestamp.to_string(),
            level: parsed.level.to_string(),
            is_problem: is_problem_level(parsed.level),
            text: parsed.rest.to_string(),
        })
        .collect()
}

#[derive(Debug)]
pub enum ReplayError {
    Io(io::Error),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplayError::Io(e) => write!(f, "could not read the log directory: {e}"),
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<io::Error> for ReplayError {
    fn from(e: io::Error) -> Self {
        ReplayError::Io(e)
    }
}

/// Reads every `aergia.log*` file under `log_dir` (the daily rotation
/// means a run spanning midnight, or an older run, can be split across
/// more than one file -- a file's own name says nothing about which runs
/// are inside it, so every one has to be checked), parses out `run_id`'s
/// steps from each, and returns them in timestamp order with `seq`
/// renumbered across the combined result.
pub fn read_run_steps(log_dir: &Path, run_id: i32) -> Result<Vec<ReplayStepView>, ReplayError> {
    let entries = match fs::read_dir(log_dir) {
        Ok(entries) => entries,
        // No log directory at all yet (a fresh install that never ran a
        // check-in): no steps, not an error.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };

    let mut steps = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("aergia.log") {
            continue;
        }
        let text = fs::read_to_string(entry.path())?;
        steps.extend(parse_run_steps(&text, run_id));
    }
    steps.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    for (seq, step) in steps.iter_mut().enumerate() {
        step.seq = seq as i32;
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = concat!(
        "2026-12-04T16:02:16.576608Z  INFO run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: run started\n",
        "2026-12-04T16:02:16.576644Z  INFO run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: navigating to site url=https://example.com\n",
        "2026-12-04T16:02:16.576698Z  INFO run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: performing check-in action: default click (no custom steps saved) selector=#status\n",
        "2026-12-04T16:02:16.576723Z DEBUG run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: read checkin_status after acting status_text=Checked in at 08:01\n",
        "2026-12-04T16:02:16.576834Z  INFO run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: run finished status=\"succeeded\" verified=true\n",
        "2026-12-04T16:02:16.576927Z  INFO run_workflow{account_id=1 trigger=\"manual\" human_verification_timeout=1s run_id=1}: close time.busy=1.38ms time.idle=63.9µs\n",
        "2026-12-04T16:03:00.000000Z  INFO run_workflow{account_id=2 trigger=\"manual\" run_id=2}: navigating to site url=https://other.example.com\n",
    );

    #[test]
    fn extracts_only_this_runs_steps_in_order_and_skips_the_span_close_line() {
        let steps = parse_run_steps(SAMPLE, 1);
        assert_eq!(steps.len(), 5, "the run_id=2 line and the close bookkeeping line must both be excluded");
        assert_eq!(steps[0].text, "run started");
        assert_eq!(steps[1].text, "navigating to site url=https://example.com");
        assert_eq!(
            steps[2].text,
            "performing check-in action: default click (no custom steps saved) selector=#status"
        );
        assert_eq!(steps.last().unwrap().text, "run finished status=\"succeeded\" verified=true");
        for (i, s) in steps.iter().enumerate() {
            assert_eq!(s.seq, i as i32, "seq must be a contiguous display order");
        }
    }

    #[test]
    fn never_matches_a_run_id_that_is_only_a_substring() {
        // run_id=1 must never match the run_id=2 line, nor a hypothetical
        // run_id=11 against this sample's run_id=1 line.
        assert!(parse_run_steps(SAMPLE, 11).is_empty());
        assert!(parse_run_steps(SAMPLE, 21).is_empty());
    }

    #[test]
    fn flags_warn_level_lines_as_problems_and_leaves_info_debug_alone() {
        let text = concat!(
            "2026-12-04T16:00:00.000000Z  WARN run_workflow{run_id=5}: human verification did not clear before the timeout; giving up as AwaitingHuman\n",
            "2026-12-04T16:00:00.000001Z  INFO run_workflow{run_id=5}: run started\n",
        );
        let steps = parse_run_steps(text, 5);
        assert_eq!(steps.len(), 2);
        assert!(steps[0].is_problem);
        assert!(!steps[1].is_problem);
    }

    #[test]
    fn a_line_with_no_span_at_all_is_ignored_not_mismatched() {
        // e.g. run_dry_run's un-instrumented events -- never tagged with
        // any run_id, so they must never show up in any run's replay.
        let text = "2026-12-04T16:00:00.000000Z  INFO dry run started account_id=1\n";
        assert!(parse_run_steps(text, 1).is_empty());
    }

    #[test]
    fn an_empty_log_yields_no_steps() {
        assert!(parse_run_steps("", 1).is_empty());
    }

    #[test]
    fn reads_steps_from_a_real_log_file_on_disk_across_rotated_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("aergia.log.2026-12-03"),
            "2026-12-03T23:59:00.000000Z  INFO run_workflow{run_id=7}: run started\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("aergia.log.2026-12-04"),
            "2026-12-04T00:00:01.000000Z  INFO run_workflow{run_id=7}: run finished status=\"succeeded\" verified=true\n",
        )
        .unwrap();
        fs::write(dir.path().join("not-a-log.txt"), "run_id=7 should never be read\n").unwrap();

        let steps = read_run_steps(dir.path(), 7).unwrap();
        assert_eq!(steps.len(), 2, "both rotated files must be read");
        assert_eq!(steps[0].text, "run started");
        assert_eq!(steps[1].text, "run finished status=\"succeeded\" verified=true");
        assert_eq!(steps[0].seq, 0);
        assert_eq!(steps[1].seq, 1);
    }

    #[test]
    fn a_missing_log_directory_yields_no_steps_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        assert_eq!(read_run_steps(&missing, 1).unwrap(), Vec::new());
    }

    #[test]
    fn a_different_runs_log_lines_never_leak_into_this_runs_steps() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("aergia.log.2026-12-04"), SAMPLE).unwrap();

        let steps = read_run_steps(dir.path(), 2).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].text, "navigating to site url=https://other.example.com");
    }
}
