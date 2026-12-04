//! Account persistence against T02's `accounts` table, wiring T04's DPAPI
//! wrapper into the write/read path: a secret is encrypted before the
//! `INSERT` and only ever decrypted back into memory, never logged or
//! written out again as plaintext.

use rusqlite::{Connection, OptionalExtension, params};

use crate::credential::{CredentialError, decrypt_credential, encrypt_credential};
use crate::ipc::AccountSummary;

#[derive(Debug)]
pub enum AccountsError {
    Db(rusqlite::Error),
    Credential(CredentialError),
    NotFound,
}

impl std::fmt::Display for AccountsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AccountsError::Db(e) => write!(f, "database error: {e}"),
            AccountsError::Credential(e) => write!(f, "credential error: {e}"),
            AccountsError::NotFound => write!(f, "account not found"),
        }
    }
}

impl std::error::Error for AccountsError {}

impl From<rusqlite::Error> for AccountsError {
    fn from(e: rusqlite::Error) -> Self {
        AccountsError::Db(e)
    }
}

impl From<CredentialError> for AccountsError {
    fn from(e: CredentialError) -> Self {
        AccountsError::Credential(e)
    }
}

/// Encrypts `secret` with DPAPI (T04) and stores it; the plaintext never
/// touches SQLite or a log line.
pub fn create_account(
    conn: &Connection,
    site_id: i32,
    label: &str,
    username: &str,
    secret: &str,
) -> Result<AccountSummary, AccountsError> {
    let encrypted_secret = encrypt_credential(secret)?;
    conn.execute(
        "INSERT INTO accounts (site_id, label, username, encrypted_secret) VALUES (?1, ?2, ?3, ?4)",
        params![site_id, label, username, encrypted_secret],
    )?;
    let id = conn.last_insert_rowid() as i32;
    Ok(AccountSummary {
        id,
        site_id,
        label: label.to_string(),
        username: username.to_string(),
    })
}

