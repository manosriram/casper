//! SQLite: threads and the items (messages, tool calls, permission requests) in them.

use crate::agent::Provider;
use rusqlite::{Connection, OptionalExtension, Result, Row, params};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Serialize)]
pub struct Thread {
    pub id: i64,
    pub title: String,
    pub folder: String,
    pub provider: Provider,
    pub model: String,
    /// The thread this one was handed over from.
    pub parent: Option<i64>,
    #[serde(skip)]
    pub session: Option<String>,
}

/// One entry in a thread. `kind` is `user`, `text`, `tool`, `permission`, `handoff` or `note`.
#[derive(Clone, Serialize)]
pub struct Item {
    pub id: i64,
    pub kind: String,
    /// Still streaming, running or waiting for an answer.
    pub open: bool,
    pub body: Value,
}

pub struct Store(Connection);

/// One step per database version. Never change a step that has shipped; add another.
const MIGRATIONS: [&str; 2] = [
    "
    CREATE TABLE threads (
        id INTEGER PRIMARY KEY,
        title TEXT NOT NULL,
        folder TEXT NOT NULL,
        model TEXT NOT NULL,
        session TEXT,
        used INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE items (
        id INTEGER PRIMARY KEY,
        thread INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        open INTEGER NOT NULL,
        body TEXT NOT NULL
    );
    CREATE INDEX items_thread ON items(thread, id);",
    "ALTER TABLE threads ADD COLUMN provider TEXT NOT NULL DEFAULT 'claude';
    ALTER TABLE threads ADD COLUMN parent INTEGER;",
];

const COLUMNS: &str = "id, title, folder, model, session, provider, parent";

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")?;
        let version: u32 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (i, step) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            db.execute_batch(&format!("BEGIN; {step} PRAGMA user_version = {}; COMMIT;", i + 1))?;
        }
        // Nothing survives a restart mid-turn, so nothing can still be open.
        db.execute("UPDATE items SET open = 0 WHERE open = 1", [])?;
        Ok(Self(db))
    }

    pub fn threads(&self) -> Result<Vec<Thread>> {
        self.0
            .prepare(&format!("SELECT {COLUMNS} FROM threads ORDER BY used DESC, id DESC"))?
            .query_map([], thread)?
            .collect()
    }

    pub fn thread(&self, id: i64) -> Result<Option<Thread>> {
        self.0
            .query_row(&format!("SELECT {COLUMNS} FROM threads WHERE id = ?1"), [id], thread)
            .optional()
    }

    pub fn add_thread(
        &self,
        title: &str,
        folder: &str,
        provider: Provider,
        model: &str,
        parent: Option<i64>,
    ) -> Result<i64> {
        self.0.execute(
            "INSERT INTO threads (title, folder, provider, model, parent) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![title, folder, provider.id(), model, parent],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn delete_thread(&self, id: i64) -> Result<()> {
        self.0.execute("DELETE FROM threads WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Moves the thread to the top of the list.
    pub fn touch(&self, id: i64) -> Result<()> {
        self.0
            .execute("UPDATE threads SET used = (SELECT MAX(used) + 1 FROM threads) WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_model(&self, id: i64, model: &str) -> Result<()> {
        self.0.execute("UPDATE threads SET model = ?2 WHERE id = ?1", params![id, model])?;
        Ok(())
    }

    pub fn set_session(&self, id: i64, session: Option<&str>) -> Result<()> {
        self.0.execute("UPDATE threads SET session = ?2 WHERE id = ?1", params![id, session])?;
        Ok(())
    }

    pub fn items(&self, thread: i64) -> Result<Vec<Item>> {
        self.0
            .prepare("SELECT id, kind, open, body FROM items WHERE thread = ?1 ORDER BY id")?
            .query_map([thread], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    open: r.get(2)?,
                    body: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                })
            })?
            .collect()
    }

    /// The last thing the agent said.
    pub fn last_text(&self, thread: i64) -> Result<Option<String>> {
        let sql = "SELECT body ->> 'text' FROM items WHERE thread = ?1 AND kind = 'text' ORDER BY id DESC LIMIT 1";
        self.0.query_row(sql, [thread], |r| r.get(0)).optional()
    }

    pub fn add_item(&self, thread: i64, kind: &str, open: bool, body: Value) -> Result<Item> {
        self.0.execute(
            "INSERT INTO items (thread, kind, open, body) VALUES (?1, ?2, ?3, ?4)",
            params![thread, kind, open, body.to_string()],
        )?;
        Ok(Item { id: self.0.last_insert_rowid(), kind: kind.into(), open, body })
    }

    pub fn save_item(&self, item: &Item) -> Result<()> {
        self.0.execute(
            "UPDATE items SET open = ?2, body = ?3 WHERE id = ?1",
            params![item.id, item.open, item.body.to_string()],
        )?;
        Ok(())
    }
}

fn thread(r: &Row) -> Result<Thread> {
    let provider: String = r.get(5)?;
    Ok(Thread {
        id: r.get(0)?,
        title: r.get(1)?,
        folder: r.get(2)?,
        model: r.get(3)?,
        session: r.get(4)?,
        provider: Provider::from_id(&provider).unwrap_or(Provider::Claude),
        parent: r.get(6)?,
    })
}
