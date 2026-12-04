//! Full regression & UX QA pass (T33): exercises paths T20's own
//! end-to-end test doesn't, through the same real-browser-driven,
//! local-fake-test-page approach (never a real external site, per this
//! task's own hint) -- never reaching into any module's private
//! internals, same as `end_to_end_checkin.rs`.
//!
//! What this file adds on top of T20:
//! - human verification (T15): pausing and resuming once it clears, and
//!   pausing and giving up as `AwaitingHuman` without hanging, both
//!   against a real page element (not the `FakeDriver` double
//!   `driver.rs`'s own unit tests use).
//! - a true multi-profile, two-site run (AC-2): two accounts, each on
//!   its own site/local test server, both run for real, then fed
//!   through the account-scoped history query (T31) and the CSV
//!   export (T29) to cover the rest of the brief's user journey in one
//!   pass. (Note: cookies are scoped by hostname, not port, in a real
//!   browser -- "127.0.0.1:A" and "127.0.0.1:B" share a cookie jar --
//!   so these fixtures deliberately carry no session/dedup state at
//!   all, to isolate what this test is actually checking: profile
//!   data isolation, already proven at the data layer by
//!   `profile_isolation.rs`, now proven through a real run too.)
//!
//! What this file deliberately does *not* re-test: T19's scheduling
//! (`scheduler::decide` and `run_workflow_with_retry` have their own
//! passing unit tests; wall-clock scheduling isn't practically
//! re-testable here) and T12's selector-picker UI (a human-click flow;
//! this project's standing note is that GUI automation is unreliable in
//! this environment). See `qa/T33-regression-report.md` for the full
//! picture, including what a clean `cargo test --workspace` already
//! covers for those.
//!
//! Every test here launches a real Chromium process; running several
//! at once in this environment made the launch itself fail or hang
//! intermittently (resource contention, not an application bug -- it
//! reproduced identically against an unmodified `main`). `BROWSER_LOCK`
//! serializes them so `cargo test --workspace`'s default parallelism
//! doesn't launch more than one at a time.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Duration;

use aergia_core::automation::{find_installed_browser, ChromiumoxideDriver};
use aergia_core::db::open_and_migrate;
use aergia_core::export::build_attendance_csv;
use aergia_core::{accounts, allowlist, runs, selectors, sites};

static BROWSER_LOCK: Mutex<()> = Mutex::new(());

/// Like T20's `start_test_server`, but the check-in status element is
/// also the human-verification element (`#human_verification`), shown
/// with `verification_text` for `clears_after` before a client-side
/// timer blanks it -- `None` means it never clears. Login always
/// succeeds immediately; there's no duplicate-check cookie dance here,
/// since that path is already covered by T20.
fn start_human_verification_server(verification_text: &'static str, clears_after: Option<Duration>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("should bind an ephemeral localhost port");
    let port = listener.local_addr().expect("a bound listener should have a local address").port();

    std::thread::spawn(move || {
        let clear_script = match clears_after {
            Some(d) => format!(
                "<script>setTimeout(function(){{document.getElementById('human_verification').textContent='';}}, {});</script>",
                d.as_millis()
            ),
            None => String::new(),
        };
        let body = format!(
            "<html><body>\
             <input id=\"username\" />\
             <input id=\"password\" type=\"password\" />\
             <button id=\"submit\">Login</button>\
             <span id=\"human_verification\">{verification_text}</span>\
             <span id=\"status\" style=\"display:inline-block;width:10px;height:10px;\" \
             onclick=\"this.textContent='Checked in at 08:00';\"></span>\
             {clear_script}\
             </body></html>"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(response.as_bytes());
        }
    });

    format!("http://127.0.0.1:{port}/")
}

/// A minimal always-fresh check-in page (no duplicate-check simulation
/// at all -- T20 already covers that for a single site; this test is
/// about profile isolation across two sites, not dedup). `#status` is
/// given an explicit size, same as T20's own fixture, since a
/// zero-size empty `<span>` isn't clickable as a real element.
fn start_simple_checkin_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("should bind an ephemeral localhost port");
    let port = listener.local_addr().expect("a bound listener should have a local address").port();

    std::thread::spawn(move || {
        let body = "<html><body>\
             <input id=\"username\" />\
             <input id=\"password\" type=\"password\" />\
             <button id=\"submit\">Login</button>\
             <span id=\"status\" style=\"display:inline-block;width:10px;height:10px;\" \
             onclick=\"this.textContent='Checked in at 08:00';\"></span>\
             </body></html>";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(response.as_bytes());
        }
    });

    format!("http://127.0.0.1:{port}/")
}

async fn site_with_login_and_human_verification_selectors(
    conn: &rusqlite::Connection,
    name: &str,
    base_url: &str,
) -> aergia_core::ipc::SiteSummary {
    let site = sites::insert_site(conn, name, base_url).expect("inserting the site should succeed");
    allowlist::set_allowlist_entry(conn, site.id, true).expect("allowlisting should succeed");
    for (kind, value) in [
        ("login_username", "#username"),
        ("login_password", "#password"),
        ("login_submit", "#submit"),
        ("checkin_status", "#status"),
        ("human_verification", "#human_verification"),
    ] {
        selectors::save_selector(conn, site.id, kind, value).expect("saving a selector should succeed");
    }
    site
}

