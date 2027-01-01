//! SQLite: threads and the items (messages, tool calls, permission requests) in them.

use crate::agent::Provider;
use rusqlite::{Connection, OptionalExtension, Result, Row, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct IntegrationRow {
    pub id: String,
    pub enabled: bool,
    pub url: String,
    pub user: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Machine {
    pub id: i64,
    pub name: String,
    pub host: String,
    pub user: String,
    pub port: Option<u16>,
    pub icon: String,
    pub is_local: bool,
    pub last_seen: Option<i64>,
}

#[derive(Clone)]
pub struct Thread {
    pub id: i64,
    pub title: String,
    pub folder: String,
    pub provider: Provider,
    pub model: String,
    pub machine_id: i64,
    /// The thread this one was handed over from.
    pub parent: Option<i64>,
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
const MIGRATIONS: [&str; 5] = [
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
    "CREATE TABLE machines (
        id INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE,
        host TEXT NOT NULL DEFAULT '',
        user TEXT NOT NULL DEFAULT '',
        port INTEGER,
        icon TEXT NOT NULL DEFAULT '',
        is_local INTEGER NOT NULL DEFAULT 0,
        last_seen INTEGER
    );
    ALTER TABLE threads ADD COLUMN machine_id INTEGER NOT NULL DEFAULT 1;",
    "CREATE TABLE integrations (
        id TEXT PRIMARY KEY,
        enabled INTEGER NOT NULL DEFAULT 0,
        url TEXT NOT NULL DEFAULT '',
        user TEXT NOT NULL DEFAULT ''
    );",
    // Agents that may still run on another machine.
    "CREATE TABLE runs (key TEXT PRIMARY KEY, machine_id INTEGER NOT NULL);",
];

const COLUMNS: &str = "id, title, folder, model, session, provider, parent, machine_id";
const MACHINE_COLUMNS: &str = "id, name, host, user, port, icon, is_local, last_seen";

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
        let store = Self(db);
        store.ensure_local_machine()?;
        Ok(store)
    }

    fn ensure_local_machine(&self) -> Result<()> {
        let has: i64 = self.0.query_row("SELECT COUNT(*) FROM machines WHERE is_local = 1", [], |r| r.get(0))?;
        if has == 0 {
            let (name, icon) = crate::machines::local_identity();
            self.0.execute(
                "INSERT INTO machines (id, name, host, user, port, icon, is_local) VALUES (1, ?1, '', '', NULL, ?2, 1)",
                params![name, icon],
            )?;
        }
        Ok(())
    }

    pub fn machines(&self) -> Result<Vec<Machine>> {
        self.0
            .prepare(&format!("SELECT {MACHINE_COLUMNS} FROM machines ORDER BY is_local DESC, id ASC"))?
            .query_map([], machine)?
            .collect()
    }

    pub fn machine(&self, id: i64) -> Result<Option<Machine>> {
        self.0
            .query_row(&format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE id = ?1"), [id], machine)
            .optional()
    }

    pub fn local_machine_id(&self) -> Result<i64> {
        self.0.query_row("SELECT id FROM machines WHERE is_local = 1 LIMIT 1", [], |r| r.get(0))
    }

    pub fn add_machine(&self, name: &str, host: &str, user: &str, port: Option<u16>, icon: &str) -> Result<Machine> {
        self.0.execute(
            "INSERT INTO machines (name, host, user, port, icon, is_local) VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![name, host, user, port.map(i64::from), icon],
        )?;
        let id = self.0.last_insert_rowid();
        self.0.query_row(&format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE id = ?1"), [id], machine)
    }

    pub fn update_machine(
        &self,
        id: i64,
        name: &str,
        host: &str,
        user: &str,
        port: Option<u16>,
        icon: &str,
    ) -> Result<Machine> {
        self.0.execute(
            "UPDATE machines SET name = ?2, host = ?3, user = ?4, port = ?5, icon = ?6 WHERE id = ?1",
            params![id, name, host, user, port.map(i64::from), icon],
        )?;
        self.0.query_row(&format!("SELECT {MACHINE_COLUMNS} FROM machines WHERE id = ?1"), [id], machine)
    }

    pub fn delete_machine(&self, id: i64) -> Result<()> {
        self.0.execute("DELETE FROM machines WHERE id = ?1 AND is_local = 0", [id])?;
        Ok(())
    }

    pub fn mark_machine_seen(&self, id: i64, ts: i64, detected_icon: Option<&str>) -> Result<()> {
        if let Some(ic) = detected_icon {
            self.0.execute(
                "UPDATE machines SET last_seen = ?2, icon = CASE WHEN icon = '' THEN ?3 ELSE icon END WHERE id = ?1",
                params![id, ts, ic],
            )?;
        } else {
            self.0.execute("UPDATE machines SET last_seen = ?2 WHERE id = ?1", params![id, ts])?;
        }
        Ok(())
    }

    pub fn integrations(&self) -> Result<Vec<IntegrationRow>> {
        self.0
            .prepare("SELECT id, enabled, url, user FROM integrations ORDER BY id")?
            .query_map([], |r| {
                Ok(IntegrationRow {
                    id: r.get(0)?,
                    enabled: r.get::<_, i64>(1)? != 0,
                    url: r.get(2)?,
                    user: r.get(3)?,
                })
            })?
            .collect()
    }

    pub fn integration(&self, id: &str) -> Result<Option<IntegrationRow>> {
        self.0
            .query_row("SELECT id, enabled, url, user FROM integrations WHERE id = ?1", [id], |r| {
                Ok(IntegrationRow {
                    id: r.get(0)?,
                    enabled: r.get::<_, i64>(1)? != 0,
                    url: r.get(2)?,
                    user: r.get(3)?,
                })
            })
            .optional()
    }

    pub fn save_integration(&self, id: &str, enabled: bool, url: &str, user: &str) -> Result<()> {
        self.0.execute(
            "INSERT INTO integrations (id, enabled, url, user) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET enabled = excluded.enabled, url = excluded.url, user = excluded.user",
            params![id, i64::from(enabled), url, user],
        )?;
        Ok(())
    }

    pub fn delete_integration(&self, id: &str) -> Result<()> {
        self.0.execute("DELETE FROM integrations WHERE id = ?1", [id])?;
        Ok(())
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
        machine_id: i64,
    ) -> Result<i64> {
        self.0.execute(
            "INSERT INTO threads (title, folder, provider, model, parent, machine_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![title, folder, provider.id(), model, parent, machine_id],
        )?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn rename_thread(&self, id: i64, title: &str) -> Result<()> {
        self.0.execute("UPDATE threads SET title = ?2 WHERE id = ?1", params![id, title])?;
        Ok(())
    }

    pub fn set_folder(&self, id: i64, folder: &str) -> Result<()> {
        self.0.execute("UPDATE threads SET folder = ?2 WHERE id = ?1", params![id, folder])?;
        Ok(())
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

    pub fn add_run(&self, key: &str, machine: i64) -> Result<()> {
        self.0.execute("INSERT INTO runs (key, machine_id) VALUES (?1, ?2)", params![key, machine])?;
        Ok(())
    }

    /// The agents that may still run on other machines, each with its machine.
    pub fn runs(&self) -> Result<Vec<(String, i64)>> {
        let mut all = self.0.prepare("SELECT key, machine_id FROM runs")?;
        all.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    pub fn remove_runs(&self, keys: &[String]) -> Result<()> {
        keys.iter().try_for_each(|k| self.0.execute("DELETE FROM runs WHERE key = ?1", [k]).map(drop))
    }

    pub fn set_model(&self, id: i64, model: &str) -> Result<()> {
        self.0.execute("UPDATE threads SET model = ?2 WHERE id = ?1", params![id, model])?;
        Ok(())
    }

    pub fn set_session(&self, id: i64, session: Option<&str>) -> Result<()> {
        self.0.execute("UPDATE threads SET session = ?2 WHERE id = ?1", params![id, session])?;
        Ok(())
    }

    /// What the user wrote in a thread, or for `None` in all that work in `folder` on `machine`, but the linked ones. The
    /// last one comes first.
    pub fn prompts(&self, thread: Option<i64>, machine: i64, folder: &str) -> Result<Vec<String>> {
        self.0
            .prepare(
                "SELECT i.body->>'text' AS text FROM items i JOIN threads t ON t.id = i.thread
                WHERE (i.kind = 'user' OR i.kind = 'handoff' AND NOT coalesce(i.body->>'asked', 0))
                    AND CASE WHEN ?1 IS NULL THEN t.parent IS NULL AND t.machine_id = ?2 AND t.folder = ?3
                        ELSE t.id = ?1 END
                GROUP BY text ORDER BY max(i.id) DESC LIMIT 100",
            )?
            .query_map(params![thread, machine, folder], |r| r.get(0))?
            .collect()
    }

    pub fn items(&self, thread: i64) -> Result<Vec<Item>> {
        self.0
            .prepare_cached("SELECT id, kind, open, body FROM items WHERE thread = ?1 ORDER BY id")?
            .query_map([thread], |r| {
                Ok(Item {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    open: r.get(2)?,
                    body: serde_json::from_str(r.get_ref(3)?.as_str()?).unwrap_or_default(),
                })
            })?
            .collect()
    }

    /// The last thing the agent said.
    pub fn last_text(&self, thread: i64) -> Result<Option<String>> {
        let sql = "SELECT body ->> 'text' FROM items WHERE thread = ?1 AND kind = 'text' ORDER BY id DESC LIMIT 1";
        self.0.query_row(sql, [thread], |r| r.get(0)).optional()
    }

    /// The error a thread ended with, if nothing came after it.
    pub fn failure(&self, thread: i64) -> Result<Option<String>> {
        let sql = "SELECT body ->> 'text' FROM items WHERE id = (SELECT MAX(id) FROM items WHERE thread = ?1)
            AND kind = 'note' AND body ->> 'error'";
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
        machine_id: r.get(7)?,
    })
}

fn machine(r: &Row) -> Result<Machine> {
    let port: Option<i64> = r.get(4)?;
    Ok(Machine {
        id: r.get(0)?,
        name: r.get(1)?,
        host: r.get(2)?,
        user: r.get(3)?,
        port: port.and_then(|p| u16::try_from(p).ok()),
        icon: r.get(5)?,
        is_local: r.get::<_, i64>(6)? != 0,
        last_seen: r.get(7)?,
    })
}
