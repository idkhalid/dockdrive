use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

const MIGRATIONS: &[(&str, &str)] = &[
    (
        "001_initial.sql",
        include_str!("migrations/001_initial.sql"),
    ),
    (
        "002_account_display_name.sql",
        include_str!("migrations/002_account_display_name.sql"),
    ),
    (
        "003_transfers.sql",
        include_str!("migrations/003_transfers.sql"),
    ),
];

pub struct Database {
    connection: Connection,
}

impl Database {
    pub fn open_in_memory() -> Result<Self, rusqlite::Error> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        let database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn open(path: &Path) -> Result<Self, rusqlite::Error> {
        let connection = Connection::open(path)?;
        connection.execute_batch("PRAGMA foreign_keys = ON;")?;
        let database = Self { connection };
        database.migrate()?;
        Ok(database)
    }

    pub fn save_google_account(
        &self,
        id: &str,
        provider_id: &str,
        credential: &str,
        email: &str,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO accounts (id, provider, provider_account_id, credential_reference, display_name, status)
             VALUES (?1, 'google_drive', ?2, ?3, ?4, 'connected')
             ON CONFLICT(provider, provider_account_id) DO UPDATE SET credential_reference = excluded.credential_reference, display_name = excluded.display_name, status = 'connected', updated_at = CURRENT_TIMESTAMP",
            (id, provider_id, credential, email),
        )?;
        Ok(())
    }

    pub fn google_accounts(&self) -> Result<Vec<Account>, rusqlite::Error> {
        let mut statement = self.connection.prepare("SELECT id, display_name, status FROM accounts WHERE provider = 'google_drive' ORDER BY created_at DESC")?;
        let accounts = statement
            .query_map([], |row| {
                Ok(Account {
                    id: row.get(0)?,
                    email: row.get(1)?,
                    status: row.get(2)?,
                })
            })?
            .collect();
        accounts
    }

    pub fn google_credential_reference(&self, id: &str) -> Result<Option<String>, rusqlite::Error> {
        self.connection.query_row("SELECT credential_reference FROM accounts WHERE id = ?1 AND provider = 'google_drive'", [id], |row| row.get(0)).optional()
    }

    pub fn delete_google_account(&self, id: &str) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "DELETE FROM accounts WHERE id = ?1 AND provider = 'google_drive'",
            [id],
        )?;
        Ok(())
    }

    pub fn insert_transfer(&self, row: &TransferRow) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "INSERT INTO transfers (id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(id) DO UPDATE SET
               status = excluded.status,
               transferred = excluded.transferred,
               total = COALESCE(excluded.total, transfers.total),
               speed_bps = excluded.speed_bps,
               error = excluded.error,
               updated_at = CURRENT_TIMESTAMP",
            (
                &row.id,
                &row.account_id,
                &row.parent_id,
                &row.direction,
                &row.provider,
                &row.name,
                &row.status,
                row.transferred.min(i64::MAX as u64) as i64,
                row.total.map(|value| value.min(i64::MAX as u64) as i64),
                row.speed_bps.map(|value| value.min(i64::MAX as u64) as i64),
                &row.error,
                &row.file_id,
                &row.local_path,
            ),
        )?;
        Ok(())
    }

    pub fn update_transfer_progress(
        &self,
        id: &str,
        transferred: u64,
        total: Option<u64>,
        speed_bps: Option<u64>,
        status: &str,
        error: Option<&str>,
    ) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "UPDATE transfers SET transferred = ?2, total = COALESCE(?3, total), speed_bps = ?4, status = ?5, error = ?6, updated_at = CURRENT_TIMESTAMP WHERE id = ?1",
            (
                id,
                transferred.min(i64::MAX as u64) as i64,
                total.map(|value| value.min(i64::MAX as u64) as i64),
                speed_bps.map(|value| value.min(i64::MAX as u64) as i64),
                status,
                error,
            ),
        )?;
        Ok(())
    }

    pub fn transfers(&self) -> Result<Vec<TransferRow>, rusqlite::Error> {
        let mut statement = self.connection.prepare(
            "SELECT id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path
             FROM transfers ORDER BY rowid DESC LIMIT 100",
        )?;
        let rows = statement.query_map([], transfer_from_row)?.collect();
        rows
    }

    pub fn find_transfer(&self, id: &str) -> Result<Option<TransferRow>, rusqlite::Error> {
        self.connection
            .query_row(
                "SELECT id, account_id, parent_id, direction, provider, name, status, transferred, total, speed_bps, error, file_id, local_path
                 FROM transfers WHERE id = ?1",
                [id],
                transfer_from_row,
            )
            .optional()
    }

    pub fn interrupt_running_transfers(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "UPDATE transfers SET status = 'interrupted', speed_bps = NULL, error = COALESCE(error, 'Interrupted by app exit'), updated_at = CURRENT_TIMESTAMP WHERE status IN ('running', 'paused')",
            [],
        )?;
        Ok(())
    }

    pub fn clear_finished_transfers(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute(
            "DELETE FROM transfers WHERE status NOT IN ('running', 'paused')",
            [],
        )?;
        Ok(())
    }

    pub fn migrate(&self) -> Result<(), rusqlite::Error> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                name TEXT PRIMARY KEY NOT NULL,
                applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        for (name, sql) in MIGRATIONS {
            let applied = self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE name = ?1)",
                [name],
                |row| row.get::<_, bool>(0),
            )?;
            if !applied {
                let transaction = self.connection.unchecked_transaction()?;
                transaction.execute_batch(sql)?;
                transaction.execute("INSERT INTO schema_migrations (name) VALUES (?1)", [name])?;
                transaction.commit()?;
            }
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferRow {
    pub id: String,
    pub account_id: String,
    pub parent_id: Option<String>,
    pub direction: String,
    pub provider: String,
    pub name: String,
    pub status: String,
    pub transferred: u64,
    pub total: Option<u64>,
    pub speed_bps: Option<u64>,
    pub error: Option<String>,
    pub file_id: Option<String>,
    pub local_path: Option<String>,
}

