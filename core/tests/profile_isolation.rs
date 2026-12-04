//! Per-Profile Data Isolation (T31): proves zero cross-contamination
//! between two profiles through the public core API, the way a Tauri
//! command would see it -- never reaching into any module's private
//! internals.
//!
//! The subtle case is two profiles sharing one *site* (T30's own
//! example of why "site" and "profile" are not the same thing): a
//! query scoped only by `site_id` cannot tell them apart, so this file
//! deliberately puts both profiles on the same site throughout, rather
//! than on separate sites where isolation would hold almost by
//! accident. See `contracts/profile/v2.md` for the isolation boundaries
//! this asserts (what's profile-scoped vs. legitimately site-scoped).

use aergia_core::db::open_and_migrate;
use aergia_core::{accounts, allowlist, runs, schedules, sites};

struct TwoProfiles {
    conn: rusqlite::Connection,
    site_id: i32,
    alice: i32,
    bob: i32,
}

fn two_profiles_on_one_site() -> TwoProfiles {
    let conn = open_and_migrate(":memory:").expect("migration should succeed");
    let site = sites::insert_site(&conn, "Contoh", "https://example.com").unwrap();
    allowlist::set_allowlist_entry(&conn, site.id, true).unwrap();
    let alice = accounts::create_account(&conn, site.id, "Utama", "alice", "alice-secret-9f3c").unwrap().id;
    let bob = accounts::create_account(&conn, site.id, "Kedua", "bob", "bob-secret-7a21").unwrap().id;
    TwoProfiles { conn, site_id: site.id, alice, bob }
}

/// AC-2/AC-4: querying one profile's credentials never returns, nor is
/// ever confusable with, the other's -- even though DPAPI's own
/// encryption is keyed by Windows user/machine, not by profile, so the
/// scoping here is entirely accounts.rs's `WHERE id = ?1` doing its job.
#[test]
fn credentials_never_cross_between_two_profiles_on_the_same_site() {
    let p = two_profiles_on_one_site();

    let (alice_username, alice_secret) = accounts::get_account_credentials(&p.conn, p.alice).unwrap();
    let (bob_username, bob_secret) = accounts::get_account_credentials(&p.conn, p.bob).unwrap();

    assert_eq!(alice_username, "alice");
    assert_eq!(alice_secret, "alice-secret-9f3c");
    assert_eq!(bob_username, "bob");
    assert_eq!(bob_secret, "bob-secret-7a21");
    assert_ne!(alice_secret, bob_secret);
}

/// AC-1/AC-2: a schedule created for one profile never appears in the
/// other's schedule list.
#[test]
fn schedules_never_cross_between_two_profiles_on_the_same_site() {
    let p = two_profiles_on_one_site();
    schedules::create_schedule(&p.conn, p.alice, "08:00", "UTC", "1,2,3,4,5").unwrap();

    let alice_schedules = schedules::list_schedules(&p.conn, p.alice).unwrap();
    let bob_schedules = schedules::list_schedules(&p.conn, p.bob).unwrap();

    assert_eq!(alice_schedules.len(), 1);
    assert_eq!(bob_schedules.len(), 0);
}

/// AC-1/AC-2: this is the one `site_id` alone gets wrong -- both
/// profiles' runs sit under the very same `site_id`, so only an
/// `account_id` filter (T31's fix to `list_run_history_page`) can tell
/// "my profile's history" apart from "my site-mate's history."
#[test]
fn history_never_crosses_between_two_profiles_on_the_same_site() {
    let p = two_profiles_on_one_site();
    runs::record_compliance_block(&p.conn, p.alice, "manual").unwrap();
    runs::record_compliance_block(&p.conn, p.bob, "manual").unwrap();
    runs::record_compliance_block(&p.conn, p.bob, "manual").unwrap();

    let alice_history = runs::list_run_history_page(&p.conn, None, Some(p.alice), None, 10, 0).unwrap();
    let bob_history = runs::list_run_history_page(&p.conn, None, Some(p.bob), None, 10, 0).unwrap();

    assert_eq!(alice_history.len(), 1);
    assert!(alice_history.iter().all(|r| r.account_id == p.alice));
    assert_eq!(bob_history.len(), 2);
    assert!(bob_history.iter().all(|r| r.account_id == p.bob));

    // Scoping by site_id alone (T31's "before" behavior) would have
    // returned all 3 rows for either profile -- confirming the bug this
    // task fixes actually existed, not just that the fix works.
    let site_scoped_only = runs::list_run_history_page(&p.conn, Some(p.site_id), None, None, 10, 0).unwrap();
    assert_eq!(site_scoped_only.len(), 3);
}

/// AC-3: deleting one profile removes only its own credentials,
/// schedules, and history -- its site-mate, and the site itself, are
/// untouched.
#[test]
fn deleting_one_profile_leaves_its_site_mate_fully_intact() {
    let p = two_profiles_on_one_site();
    schedules::create_schedule(&p.conn, p.alice, "08:00", "UTC", "1,2,3,4,5").unwrap();
    schedules::create_schedule(&p.conn, p.bob, "09:00", "UTC", "1,2,3,4,5").unwrap();
    runs::record_compliance_block(&p.conn, p.alice, "manual").unwrap();
    runs::record_compliance_block(&p.conn, p.bob, "manual").unwrap();

    accounts::delete_account(&p.conn, p.alice).unwrap();

    // Alice is gone, credentials included.
    assert!(accounts::get_account(&p.conn, p.alice).unwrap().is_none());
    assert!(matches!(
        accounts::get_account_credentials(&p.conn, p.alice).unwrap_err(),
        accounts::AccountsError::NotFound
    ));
    assert_eq!(schedules::list_schedules(&p.conn, p.alice).unwrap().len(), 0);
    assert_eq!(runs::list_run_history_page(&p.conn, None, Some(p.alice), None, 10, 0).unwrap().len(), 0);

    // Bob, sharing the same site, is completely unaffected.
    let (bob_username, bob_secret) = accounts::get_account_credentials(&p.conn, p.bob).unwrap();
    assert_eq!(bob_username, "bob");
    assert_eq!(bob_secret, "bob-secret-7a21");
    assert_eq!(schedules::list_schedules(&p.conn, p.bob).unwrap().len(), 1);
    assert_eq!(runs::list_run_history_page(&p.conn, None, Some(p.bob), None, 10, 0).unwrap().len(), 1);

    // The site itself (and whatever it owns at the site level, e.g. the
    // allowlist entry) survives -- deleting a profile is not deleting
    // a site.
    assert!(sites::get_site(&p.conn, p.site_id).unwrap().is_some());
    assert!(allowlist::is_allowed(&p.conn, p.site_id).unwrap());
}