/// Lists accounts for a site. Never selects `encrypted_secret`: the secret
/// is only ever read via [`get_account_credentials`], for the automation
/// path, not for display.
pub fn list_accounts(conn: &Connection, site_id: i32) -> Result<Vec<AccountSummary>, AccountsError> {
    let mut stmt =
        conn.prepare("SELECT id, site_id, label, username FROM accounts WHERE site_id = ?1 ORDER BY id")?;
    let rows = stmt.query_map(params![site_id], |row| {
        Ok(AccountSummary {
            id: row.get(0)?,
            site_id: row.get(1)?,
            label: row.get(2)?,
            username: row.get(3)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AccountsError::from)
}

/// Every account across every site (T30): the profile picker's source
/// list, since a profile is just an account -- never selects
/// `encrypted_secret`, same as [`list_accounts`].
pub fn list_all_accounts(conn: &Connection) -> Result<Vec<AccountSummary>, AccountsError> {
    let mut stmt = conn.prepare("SELECT id, site_id, label, username FROM accounts ORDER BY site_id, id")?;
    let rows = stmt.query_map([], |row| {
        Ok(AccountSummary {
            id: row.get(0)?,
            site_id: row.get(1)?,
            label: row.get(2)?,
            username: row.get(3)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(AccountsError::from)
}

/// Looks up one account (never its secret) by id, e.g. to resolve the
/// `site_id` an automation run needs before it can look up selectors.
pub fn get_account(conn: &Connection, account_id: i32) -> Result<Option<AccountSummary>, AccountsError> {
    conn.query_row(
        "SELECT id, site_id, label, username FROM accounts WHERE id = ?1",
        params![account_id],
        |row| {
            Ok(AccountSummary {
                id: row.get(0)?,
                site_id: row.get(1)?,
                label: row.get(2)?,
                username: row.get(3)?,
            })
        },
    )
    .optional()
    .map_err(AccountsError::from)
}

/// Decrypts and returns `(username, secret)` for one automation run.
///
/// Callers must keep the returned secret in a short-lived variable inside
/// the automation call path and must not cache or log it; it is not exposed
/// over IPC to the frontend for this reason.
pub fn get_account_credentials(conn: &Connection, account_id: i32) -> Result<(String, String), AccountsError> {
    let row: Option<(String, Vec<u8>)> = conn
        .query_row(
            "SELECT username, encrypted_secret FROM accounts WHERE id = ?1",
            params![account_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (username, encrypted_secret) = row.ok_or(AccountsError::NotFound)?;
    let secret = decrypt_credential(&encrypted_secret)?;
    Ok((username, secret))
}

/// Deletes one profile (T31, AC-3): only `account_id`'s own row, which
/// -- via the schema's existing `ON DELETE CASCADE` on
/// `schedules.account_id`/`runs.account_id` (and `ON DELETE SET NULL`
/// on `app_state.active_account_id`) -- takes just that profile's own
/// schedules, history, and "currently active" status with it. Never
/// touches `selectors`/`login_config`/`checkin_steps`/`allowlist_entries`
/// /`compliance_flags`/`retry_policies`: those are keyed by `site_id`,
/// shared by every profile at that site, not this profile's to delete.
/// Nor does it touch any other account at the same site.
pub fn delete_account(conn: &Connection, account_id: i32) -> Result<(), AccountsError> {
    conn.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_and_migrate;
    use crate::sites::{delete_site, insert_site};

    fn test_conn() -> Connection {
        open_and_migrate(":memory:").expect("migration should succeed")
    }

    fn a_site(conn: &Connection) -> i32 {
        insert_site(conn, "Contoh", "https://example.com").unwrap().id
    }

    #[test]
    fn creating_and_reading_an_account_never_logs_the_plaintext_secret() {
        use std::io;
        use std::sync::{Arc, Mutex};
        use tracing_subscriber::fmt::MakeWriter;

        #[derive(Clone, Default)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);

        impl io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        impl<'a> MakeWriter<'a> for SharedBuf {
            type Writer = SharedBuf;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let buf = SharedBuf::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();

        const SECRET: &str = "a-very-specific-plaintext-marker-9f3c";
        let conn = test_conn();
        let site_id = a_site(&conn);

        tracing::subscriber::with_default(subscriber, || {
            let account = create_account(&conn, site_id, "Utama", "alice", SECRET).unwrap();
            let _ = get_account_credentials(&conn, account.id).unwrap();
        });

        let captured = String::from_utf8_lossy(&buf.0.lock().unwrap()).to_string();
        assert!(
            !captured.contains(SECRET),
            "a log line captured the plaintext secret: {captured}"
        );
    }

    #[test]
    fn get_account_resolves_site_id_without_the_secret() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account = create_account(&conn, site_id, "Utama", "alice", "hunter2-correct").unwrap();

        let found = get_account(&conn, account.id).unwrap().expect("account should exist");
        assert_eq!(found.site_id, site_id);
        assert_eq!(found.username, "alice");
        assert!(get_account(&conn, account.id + 999).unwrap().is_none());
    }

    #[test]
    fn credentials_round_trip_through_storage() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account = create_account(&conn, site_id, "Utama", "alice", "hunter2-correct").unwrap();

        let (username, secret) = get_account_credentials(&conn, account.id).unwrap();
        assert_eq!(username, "alice");
        assert_eq!(secret, "hunter2-correct");
    }

    #[test]
    fn stored_secret_is_never_plaintext_in_the_database() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        create_account(&conn, site_id, "Utama", "alice", "hunter2-correct").unwrap();

        let blob: Vec<u8> = conn
            .query_row("SELECT encrypted_secret FROM accounts LIMIT 1", [], |row| row.get(0))
            .unwrap();
        let as_text = String::from_utf8_lossy(&blob);
        assert!(!as_text.contains("hunter2-correct"));
    }

    #[test]
    fn list_accounts_never_returns_the_secret_column() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        create_account(&conn, site_id, "Utama", "alice", "hunter2-correct").unwrap();

        let accounts = list_accounts(&conn, site_id).unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].username, "alice");
        // AccountSummary has no secret field at all -- this is a compile-time
        // guarantee, not just a runtime check.
    }

    #[test]
    fn list_all_accounts_spans_every_site() {
        let conn = test_conn();
        let site_a = a_site(&conn);
        let site_b = crate::sites::insert_site(&conn, "Lainnya", "https://lainnya.example.com").unwrap().id;
        create_account(&conn, site_a, "Utama", "alice", "hunter2-correct").unwrap();
        create_account(&conn, site_b, "Utama", "bob", "hunter2-correct").unwrap();

        let all = list_all_accounts(&conn).unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().any(|a| a.site_id == site_a && a.username == "alice"));
        assert!(all.iter().any(|a| a.site_id == site_b && a.username == "bob"));
    }

    #[test]
    fn deleting_a_site_cascades_to_its_accounts_and_credentials() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let account = create_account(&conn, site_id, "Utama", "alice", "hunter2-correct").unwrap();

        delete_site(&conn, site_id).unwrap();

        let err = get_account_credentials(&conn, account.id).unwrap_err();
        assert!(matches!(err, AccountsError::NotFound));

        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM accounts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0, "the account row should be gone, not just unreadable");
    }

    /// T31, AC-3: deleting one profile must never touch a sibling
    /// profile at the same site.
    #[test]
    fn deleting_a_profile_leaves_a_sibling_profile_at_the_same_site_untouched() {
        let conn = test_conn();
        let site_id = a_site(&conn);
        let alice = create_account(&conn, site_id, "Utama", "alice", "alice-secret").unwrap();
        let bob = create_account(&conn, site_id, "Kedua", "bob", "bob-secret").unwrap();

        delete_account(&conn, alice.id).unwrap();

        assert!(get_account(&conn, alice.id).unwrap().is_none());
        let (bob_username, bob_secret) = get_account_credentials(&conn, bob.id).unwrap();
        assert_eq!(bob_username, "bob");
        assert_eq!(bob_secret, "bob-secret");
    }
}