fn transfer_from_row(row: &rusqlite::Row<'_>) -> Result<TransferRow, rusqlite::Error> {
    Ok(TransferRow {
        id: row.get(0)?,
        account_id: row.get(1)?,
        parent_id: row.get(2)?,
        direction: row.get(3)?,
        provider: row.get(4)?,
        name: row.get(5)?,
        status: row.get(6)?,
        transferred: row.get::<_, i64>(7)? as u64,
        total: row.get::<_, Option<i64>>(8)?.map(|value| value as u64),
        speed_bps: row.get::<_, Option<i64>>(9)?.map(|value| value as u64),
        error: row.get(10)?,
        file_id: row.get(11)?,
        local_path: row.get(12)?,
    })
}

#[cfg(test)]
mod tests {
    use super::Database;

    #[test]
    fn migrations_create_the_accounts_table_without_secret_columns() {
        let database = Database::open_in_memory().unwrap();
        let has_accounts_table: bool = database
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'accounts')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let secret_columns: i64 = database
            .connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('accounts') WHERE name IN ('access_token', 'refresh_token', 'session', 'secret')",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert!(has_accounts_table);
        assert_eq!(secret_columns, 0);
    }

    #[test]
    fn transfers_persist_progress_and_interrupt_running_rows() {
        let database = Database::open_in_memory().unwrap();
        let row = super::TransferRow {
            id: "transfer-1".to_owned(),
            account_id: "account-1".to_owned(),
            parent_id: Some("root".to_owned()),
            direction: "upload".to_owned(),
            provider: "Google Drive".to_owned(),
            name: "report.pdf".to_owned(),
            status: "running".to_owned(),
            transferred: 0,
            total: Some(42),
            speed_bps: None,
            error: None,
            file_id: None,
            local_path: Some("C:\\temp\\report.pdf".to_owned()),
        };
        database.insert_transfer(&row).unwrap();
        database
            .update_transfer_progress("transfer-1", 10, Some(42), Some(5), "running", None)
            .unwrap();
        assert_eq!(
            database
                .find_transfer("transfer-1")
                .unwrap()
                .unwrap()
                .transferred,
            10
        );

        database.interrupt_running_transfers().unwrap();
        let interrupted = database.find_transfer("transfer-1").unwrap().unwrap();
        assert_eq!(interrupted.status, "interrupted");
        assert!(interrupted.error.is_some());

        let mut retry = interrupted.clone();
        retry.status = "running".to_owned();
        retry.transferred = 0;
        retry.error = None;
        database.insert_transfer(&retry).unwrap();
        let retried = database.transfers().unwrap();
        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].status, "running");
        assert_eq!(retried[0].transferred, 0);

        database.interrupt_running_transfers().unwrap();
        database.clear_finished_transfers().unwrap();
        assert!(database.transfers().unwrap().is_empty());
    }
}
