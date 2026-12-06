use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use ed25519_dalek::VerifyingKey;
use rusqlite::{params, Connection};
use serde_json::Value;

use crate::{
    keys,
    store::{ActivityRecord, Actor, Follower},
};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS actors (
    username     TEXT PRIMARY KEY,
    id           TEXT NOT NULL UNIQUE,
    identity     BLOB NOT NULL,
    transport    TEXT NOT NULL,
    also_known   TEXT NOT NULL,
    moved_to     TEXT,
    display_name TEXT,
    summary      TEXT,
    avatar_url   TEXT,
    header_url   TEXT,
    published    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS followers (
    local_id     TEXT NOT NULL,
    actor_id     TEXT NOT NULL,
    inbox        TEXT NOT NULL,
    shared_inbox TEXT,
    follow_id    TEXT,
    PRIMARY KEY (local_id, actor_id)
);

CREATE TABLE IF NOT EXISTS following (
    local_id     TEXT NOT NULL,
    target_id    TEXT NOT NULL,
    PRIMARY KEY (local_id, target_id)
);

CREATE TABLE IF NOT EXISTS activities (
    id        TEXT PRIMARY KEY,
    actor_id  TEXT NOT NULL,
    direction TEXT NOT NULL,
    at        TEXT NOT NULL,
    json      TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS activities_actor_at
    ON activities (actor_id, direction, at);
"#;

pub struct Db {
    conn: Mutex<Connection>,
}

fn ensure_column(conn: &Connection, table: &str, column: &str, kind: &str) -> Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if !columns.iter().any(|name| name == column) {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"),
            [],
        )?;
    }
    Ok(())
}

