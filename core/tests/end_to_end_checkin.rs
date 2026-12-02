//! End-to-end integration test (T20) for the full single-site check-in
//! path: add a site, configure its login/selectors, allowlist it, and
//! trigger a run via the exact same `aergia_core::runs::run_workflow` the
//! UI's "Run now" button (T18) and the scheduler (T19) both call --
//! asserting the result the way the real app would see it, never reaching
//! into any module's private internals.
//!
//! Serves its own fixed test page from a tiny hand-rolled HTTP server on
//! an OS-assigned localhost port (AC-1), so the test needs a real
//! installed browser (same as every other real-browser test in this
//! crate) but never a real external website (AC-4) -- it's skipped, not
//! failed, if no browser is found, exactly like `core/src/driver.rs`'s
//! own real-browser tests.
//!
//! This is a `tests/` integration test (its own binary, only the crate's
//! public API visible) rather than a `#[cfg(test)]` module inside
//! `core/src/`, since the point is to exercise the same path a Tauri
//! command would -- through `sites`/`accounts`/`selectors`/`allowlist`/
//! `runs`, never anything crate-private.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use aergia_core::automation::{find_installed_browser, ChromiumoxideDriver};
use aergia_core::db::open_and_migrate;
use aergia_core::{accounts, allowlist, runs, selectors, sites};

/// Starts a tiny HTTP server on an OS-assigned localhost port, serving a
/// fixed login + check-in page forever (until the test process exits).
///
/// The page's "already checked in" state is tracked the way a real
/// session-cookie-backed site might: `#status`'s own click sets a cookie
/// (synchronously, no network round-trip -- avoiding any race with the
/// driver's immediate `read_text` right after) as well as its own text;
/// the server reads that cookie back on the *next* request and serves
/// `#status` pre-filled if it's present, simulating a site that remembers
/// a prior check-in across a fresh page load the way T17's duplicate
/// check expects to observe on a real site.
fn start_test_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("should bind an ephemeral localhost port");
    let port = listener.local_addr().expect("a bound listener should have a local address").port();

    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let already_checked_in = request.contains("checked_in=1");

            let status_html = if already_checked_in {
                "<span id=\"status\">Checked in at 08:00</span>".to_string()
            } else {
                "<span id=\"status\" style=\"display:inline-block;width:10px;height:10px;\" \
                 onclick=\"document.cookie='checked_in=1; path=/'; this.textContent='Checked in at 08:00';\"></span>"
                    .to_string()
            };
            let body = format!(
                "<html><body>\
                 <input id=\"username\" />\
                 <input id=\"password\" type=\"password\" />\
                 <button id=\"submit\">Login</button>\
                 {status_html}\
                 </body></html>"
            );
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });

    format!("http://127.0.0.1:{port}/")
}

#[tokio::test]
async fn full_single_site_checkin_path_logs_in_checks_in_and_detects_a_duplicate() {
    if find_installed_browser().is_none() {
        eprintln!("skipping: no installed Chrome/Edge found in this environment");
        return;
    }

    let base_url = start_test_server();
    let conn = open_and_migrate(":memory:").expect("migration should succeed");

    // The same steps the UI's Sites page drives, against the real core
    // API -- add a site, allowlist it (T09), add an account (T05),
    // confirm its selectors (T12).
    let site = sites::insert_site(&conn, "T20 Test Site", &base_url).expect("inserting the site should succeed");
    allowlist::set_allowlist_entry(&conn, site.id, true).expect("allowlisting should succeed");
    let account = accounts::create_account(&conn, site.id, "Utama", "alice", "hunter2")
        .expect("creating the account should succeed");
    for (kind, value) in [
        ("login_username", "#username"),
        ("login_password", "#password"),
        ("login_submit", "#submit"),
        ("checkin_status", "#status"),
    ] {
        selectors::save_selector(&conn, site.id, kind, value).expect("saving a selector should succeed");
    }

    let mut driver = ChromiumoxideDriver::launch().await.expect("should launch the installed browser");

    // AC-2: a full run logs in, checks in, and reports a verified success.
    let (conn, first_run) =
        runs::run_workflow(conn, &mut driver, account.id, "manual", Duration::from_secs(5), |_phase| {})
            .await
            .expect("run_workflow's own bookkeeping should not fail");

    assert_eq!(first_run.status, "succeeded", "detail: {:?}", first_run.detail);
    assert!(first_run.verified);
    assert_eq!(first_run.trigger, "manual");

    // AC-3: a second run (re-navigating to the same page, which now
    // reports the cookie set by the first run's check-in click) is
    // skipped as a duplicate, not re-attempted or reported as a failure.
    let (_conn, second_run) =
        runs::run_workflow(conn, &mut driver, account.id, "manual", Duration::from_secs(5), |_phase| {})
            .await
            .expect("run_workflow's own bookkeeping should not fail");

    assert_eq!(second_run.status, "skipped_duplicate", "detail: {:?}", second_run.detail);
    assert!(!second_run.verified);
    assert!(
        second_run.detail.as_deref().unwrap_or("").contains("already recorded"),
        "expected the duplicate-check message, got: {:?}",
        second_run.detail
    );
}