/// T15, AC-1/AC-2: a human-verification step that's showing at first,
/// then clears on its own (e.g. the user solved it, or it was a
/// one-time soft check) -- the run should wait it out and still
/// complete, not give up early just because one was present.
#[tokio::test]
async fn human_verification_pauses_then_resumes_once_it_clears() {
    if find_installed_browser().is_none() {
        eprintln!("skipping: no installed Chrome/Edge found in this environment");
        return;
    }
    let _guard = BROWSER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let base_url = start_human_verification_server("Enter the code we sent you", Some(Duration::from_millis(400)));
    let conn = open_and_migrate(":memory:").expect("migration should succeed");
    let site = site_with_login_and_human_verification_selectors(&conn, "T33 Human Verification (clears)", &base_url).await;
    let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2")
        .expect("creating the account should succeed");

    let mut driver = ChromiumoxideDriver::launch().await.expect("should launch the installed browser");
    let (_conn, run) =
        runs::run_workflow(conn, &mut driver, account.id, "manual", Duration::from_secs(5), |_phase| {})
            .await
            .expect("run_workflow's own bookkeeping should not fail");

    assert_eq!(run.status, "succeeded", "detail: {:?}", run.detail);
    assert!(run.verified);
}

/// T15, AC-3/AC-4: a human-verification step that never clears must
/// give up as `AwaitingHuman` once `human_verification_timeout` elapses
/// -- never hang, and never report success it never saw.
#[tokio::test]
async fn human_verification_that_never_clears_gives_up_without_hanging() {
    if find_installed_browser().is_none() {
        eprintln!("skipping: no installed Chrome/Edge found in this environment");
        return;
    }
    let _guard = BROWSER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let base_url = start_human_verification_server("Enter the code we sent you", None);
    let conn = open_and_migrate(":memory:").expect("migration should succeed");
    let site =
        site_with_login_and_human_verification_selectors(&conn, "T33 Human Verification (never clears)", &base_url)
            .await;
    let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2")
        .expect("creating the account should succeed");

    let mut driver = ChromiumoxideDriver::launch().await.expect("should launch the installed browser");
    let (_conn, result) =
        runs::run_dry_run(conn, &mut driver, account.id, Duration::from_millis(500), |_phase| {}).await;

    assert_eq!(result.status, "awaiting_human", "detail: {}", result.detail);
    assert!(!result.verified);
}

/// AC-2: a true multi-profile run, end to end -- two accounts, each on
/// its own site, both run for real through the same browser, then both
/// the account-scoped history query (T31) and the CSV export (T29) are
/// checked against the real resulting rows.
#[tokio::test]
async fn two_profiles_on_separate_sites_run_independently_and_are_correctly_scoped_in_history_and_export() {
    if find_installed_browser().is_none() {
        eprintln!("skipping: no installed Chrome/Edge found in this environment");
        return;
    }
    let _guard = BROWSER_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let conn = open_and_migrate(":memory:").expect("migration should succeed");

    let base_url_a = start_simple_checkin_server();
    let site_a = sites::insert_site(&conn, "T33 Profile A Site", &base_url_a).expect("inserting site A should succeed");
    allowlist::set_allowlist_entry(&conn, site_a.id, true).expect("allowlisting site A should succeed");
    let alice = accounts::create_account(&conn, site_a.id, "Utama", "alice", "alice-secret")
        .expect("creating alice's account should succeed");

    let base_url_b = start_simple_checkin_server();
    let site_b = sites::insert_site(&conn, "T33 Profile B Site", &base_url_b).expect("inserting site B should succeed");
    allowlist::set_allowlist_entry(&conn, site_b.id, true).expect("allowlisting site B should succeed");
    let bob = accounts::create_account(&conn, site_b.id, "Utama", "bob", "bob-secret")
        .expect("creating bob's account should succeed");

    for site in [&site_a, &site_b] {
        for (kind, value) in [
            ("login_username", "#username"),
            ("login_password", "#password"),
            ("login_submit", "#submit"),
            ("checkin_status", "#status"),
        ] {
            selectors::save_selector(&conn, site.id, kind, value).expect("saving a selector should succeed");
        }
    }

    let mut driver = ChromiumoxideDriver::launch().await.expect("should launch the installed browser");

    let (conn, alice_run) =
        runs::run_workflow(conn, &mut driver, alice.id, "manual", Duration::from_secs(5), |_phase| {})
            .await
            .expect("alice's run_workflow bookkeeping should not fail");
    let (conn, bob_run) =
        runs::run_workflow(conn, &mut driver, bob.id, "manual", Duration::from_secs(5), |_phase| {})
            .await
            .expect("bob's run_workflow bookkeeping should not fail");

    assert_eq!(alice_run.status, "succeeded", "detail: {:?}", alice_run.detail);
    assert!(alice_run.verified);
    assert_eq!(bob_run.status, "succeeded", "detail: {:?}", bob_run.detail);
    assert!(bob_run.verified);

    // T31: querying one profile's history never returns the other's,
    // even with no site filter applied.
    let alice_history = runs::list_run_history_page(&conn, None, Some(alice.id), None, 10, 0).unwrap();
    assert_eq!(alice_history.len(), 1);
    assert_eq!(alice_history[0].account_id, alice.id);
    let bob_history = runs::list_run_history_page(&conn, None, Some(bob.id), None, 10, 0).unwrap();
    assert_eq!(bob_history.len(), 1);
    assert_eq!(bob_history[0].account_id, bob.id);

    // T29: the "all sites" export correctly attributes each real run to
    // its own site, and carries no credential -- just what the two
    // real runs actually produced.
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let all_runs = runs::list_run_history_range(&conn, None, &today, &today).unwrap();
    assert_eq!(all_runs.len(), 2);
    let mut site_names = std::collections::HashMap::new();
    site_names.insert(site_a.id, site_a.name.clone());
    site_names.insert(site_b.id, site_b.name.clone());
    let csv = build_attendance_csv(&all_runs, &site_names);
    assert!(csv.contains("T33 Profile A Site"), "{csv}");
    assert!(csv.contains("T33 Profile B Site"), "{csv}");
    assert!(!csv.contains("alice-secret"));
    assert!(!csv.contains("bob-secret"));
}
