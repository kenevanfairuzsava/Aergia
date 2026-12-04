# T33 — Full regression & UX QA pass

Date: 2026-12-04. Scope: every must/high-priority feature from the brief
(T01–T20, all already `done`), plus a true multi-profile scenario
(AC-2), using the T20 fake/local test-page approach for every automated
part. No real external site was touched — that's reserved for an
explicitly-permitted manual spot check, which was not requested or
performed in this pass.

## What was exercised, and how

| Brief step | Covered by | Result |
|---|---|---|
| 1. Add an attendance website | `sites::insert_site`, exercised in every test below and in `core/src/sites.rs`'s own tests | pass |
| 2. Configure an authorized account | `accounts::create_account` (DPAPI-encrypted), same | pass |
| 3. Configure login/attendance workflow | `login_config`/`checkin_steps` unit tests (`cargo test --workspace`) | pass |
| 4. Confirm website selectors | `selectors::save_selector`/`get_checkin_steps` unit tests; the interactive click-to-pick UI itself was **not** exercised live — a human-driven picker flow, and this environment's standing note is that GUI automation here is unreliable (foreground-stealing is blocked) | covered at the data layer only, see Not Covered |
| 5. Create attendance schedules | `schedules.rs` unit tests + `profile_isolation.rs`/`full_regression_qa.rs`'s own schedule assertions | pass |
| 6. Run manually or on a schedule | `end_to_end_checkin.rs` (manual, real browser); `run_workflow_with_retry`/`scheduler::decide` unit tests (scheduled) — wall-clock scheduling itself wasn't re-driven live, see Not Covered | pass |
| 7. Pre-run duplicate check | `end_to_end_checkin.rs`'s second run, real browser | pass |
| 8. Perform the check-in action | every real-browser test in both `tests/` files | pass |
| 9. Post-run result verification | `end_to_end_checkin.rs` + this pass's two new human-verification tests, real browser | pass |
| 10. History and logs | `core/tests/profile_isolation.rs` (data layer) + this pass's new multi-profile test (through a real run) | pass |
| Human verification pause (T15) | **New**: `human_verification_pauses_then_resumes_once_it_clears`, `human_verification_that_never_clears_gives_up_without_hanging` — real browser, real DOM element clearing on a timer (or never clearing) | pass |
| Export (T29) | **New**: the multi-profile test's CSV assertion | pass |
| Multi-profile, end to end (AC-2) | **New**: `two_profiles_on_separate_sites_run_independently_and_are_correctly_scoped_in_history_and_export` — two accounts, two sites, two real runs through the same browser, checked against the account-scoped history query (T31) and the CSV export (T29) | pass |

New file: `core/tests/full_regression_qa.rs`, 3 tests, all passing
against a real installed browser (confirmed: no "skipping, no browser
found" message printed). Added alongside the existing
`core/tests/end_to_end_checkin.rs` (T20) and `core/tests/profile_isolation.rs`
(T31), neither of which needed any change.

## Not covered, and why

- **T12's selector-picker UI** (the human-click "confirm this element"
  flow): this environment cannot reliably drive real UI interaction
  (per the project's own standing note — Windows blocks
  foreground-stealing here), and the picker's whole point is a human
  clicking a real element, so it isn't meaningfully fakeable either.
  Covered only at the data layer (`selectors.rs`'s own unit tests
  verifying what gets *saved*, not the picking UX itself).
- **T19's wall-clock scheduling loop** (`run_scheduler_tick`'s
  background `tokio::time::sleep` loop in `src-tauri`): re-driving a
  real wall-clock wait deterministically in a short test isn't
  practical. `scheduler::decide`'s own unit tests (already passing)
  cover the due/missed/already-ran decision logic in isolation, and
  `run_workflow_with_retry` (what `Fire` actually calls) has its own
  passing retry tests from T25 — this pass re-ran both as part of a
  clean `cargo test --workspace` rather than re-deriving new ones.
- **Real external sites**: explicitly out of scope per this task's own
  hint ("reserve real sites for careful, explicitly-permitted manual
  spot checks only"). None were touched; no such manual check was
  requested in this session.

## Defects found

**None in the shipped application.** Two mistakes turned up while
*writing* this pass's new test fixtures, both fixed before this task's
submission, neither indicating an app regression:

1. A `#status` test-page element with no explicit size isn't a
   clickable element to a real browser — the fixture needed the same
   `display:inline-block;width:10px;height:10px;` T20's own fixture
   already uses. Test-authoring mistake, not an app bug.
2. The first draft of the multi-profile test assumed two different
   `127.0.0.1:<port>` origins would get independent browser cookie
   jars. They don't — cookies are scoped by hostname, not port, so a
   cookie set against one port is sent to every other port on the same
   host too. Fixed by using fixtures with no session/cookie state at
   all for that test, since the test is about profile *data* isolation
   (already proven in `profile_isolation.rs`), not session isolation.
   Also not an app bug — the duplicate-check logic itself (T17) that
   this cookie trick simulates was already correctly tested, single-site,
   in T20.

A separate, pre-existing environment quirk (not a defect in this
app's own code) is worth recording: launching more than one real
Chromium process concurrently in this sandbox sometimes failed outright
(`Cdp(LaunchExit(...))`, `Cdp(LaunchIo(...))`) rather than just running
slowly. `full_regression_qa.rs` now serializes its own real-browser
tests with a module-level `std::sync::Mutex` guard so `cargo test`'s
default parallelism doesn't trigger this; `end_to_end_checkin.rs` (one
test, so never contends with itself) needed no change. Confirmed stable
across 3 repeated runs of the new file and 2 repeated full
`cargo test --workspace` runs after the fix.

Per AC-3, since no actual application defect was found, no follow-up
task was filed.

## Full suite result at submission

`cargo build --workspace`: clean.
`cargo test --workspace`: 153 core-lib + 2 `ipc_acl` + 1 `end_to_end_checkin`
+ 3 `full_regression_qa` + 4 `profile_isolation` = 163 tests, all
passing, repeated twice with no flake.
`npm run check`: 3716 files, 0 errors, 0 warnings.
