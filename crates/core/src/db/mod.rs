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
}
