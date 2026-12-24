//! SQLite persistence for one human.
//!
//! The store owns the connection and the schema. Higher-level crates (memory,
//! runtime) keep their queries next to their domain logic and reach the
//! connection through [`Store::conn`] / [`Store::conn_mut`].

use std::path::Path;

use rusqlite::Connection;

/// Ordered schema migrations. Never edit a released migration; append a new
/// one and bump the version.
const MIGRATIONS: &[(i64, &str)] = &[
    (1, include_str!("../migrations/0001_init.sql")),
    (2, include_str!("../migrations/0002_participant_order.sql")),
    (3, include_str!("../migrations/0003_covering_postings.sql")),
    (4, include_str!("../migrations/0004_episode_vectors.sql")),
];

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("storage error: {0}")]
    Other(String),
}

/// A SQLite store: one file per human, or in-memory for tests.
pub struct Store {
    conn: Connection,
}

impl Store {
    /// Open (creating if needed) a database file and apply migrations.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(path)?;
        configure(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Open an in-memory database and apply migrations. For tests only.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let mut conn = Connection::open_in_memory()?;
        configure(&conn)?;
        migrate(&mut conn)?;
        Ok(Self { conn })
    }

    /// Shared connection reference for queries.
    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Mutable connection reference, needed for transactions.
    pub fn conn_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// Current schema version.
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        let v: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        Ok(v)
    }

    /// Read a metadata value.
    pub fn kv_get(&self, key: &str) -> Result<Option<String>, StoreError> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT value FROM kv WHERE key = ?1")?;
        let mut rows = stmt.query([key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    /// Write a metadata value.
    pub fn kv_set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO kv (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// Read and deserialize a JSON metadata value.
    pub fn kv_json<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, StoreError> {
        match self.kv_get(key)? {
            None => Ok(None),
            Some(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| StoreError::Other(format!("corrupt metadata '{key}': {e}"))),
        }
    }

    /// Serialize and write a JSON metadata value.
    pub fn kv_set_json<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<(), StoreError> {
        let text = serde_json::to_string(value)
            .map_err(|e| StoreError::Other(format!("cannot serialize metadata '{key}': {e}")))?;
        self.kv_set(key, &text)
    }
}

fn configure(conn: &Connection) -> Result<(), StoreError> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         PRAGMA temp_store = MEMORY;",
    )?;
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    for (version, sql) in MIGRATIONS {
        if *version > current {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", *version)?;
            tx.commit()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_memory_and_migrates_to_latest() {
        let store = Store::open_in_memory().unwrap();
        let latest = MIGRATIONS.last().unwrap().0;
        assert_eq!(store.schema_version().unwrap(), latest);
        // Tables exist and are usable.
        store
            .conn()
            .execute("INSERT INTO kv (key, value) VALUES ('a', 'b')", [])
            .unwrap();
        assert_eq!(store.kv_get("a").unwrap().as_deref(), Some("b"));
    }

    #[test]
    fn migrations_are_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        configure(&conn).unwrap();
        migrate(&mut conn).unwrap();
        migrate(&mut conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(v, MIGRATIONS.last().unwrap().0);
    }

    #[test]
    fn json_metadata_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let value = vec![("x", 1), ("y", 2)];
        store.kv_set_json("map", &value).unwrap();
        let back: Option<Vec<(String, i32)>> = store.kv_json("map").unwrap();
        assert_eq!(back.unwrap().len(), 2);
        assert!(store.kv_json::<i32>("missing").unwrap().is_none());
    }
}