struct StoredActor {
    username: String,
    id: String,
    identity: Vec<u8>,
    transport: String,
    also_known: String,
    moved_to: Option<String>,
    display_name: Option<String>,
    summary: Option<String>,
    avatar_url: Option<String>,
    header_url: Option<String>,
    published: String,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("ouverture SQLite {}", path.display()))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
        conn.execute_batch(SCHEMA)?;
        for (column, kind) in [
            ("display_name", "TEXT"),
            ("summary", "TEXT"),
            ("avatar_url", "TEXT"),
            ("header_url", "TEXT"),
        ] {
            ensure_column(&conn, "actors", column, kind)?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| anyhow!("verrou SQLite empoisonné"))
    }

    pub fn load_actors(&self) -> Result<Vec<Actor>> {
        let conn = self.conn()?;

        let stored: Vec<StoredActor> = {
            let mut stmt = conn.prepare(
                "SELECT username, id, identity, transport, also_known, moved_to, display_name, summary, avatar_url, header_url, published FROM actors",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(StoredActor {
                    username: row.get(0)?,
                    id: row.get(1)?,
                    identity: row.get(2)?,
                    transport: row.get(3)?,
                    also_known: row.get(4)?,
                    moved_to: row.get(5)?,
                    display_name: row.get(6)?,
                    summary: row.get(7)?,
                    avatar_url: row.get(8)?,
                    header_url: row.get(9)?,
                    published: row.get(10)?,
                })
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut actors = Vec::with_capacity(stored.len());

        for stored in stored {
            let identity: [u8; 32] = stored
                .identity
                .as_slice()
                .try_into()
                .map_err(|_| anyhow!("identité SQLite invalide pour {}", stored.username))?;
            let identity = VerifyingKey::from_bytes(&identity)
                .with_context(|| format!("clé Ed25519 invalide pour {}", stored.username))?;
            let transport = keys::transport_from_private_pem(&stored.transport)
                .with_context(|| format!("clé RSA invalide pour {}", stored.username))?;
            let public_pem = keys::transport_public_pem(&transport)?;
            let also_known_as: Vec<String> = serde_json::from_str(&stored.also_known)
                .with_context(|| format!("alsoKnownAs invalide pour {}", stored.username))?;
            let published = DateTime::parse_from_rfc3339(&stored.published)
                .with_context(|| format!("date invalide pour {}", stored.username))?
                .with_timezone(&Utc);

            let mut actor = Actor {
                username: stored.username,
                id: stored.id,
                identity,
                transport: Arc::new(transport),
                public_pem,
                also_known_as,
                moved_to: stored.moved_to,
                display_name: stored.display_name,
                summary: stored.summary,
                avatar_url: stored.avatar_url,
                header_url: stored.header_url,
                published,
                followers: BTreeMap::new(),
                following: BTreeSet::new(),
                outbox: Vec::new(),
                inbox: Vec::new(),
            };

            {
                let mut stmt = conn.prepare(
                    "SELECT actor_id, inbox, shared_inbox, follow_id FROM followers WHERE local_id = ?1",
                )?;
                let rows = stmt.query_map(params![actor.id], |row| {
                    Ok(Follower {
                        actor_id: row.get(0)?,
                        inbox: row.get(1)?,
                        shared_inbox: row.get(2)?,
                        follow_id: row.get(3)?,
                    })
                })?;
                for follower in rows {
                    let follower = follower?;
                    actor.followers.insert(follower.actor_id.clone(), follower);
                }
            }

            {
                let mut stmt =
                    conn.prepare("SELECT target_id FROM following WHERE local_id = ?1")?;
                let rows = stmt.query_map(params![actor.id], |row| row.get(0))?;
                for target in rows {
                    actor.following.insert(target?);
                }
            }

            for direction in ["out", "in"] {
                let mut stmt = conn.prepare(
                    "SELECT id, at, json FROM activities WHERE actor_id = ?1 AND direction = ?2 ORDER BY at",
                )?;
                let rows = stmt.query_map(params![actor.id, direction], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?;
                let records = if direction == "out" {
                    &mut actor.outbox
                } else {
                    &mut actor.inbox
                };
                for row in rows {
                    let (id, at, json) = row?;
                    let at = DateTime::parse_from_rfc3339(&at)
                        .with_context(|| format!("date d'activité invalide : {at}"))?
                        .with_timezone(&Utc);
                    let activity: Value =
                        serde_json::from_str(&json).context("activité SQLite invalide")?;
                    records.push(ActivityRecord { id, at, activity });
                }
            }

            actors.push(actor);
        }

        Ok(actors)
    }

    pub fn upsert_actor(&self, actor: &Actor) -> Result<()> {
        let transport = keys::transport_private_pem(&actor.transport)?;
        let also_known = serde_json::to_string(&actor.also_known_as)?;
        let published = actor.published.to_rfc3339_opts(SecondsFormat::Secs, true);

        self.conn()?.execute(
            "INSERT INTO actors (username, id, identity, transport, also_known, moved_to, display_name, summary, avatar_url, header_url, published)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(username) DO UPDATE SET
                id = excluded.id,
                identity = excluded.identity,
                transport = excluded.transport,
                also_known = excluded.also_known,
                moved_to = excluded.moved_to,
                display_name = excluded.display_name,
                summary = excluded.summary,
                avatar_url = excluded.avatar_url,
                header_url = excluded.header_url,
                published = excluded.published",
            params![
                actor.username,
                actor.id,
                actor.identity.as_bytes().as_slice(),
                transport,
                also_known,
                actor.moved_to.as_deref(),
                actor.display_name.as_deref(),
                actor.summary.as_deref(),
                actor.avatar_url.as_deref(),
                actor.header_url.as_deref(),
                published
            ],
        )?;
        Ok(())
    }

    pub fn upsert_follower(&self, local_id: &str, follower: &Follower) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO followers (local_id, actor_id, inbox, shared_inbox, follow_id)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(local_id, actor_id) DO UPDATE SET
                inbox = excluded.inbox,
                shared_inbox = excluded.shared_inbox,
                follow_id = excluded.follow_id",
            params![
                local_id,
                follower.actor_id,
                follower.inbox,
                follower.shared_inbox.as_deref(),
                follower.follow_id.as_deref()
            ],
        )?;
        Ok(())
    }

    pub fn delete_follower(&self, local_id: &str, actor_id: &str) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM followers WHERE local_id = ?1 AND actor_id = ?2",
            params![local_id, actor_id],
        )?;
        Ok(())
    }

    pub fn upsert_following(&self, local_id: &str, target_id: &str) -> Result<()> {
        self.conn()?.execute(
            "INSERT OR IGNORE INTO following (local_id, target_id) VALUES (?1, ?2)",
            params![local_id, target_id],
        )?;
        Ok(())
    }

    pub fn insert_activity(
        &self,
        actor_id: &str,
        direction: &str,
        record: &ActivityRecord,
    ) -> Result<()> {
        let at = record.at.to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(&record.activity)?;
        self.conn()?.execute(
            "INSERT OR REPLACE INTO activities (id, actor_id, direction, at, json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![record.id, actor_id, direction, at, json],
        )?;
        Ok(())
    }

    pub fn prune(&self, cutoff: DateTime<Utc>) -> Result<()> {
        let cutoff = cutoff.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?
            .execute("DELETE FROM activities WHERE at < ?1", params![cutoff])?;
        Ok(())
    }
}
