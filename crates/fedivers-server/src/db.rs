use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, SecondsFormat, Utc};
use ed25519_dalek::VerifyingKey;
use rusqlite::{params, Connection, OptionalExtension};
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
    published    TEXT NOT NULL,
    identity_secret TEXT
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
CREATE INDEX IF NOT EXISTS activities_at ON activities (at);

CREATE TABLE IF NOT EXISTS follower_profiles (
    actor_id         TEXT PRIMARY KEY,
    handle           TEXT,
    display_name     TEXT,
    avatar_url       TEXT,
    last_activity_at TEXT,
    updated_at       TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS remote_objects (
    id         TEXT PRIMARY KEY,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS remote_objects_fetched
    ON remote_objects (fetched_at);

CREATE TABLE IF NOT EXISTS legacy_objects (
    legacy_uri TEXT PRIMARY KEY,
    object_id  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS link_previews (
    url        TEXT PRIMARY KEY,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS link_previews_fetched
    ON link_previews (fetched_at);

CREATE TABLE IF NOT EXISTS actor_emails (
    email       TEXT PRIMARY KEY,
    actor_id    TEXT NOT NULL,
    verified_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS email_accounts (
    email       TEXT NOT NULL,
    actor_id    TEXT NOT NULL,
    verified_at TEXT NOT NULL,
    PRIMARY KEY (email, actor_id)
);

CREATE TABLE IF NOT EXISTS email_logins (
    token         TEXT PRIMARY KEY,
    email         TEXT NOT NULL,
    actor_id      TEXT,
    purpose       TEXT NOT NULL,
    code          TEXT NOT NULL,
    browser_token TEXT NOT NULL,
    created_at    TEXT NOT NULL,
    expires_at    TEXT NOT NULL,
    confirmed_at  TEXT
);

CREATE TABLE IF NOT EXISTS mail_outbox (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    to_address TEXT NOT NULL,
    subject    TEXT NOT NULL,
    body       TEXT NOT NULL,
    created_at TEXT NOT NULL,
    sent_at    TEXT,
    error      TEXT
);

CREATE TABLE IF NOT EXISTS timeline_cache (
    local_id  TEXT NOT NULL,
    object_id TEXT NOT NULL,
    published TEXT NOT NULL,
    json      TEXT NOT NULL,
    actor_id  TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (local_id, object_id)
);

CREATE TABLE IF NOT EXISTS lists (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    local_id   TEXT NOT NULL,
    name       TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (local_id, name)
);

CREATE TABLE IF NOT EXISTS list_accounts (
    list_id  INTEGER NOT NULL,
    actor_id TEXT NOT NULL,
    added_at TEXT NOT NULL,
    PRIMARY KEY (list_id, actor_id)
);
CREATE INDEX IF NOT EXISTS list_accounts_actor ON list_accounts (actor_id);

CREATE TABLE IF NOT EXISTS timeline_backfill (
    local_id   TEXT NOT NULL,
    actor_id   TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (local_id, actor_id)
);

CREATE TABLE IF NOT EXISTS profile_posts_cache (
    actor_id   TEXT PRIMARY KEY,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS reactions_cache (
    object_id  TEXT NOT NULL,
    kind       TEXT NOT NULL,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL,
    PRIMARY KEY (object_id, kind)
);

CREATE TABLE IF NOT EXISTS actor_meta (
    id         TEXT PRIMARY KEY,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token      TEXT PRIMARY KEY,
    actor_id   TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS sessions_expires ON sessions (expires_at);
CREATE TABLE IF NOT EXISTS quote_requests (
    request_id TEXT PRIMARY KEY,
    local_id   TEXT NOT NULL,
    object_id  TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS timeline_cache_local_published
    ON timeline_cache (local_id, published DESC);
CREATE INDEX IF NOT EXISTS timeline_cache_object
    ON timeline_cache (object_id);

CREATE TABLE IF NOT EXISTS notifications (
    local_id   TEXT NOT NULL,
    id         TEXT NOT NULL,
    kind       TEXT NOT NULL,
    actor      TEXT NOT NULL,
    object_id  TEXT,
    activity   TEXT NOT NULL,
    created_at TEXT NOT NULL,
    read_at    TEXT,
    PRIMARY KEY (local_id, id)
);

CREATE INDEX IF NOT EXISTS notifications_local_created
    ON notifications (local_id, created_at DESC);
CREATE INDEX IF NOT EXISTS notifications_unread
    ON notifications (local_id) WHERE read_at IS NULL;

CREATE TABLE IF NOT EXISTS thread_cache (
    focus_id   TEXT PRIMARY KEY,
    json       TEXT NOT NULL,
    fetched_at TEXT NOT NULL
);

CREATE VIRTUAL TABLE IF NOT EXISTS message_fts USING fts5(
    object_id UNINDEXED,
    actor UNINDEXED,
    name UNINDEXED,
    icon UNINDEXED,
    content,
    published UNINDEXED,
    object_json UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TABLE IF NOT EXISTS message_tags (
    tag         TEXT NOT NULL,
    object_id   TEXT NOT NULL,
    actor       TEXT NOT NULL,
    name        TEXT,
    icon        TEXT,
    content     TEXT NOT NULL,
    published   TEXT NOT NULL,
    object_json TEXT NOT NULL,
    PRIMARY KEY (tag, object_id)
);
CREATE INDEX IF NOT EXISTS message_tags_tag ON message_tags (tag, published DESC);
CREATE INDEX IF NOT EXISTS message_tags_object ON message_tags (object_id);
"#;

#[derive(Debug, Clone)]
pub struct FollowerProfile {
    pub handle: Option<String>,
    pub display_name: Option<String>,
    pub avatar_url: Option<String>,
    pub last_activity_at: Option<String>,
}

#[derive(Debug, Clone)]
pub struct KnownActor {
    pub actor_id: String,
    pub handle: Option<String>,
    pub name: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone)]
pub struct NotificationRecord {
    pub id: String,
    pub kind: String,
    pub actor: String,
    pub object_id: Option<String>,
    pub activity: Value,
    pub created_at: String,
    pub read: bool,
}

fn parse_actor_meta(json: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(json) = json else {
        return (None, None);
    };
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return (None, None);
    };
    let name = value["name"]
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    let icon = value["icon"]
        .as_str()
        .map(str::trim)
        .filter(|icon| !icon.is_empty())
        .map(str::to_string);
    (name, icon)
}

pub enum EmailLoginOutcome {
    Confirmed {
        email: String,
        actor_id: Option<String>,
        purpose: String,
    },
    CodeRequired,
    Invalid,
}

fn apply_reaction_total(object: &mut Value, field: &str, count: u64) -> bool {
    let current = object
        .pointer(&format!("/{field}/totalItems"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if count <= current {
        return false;
    }
    object[field] = serde_json::json!({ "type": "Collection", "totalItems": count });
    true
}

fn apply_reaction_total_item(item: &mut Value, object_id: &str, field: &str, count: u64) -> bool {
    if item["object"]["id"].as_str() == Some(object_id) {
        if let Some(object) = item.get_mut("object") {
            return apply_reaction_total(object, field, count);
        }
    }
    if item["id"].as_str() == Some(object_id) && item["type"].as_str() != Some("Create") {
        return apply_reaction_total(item, field, count);
    }
    false
}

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
    identity_secret: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IndexedMessage {
    pub object_id: String,
    pub actor: String,
    pub name: Option<String>,
    pub icon: Option<String>,
    pub content: String,
    pub published: String,
    pub object: Value,
}

fn plain_text(html: &str) -> String {
    let prepared = html
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</p>", "\n")
        .replace("</div>", "\n")
        .replace("</li>", "\n");
    let mut out = String::with_capacity(prepared.len());
    let mut in_tag = false;
    for ch in prepared.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .trim()
        .to_string()
}

fn extract_hashtags(content: &str, object: &Value) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let text = plain_text(content);
    for word in text.split_whitespace() {
        let Some(rest) = word.strip_prefix('#') else {
            continue;
        };
        let tag: String = rest
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        if !tag.is_empty() {
            tags.insert(tag.to_lowercase());
        }
    }
    if let Some(entries) = object.get("tag").and_then(Value::as_array) {
        for entry in entries {
            let is_hashtag = entry["type"]
                .as_str()
                .map(|kind| kind.eq_ignore_ascii_case("Hashtag"))
                .unwrap_or(false);
            if !is_hashtag {
                continue;
            }
            let raw = entry["name"]
                .as_str()
                .or_else(|| entry["href"].as_str().and_then(|href| href.rsplit('/').next()));
            if let Some(raw) = raw {
                let tag = raw.trim().trim_start_matches('#').to_lowercase();
                if !tag.is_empty() {
                    tags.insert(tag);
                }
            }
        }
    }
    tags.into_iter().collect()
}

fn actor_meta_conn(conn: &Connection, actor: &str) -> (Option<String>, Option<String>) {
    if let Ok(row) = conn.query_row(
        "SELECT display_name, avatar_url FROM actors WHERE id = ?1",
        params![actor],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
            ))
        },
    ) {
        if row.0.is_some() || row.1.is_some() {
            return row;
        }
    }
    if let Ok(Some(json)) = conn
        .query_row(
            "SELECT json FROM actor_meta WHERE id = ?1",
            params![actor],
            |row| row.get::<_, String>(0),
        )
        .optional()
    {
        if let Ok(meta) = serde_json::from_str::<Value>(&json) {
            return (
                meta["name"].as_str().map(str::to_string),
                meta["icon"].as_str().map(str::to_string),
            );
        }
    }
    (None, None)
}

fn index_message_conn(
    conn: &Connection,
    object: &Value,
    name: Option<&str>,
    icon: Option<&str>,
) -> Result<()> {
    if object["type"].as_str() != Some("Note") {
        return Ok(());
    }
    let Some(object_id) = object["id"].as_str() else {
        return Ok(());
    };
    let actor = object["attributedTo"].as_str().unwrap_or("");
    let content_html = object["content"].as_str().unwrap_or("");
    let content = plain_text(content_html);
    let tags = extract_hashtags(content_html, object);
    let published = object["published"].as_str().unwrap_or("");
    let (name, icon) = match (name, icon) {
        (Some(name), Some(icon)) => (Some(name.to_string()), Some(icon.to_string())),
        (name, icon) => {
            let (db_name, db_icon) = actor_meta_conn(conn, actor);
            (
                name.map(str::to_string).or(db_name),
                icon.map(str::to_string).or(db_icon),
            )
        }
    };
    conn.execute(
        "DELETE FROM message_fts WHERE object_id = ?1",
        params![object_id],
    )?;
    conn.execute(
        "DELETE FROM message_tags WHERE object_id = ?1",
        params![object_id],
    )?;
    if content.is_empty() && tags.is_empty() {
        return Ok(());
    }
    let object_json = serde_json::to_string(object)?;
    if !content.is_empty() {
        conn.execute(
            "INSERT INTO message_fts (object_id, actor, name, icon, content, published, object_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                object_id,
                actor,
                name.as_deref(),
                icon.as_deref(),
                content,
                published,
                object_json
            ],
        )?;
    }
    for tag in tags {
        conn.execute(
            "INSERT OR REPLACE INTO message_tags
                (tag, object_id, actor, name, icon, content, published, object_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                tag,
                object_id,
                actor,
                name.as_deref(),
                icon.as_deref(),
                content,
                published,
                object_json
            ],
        )?;
    }
    Ok(())
}

fn timeline_item_actor(item: &Value) -> String {
    item.get("actor")
        .and_then(Value::as_str)
        .or_else(|| {
            item.get("object")
                .and_then(|object| object.get("attributedTo"))
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string()
}

fn backfill_timeline_actor_ids(conn: &Connection) -> Result<()> {
    let rows: Vec<(i64, String)> = {
        let mut stmt = conn.prepare("SELECT rowid, json FROM timeline_cache WHERE actor_id = ''")?;
        let mapped = stmt.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row?);
        }
        rows
    };
    if rows.is_empty() {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    for (rowid, json) in rows {
        let actor = serde_json::from_str::<Value>(&json)
            .map(|item| timeline_item_actor(&item))
            .unwrap_or_default();
        if !actor.is_empty() {
            tx.execute(
                "UPDATE timeline_cache SET actor_id = ?1 WHERE rowid = ?2",
                params![actor, rowid],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn backfill_message_index(conn: &Connection) -> Result<()> {
    let mut documents: HashMap<String, (Value, Option<String>, Option<String>)> = HashMap::new();
    let mut push_document = |note: &Value, meta: Option<(Option<String>, Option<String>)>| {
        let Some(object_id) = note["id"].as_str() else {
            return;
        };
        if note["type"].as_str() != Some("Note") {
            return;
        }
        let entry = documents.entry(object_id.to_string()).or_insert_with(|| {
            let actor = note["attributedTo"].as_str().unwrap_or("");
            let (name, icon) = actor_meta_conn(conn, actor);
            (note.clone(), name, icon)
        });
        if let Some((name, icon)) = meta {
            if name.is_some() {
                entry.1 = name;
            }
            if icon.is_some() {
                entry.2 = icon;
            }
        }
        if entry.0.get("content").and_then(Value::as_str).map(|s| s.len()).unwrap_or(0)
            < note.get("content").and_then(Value::as_str).map(|s| s.len()).unwrap_or(0)
        {
            entry.0 = note.clone();
        }
    };
    {
        let mut stmt = conn.prepare("SELECT json FROM activities")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            if let Ok(activity) = serde_json::from_str::<Value>(&row?) {
                let activity = if activity["type"].as_str() == Some("Create") {
                    activity.get("object").cloned().unwrap_or(Value::Null)
                } else {
                    activity
                };
                if activity["type"].as_str() == Some("Note") {
                    push_document(&activity, None);
                }
            }
        }
    }
    {
        let mut stmt = conn.prepare("SELECT json FROM timeline_cache")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            if let Ok(item) = serde_json::from_str::<Value>(&row?) {
                let note = if item["type"].as_str() == Some("Create") {
                    item.get("object").filter(|value| value.is_object()).cloned()
                } else if item["type"].as_str() == Some("Note") {
                    Some(item.clone())
                } else {
                    None
                };
                if let Some(note) = note {
                    let meta = item.get("_actor").map(|actor| {
                        (
                            actor["name"].as_str().map(str::to_string),
                            actor["icon"].as_str().map(str::to_string),
                        )
                    });
                    push_document(&note, meta);
                }
            }
        }
    }
    {
        let mut stmt = conn.prepare("SELECT json FROM remote_objects")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            if let Ok(object) = serde_json::from_str::<Value>(&row?) {
                if object["type"].as_str() == Some("Note") {
                    push_document(&object, None);
                }
            }
        }
    }
    for (_, (object, name, icon)) in documents {
        if let Err(error) = index_message_conn(conn, &object, name.as_deref(), icon.as_deref()) {
            tracing::debug!(%error, "message non indexé");
        }
    }
    Ok(())
}
impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)
            .with_context(|| format!("ouverture SQLite {}", path.display()))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             PRAGMA cache_size=-16000;
             PRAGMA temp_store=MEMORY;
             PRAGMA mmap_size=67108864;",
        )?;
        conn.execute_batch(SCHEMA)?;
        for (column, kind) in [
            ("display_name", "TEXT"),
            ("summary", "TEXT"),
            ("avatar_url", "TEXT"),
            ("header_url", "TEXT"),
            ("identity_secret", "TEXT"),
        ] {
            ensure_column(&conn, "actors", column, kind)?;
        }
        ensure_column(&conn, "email_logins", "code", "TEXT NOT NULL DEFAULT ''")?;
        ensure_column(
            &conn,
            "email_logins",
            "browser_token",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        ensure_column(&conn, "follower_profiles", "last_activity_at", "TEXT")?;
        ensure_column(
            &conn,
            "timeline_cache",
            "actor_id",
            "TEXT NOT NULL DEFAULT ''",
        )?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS timeline_cache_local_actor_published
                ON timeline_cache (local_id, actor_id, published DESC);",
        )?;
        if let Err(error) = backfill_timeline_actor_ids(&conn) {
            tracing::warn!(%error, "migration des auteurs du cache de timeline impossible");
        }
        let _ = conn.execute(
            "INSERT OR IGNORE INTO email_accounts (email, actor_id, verified_at)
             SELECT email, actor_id, verified_at FROM actor_emails",
            [],
        );
        let indexed: i64 = conn
            .query_row("SELECT count(*) FROM message_fts", [], |row| row.get(0))
            .unwrap_or(0);
        let indexed_tags: i64 = conn
            .query_row("SELECT count(*) FROM message_tags", [], |row| row.get(0))
            .unwrap_or(0);
        if indexed == 0 || indexed_tags == 0 {
            if let Err(error) = backfill_message_index(&conn) {
                tracing::warn!(%error, "indexation initiale des messages impossible");
            }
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
                "SELECT username, id, identity, transport, also_known, moved_to, display_name, summary, avatar_url, header_url, published, identity_secret FROM actors",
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
                    identity_secret: row.get(11)?,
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
            let signing = stored
                .identity_secret
                .as_deref()
                .and_then(|value| keys::IdentityKey::from_base64(value).ok())
                .filter(|key| key.verifying() == identity);

            let mut actor = Actor {
                username: stored.username,
                id: stored.id,
                identity,
                signing,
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
            "INSERT INTO actors (username, id, identity, transport, also_known, moved_to, display_name, summary, avatar_url, header_url, published, identity_secret)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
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
                published = excluded.published,
                identity_secret = excluded.identity_secret",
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
                published,
                actor.signing.as_ref().map(keys::IdentityKey::secret_base64)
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

    pub fn upsert_follower_profile(
        &self,
        actor_id: &str,
        handle: Option<&str>,
        display_name: Option<&str>,
        avatar_url: Option<&str>,
    ) -> Result<()> {
        let updated_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO follower_profiles (actor_id, handle, display_name, avatar_url, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(actor_id) DO UPDATE SET
                handle = COALESCE(excluded.handle, follower_profiles.handle),
                display_name = COALESCE(excluded.display_name, follower_profiles.display_name),
                avatar_url = COALESCE(excluded.avatar_url, follower_profiles.avatar_url),
                updated_at = excluded.updated_at",
            params![actor_id, handle, display_name, avatar_url, updated_at],
        )?;
        Ok(())
    }

    pub fn set_actor_activity(&self, actor_id: &str, last_activity_at: &str) -> Result<()> {
        self.conn()?.execute(
            "INSERT INTO follower_profiles (actor_id, last_activity_at, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(actor_id) DO UPDATE SET
                last_activity_at = excluded.last_activity_at,
                updated_at = excluded.updated_at",
            params![
                actor_id,
                last_activity_at,
                Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
            ],
        )?;
        Ok(())
    }

    pub fn follower_profile_dates(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("SELECT actor_id, updated_at FROM follower_profiles")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut dates = HashMap::new();
        for row in rows {
            let (actor_id, updated_at) = row?;
            dates.insert(actor_id, updated_at);
        }
        Ok(dates)
    }

    pub fn load_follower_profiles(&self) -> Result<HashMap<String, FollowerProfile>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT actor_id, handle, display_name, avatar_url, last_activity_at FROM follower_profiles",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                FollowerProfile {
                    handle: row.get(1)?,
                    display_name: row.get(2)?,
                    avatar_url: row.get(3)?,
                    last_activity_at: row.get(4)?,
                },
            ))
        })?;
        let mut profiles = HashMap::new();
        for row in rows {
            let (actor_id, profile) = row?;
            profiles.insert(actor_id, profile);
        }
        Ok(profiles)
    }

    pub fn search_known_actors(&self, needle: &str, limit: usize) -> Result<Vec<KnownActor>> {
        let needle = needle.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        let limit = limit as i64;
        let mut out = Vec::new();
        let mut seen = HashSet::new();

        let mut stmt = conn.prepare(
            "SELECT fp.actor_id, fp.handle, fp.display_name, fp.avatar_url, am.json
             FROM follower_profiles fp
             LEFT JOIN actor_meta am ON am.id = fp.actor_id
             WHERE instr(lower(fp.actor_id), ?1) > 0
                OR instr(lower(coalesce(fp.handle, '')), ?1) > 0
                OR instr(lower(coalesce(fp.display_name, '')), ?1) > 0
             ORDER BY fp.updated_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![needle, limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?;
        for row in rows {
            let (actor_id, handle, display_name, avatar_url, meta_json) = row?;
            if !seen.insert(actor_id.clone()) {
                continue;
            }
            let (meta_name, meta_icon) = parse_actor_meta(meta_json.as_deref());
            out.push(KnownActor {
                actor_id,
                handle,
                name: display_name.or(meta_name),
                icon: avatar_url.or(meta_icon),
            });
        }

        let mut stmt = conn.prepare(
            "SELECT am.id, fp.handle, fp.display_name, fp.avatar_url, am.json
             FROM actor_meta am
             LEFT JOIN follower_profiles fp ON fp.actor_id = am.id
             WHERE instr(lower(am.id), ?1) > 0 OR instr(lower(am.json), ?1) > 0
             ORDER BY am.fetched_at DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![needle, limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            if out.len() >= limit as usize {
                break;
            }
            let (actor_id, handle, display_name, avatar_url, meta_json) = row?;
            if !seen.insert(actor_id.clone()) {
                continue;
            }
            let (meta_name, meta_icon) = parse_actor_meta(Some(&meta_json));
            out.push(KnownActor {
                actor_id,
                handle,
                name: display_name.or(meta_name),
                icon: avatar_url.or(meta_icon),
            });
        }
        Ok(out)
    }

    /// Met à jour un total de collection connu (favoris/partages) dans les
    /// objets distants et le cache timeline, pour que les compteurs restent
    /// cohérents avec la liste chargée.
    pub fn update_reaction_total(&self, object_id: &str, field: &str, count: u64) -> Result<()> {
        if count == 0 || (field != "likes" && field != "shares") {
            return Ok(());
        }
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let remote_json: Option<String> = conn
            .query_row(
                "SELECT json FROM remote_objects WHERE id = ?1",
                params![object_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(json) = remote_json {
            if let Ok(mut object) = serde_json::from_str::<Value>(&json) {
                if apply_reaction_total(&mut object, field, count) {
                    conn.execute(
                        "UPDATE remote_objects SET json = ?1, fetched_at = ?2 WHERE id = ?3",
                        params![serde_json::to_string(&object)?, now, object_id],
                    )?;
                }
            }
        }
        let rows: Vec<(String, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT local_id, object_id, json FROM timeline_cache WHERE object_id = ?1",
            )?;
            let mapped = stmt.query_map(params![object_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row?);
            }
            rows
        };
        for (local_id, oid, json) in rows {
            let Ok(mut item) = serde_json::from_str::<Value>(&json) else {
                continue;
            };
            if apply_reaction_total_item(&mut item, object_id, field, count) {
                conn.execute(
                    "UPDATE timeline_cache SET json = ?1 WHERE local_id = ?2 AND object_id = ?3",
                    params![serde_json::to_string(&item)?, local_id, oid],
                )?;
            }
        }
        Ok(())
    }

    pub fn get_timeline_object(&self, object_id: &str) -> Result<Option<Value>> {
        let conn = self.conn()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM timeline_cache WHERE object_id = ?1 LIMIT 1",
                params![object_id],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => {
                let item: Value = serde_json::from_str(&json)?;
                Ok(item
                    .get("object")
                    .filter(|value| value.is_object())
                    .cloned()
                    .or_else(|| item.is_object().then_some(item)))
            }
            None => Ok(None),
        }
    }

    pub fn find_timeline_item_containing(&self, needle: &str) -> Result<Option<Value>> {
        let conn = self.conn()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM timeline_cache WHERE instr(json, ?1) > 0 ORDER BY published DESC LIMIT 1",
                params![needle],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => Ok(Some(
                serde_json::from_str(&json).context("élément de timeline SQLite invalide")?,
            )),
            None => Ok(None),
        }
    }

    pub fn upsert_session(
        &self,
        token: &str,
        actor_id: &str,
        expires_at: DateTime<Utc>,
    ) -> Result<()> {
        let expires = expires_at.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO sessions (token, actor_id, expires_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(token) DO UPDATE SET
                actor_id = excluded.actor_id,
                expires_at = excluded.expires_at",
            params![token, actor_id, expires],
        )?;
        Ok(())
    }

    pub fn delete_session(&self, token: &str) -> Result<()> {
        self.conn()?
            .execute("DELETE FROM sessions WHERE token = ?1", params![token])?;
        Ok(())
    }

    pub fn load_sessions(&self) -> Result<Vec<(String, String, DateTime<Utc>)>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("SELECT token, actor_id, expires_at FROM sessions")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (token, actor_id, expires_at) = row?;
            let expires = DateTime::parse_from_rfc3339(&expires_at)
                .with_context(|| format!("expiration de session invalide : {expires_at}"))?
                .with_timezone(&Utc);
            sessions.push((token, actor_id, expires));
        }
        Ok(sessions)
    }

    pub fn index_message(
        &self,
        object: &Value,
        name: Option<&str>,
        icon: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn()?;
        index_message_conn(&conn, object, name, icon)
    }

    pub fn remove_message(&self, object_id: &str) -> Result<()> {
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM message_fts WHERE object_id = ?1",
            params![object_id],
        )?;
        conn.execute(
            "DELETE FROM message_tags WHERE object_id = ?1",
            params![object_id],
        )?;
        Ok(())
    }

    pub fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<IndexedMessage>> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .filter_map(|part| {
                let cleaned: String = part
                    .chars()
                    .filter(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                (!cleaned.is_empty()).then(|| format!("{cleaned}*"))
            })
            .collect();
        if tokens.is_empty() {
            return Ok(Vec::new());
        }
        let match_query = tokens.join(" ");
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT object_id, actor, name, icon, content, published, object_json
             FROM message_fts WHERE message_fts MATCH ?1 LIMIT 500",
        )?;
        let rows = stmt.query_map(params![match_query], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        let mut messages = Vec::new();
        for row in rows {
            let (object_id, actor, name, icon, content, published, object_json) = row?;
            let Ok(object) = serde_json::from_str::<Value>(&object_json) else {
                continue;
            };
            messages.push(IndexedMessage {
                object_id,
                actor,
                name,
                icon,
                content,
                published,
                object,
            });
        }
        messages.sort_by(|left, right| right.published.cmp(&left.published));
        messages.truncate(limit);
        Ok(messages)
    }

    fn indexed_rows(
        conn: &Connection,
        sql: &str,
        param: String,
    ) -> Result<Vec<IndexedMessage>> {
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params![param], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?;
        let mut messages = Vec::new();
        for row in rows {
            let (object_id, actor, name, icon, content, published, object_json) = row?;
            let Ok(object) = serde_json::from_str::<Value>(&object_json) else {
                continue;
            };
            messages.push(IndexedMessage {
                object_id,
                actor,
                name,
                icon,
                content,
                published,
                object,
            });
        }
        Ok(messages)
    }

    pub fn posts_for_tag(&self, tag: &str, limit: usize) -> Result<Vec<IndexedMessage>> {
        let conn = self.conn()?;
        let mut messages = Self::indexed_rows(
            &conn,
            "SELECT object_id, actor, name, icon, content, published, object_json
             FROM message_tags WHERE tag = ?1
             ORDER BY published DESC LIMIT 500",
            tag.to_lowercase(),
        )?;
        messages.truncate(limit);
        Ok(messages)
    }

    pub fn search_tagged_posts(&self, needle: &str, limit: usize) -> Result<Vec<IndexedMessage>> {
        let conn = self.conn()?;
        let pattern = format!("%{}%", needle.to_lowercase());
        let mut messages = Self::indexed_rows(
            &conn,
            "SELECT object_id, actor, name, icon, content, published, object_json
             FROM message_tags WHERE tag LIKE ?1
             GROUP BY object_id
             ORDER BY MAX(published) DESC LIMIT 500",
            pattern,
        )?;
        messages.sort_by(|left, right| right.published.cmp(&left.published));
        messages.truncate(limit);
        Ok(messages)
    }

    pub fn hashtag_suggestions(&self, prefix: &str, limit: usize) -> Result<Vec<(String, u64)>> {
        let conn = self.conn()?;
        let pattern = format!("{}%", prefix.to_lowercase());
        let mut stmt = conn.prepare(
            "SELECT tag, count(*) FROM message_tags WHERE tag LIKE ?1
             GROUP BY tag ORDER BY count(*) DESC, tag ASC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?.max(0) as u64))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn hashtag_counts(&self, needle: &str) -> Result<Vec<(String, u64)>> {
        let conn = self.conn()?;
        let pattern = format!("%{}%", needle.to_lowercase());
        let mut stmt = conn.prepare(
            "SELECT tag, count(*) FROM message_tags WHERE tag LIKE ?1
             GROUP BY tag ORDER BY count(*) DESC, tag ASC",
        )?;
        let rows = stmt.query_map(params![pattern], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?.max(0) as u64))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn insert_notification(
        &self,
        local_id: &str,
        id: &str,
        kind: &str,
        actor: &str,
        object_id: Option<&str>,
        activity: &Value,
        created_at: &str,
    ) -> Result<()> {
        let json = serde_json::to_string(activity)?;
        self.conn()?.execute(
            "INSERT OR IGNORE INTO notifications
                (local_id, id, kind, actor, object_id, activity, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![local_id, id, kind, actor, object_id, json, created_at],
        )?;
        Ok(())
    }

    pub fn list_notifications(
        &self,
        local_id: &str,
        limit: usize,
    ) -> Result<Vec<NotificationRecord>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, kind, actor, object_id, activity, created_at, read_at
             FROM notifications
             WHERE local_id = ?1
             ORDER BY created_at DESC, id DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![local_id, limit as i64], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, actor, object_id, activity_json, created_at, read_at) = row?;
            let activity = serde_json::from_str(&activity_json)
                .context("activité de notification SQLite invalide")?;
            out.push(NotificationRecord {
                id,
                kind,
                actor,
                object_id,
                activity,
                created_at,
                read: read_at.is_some(),
            });
        }
        Ok(out)
    }

    pub fn unread_notifications(&self, local_id: &str) -> Result<u64> {
        let count: i64 = self.conn()?.query_row(
            "SELECT count(*) FROM notifications WHERE local_id = ?1 AND read_at IS NULL",
            params![local_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as u64)
    }

    pub fn delete_follow_notifications(&self, local_id: &str, actor: &str) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM notifications
             WHERE local_id = ?1 AND kind = 'follow' AND actor = ?2",
            params![local_id, actor],
        )?;
        Ok(())
    }

    pub fn mark_notification_read(&self, local_id: &str, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "UPDATE notifications SET read_at = ?3
             WHERE local_id = ?1 AND id = ?2 AND read_at IS NULL",
            params![local_id, id, now],
        )?;
        Ok(())
    }

    pub fn mark_all_notifications_read(&self, local_id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "UPDATE notifications SET read_at = ?2
             WHERE local_id = ?1 AND read_at IS NULL",
            params![local_id, now],
        )?;
        Ok(())
    }

    pub fn make_sessions_non_expiring(&self) -> Result<()> {
        self.conn()?.execute(
            "UPDATE sessions SET expires_at = '9999-12-31T23:59:59Z'",
            [],
        )?;
        Ok(())
    }

    pub fn prune_sessions(&self, now: DateTime<Utc>) -> Result<()> {
        let cutoff = now.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?
            .execute("DELETE FROM sessions WHERE expires_at <= ?1", params![cutoff])?;
        Ok(())
    }

    pub fn get_fresh_thread(&self, focus_id: &str, max_age_secs: i64) -> Result<Option<Vec<Value>>> {
        let conn = self.conn()?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT json, fetched_at FROM thread_cache WHERE focus_id = ?1",
                params![focus_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((json, fetched_at)) = row else {
            return Ok(None);
        };
        let Ok(fetched) = DateTime::parse_from_rfc3339(&fetched_at) else {
            return Ok(None);
        };
        if Utc::now() - fetched.with_timezone(&Utc) > chrono::Duration::seconds(max_age_secs) {
            return Ok(None);
        }
        let items: Vec<Value> = serde_json::from_str(&json).context("fil SQLite invalide")?;
        Ok(Some(items))
    }

    pub fn upsert_thread(&self, focus_id: &str, items: &[Value]) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(items)?;
        self.conn()?.execute(
            "INSERT INTO thread_cache (focus_id, json, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(focus_id) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![focus_id, json, fetched_at],
        )?;
        Ok(())
    }

    pub fn clear_thread_cache(&self) -> Result<()> {
        self.conn()?.execute("DELETE FROM thread_cache", [])?;
        Ok(())
    }

    pub fn clear_thread_cache_for(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = self.conn()?;
        for id in ids {
            conn.execute(
                "DELETE FROM thread_cache WHERE focus_id = ?1 OR instr(json, ?1) > 0",
                params![id],
            )?;
        }
        Ok(())
    }

    pub fn get_fresh_thread_containing(
        &self,
        object_id: &str,
        max_age_secs: i64,
    ) -> Result<Option<Vec<Value>>> {
        let conn = self.conn()?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT json, fetched_at FROM thread_cache
                 WHERE focus_id = ?1 OR instr(json, ?1) > 0
                 ORDER BY fetched_at DESC LIMIT 1",
                params![object_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((json, fetched_at)) = row else {
            return Ok(None);
        };
        let Ok(fetched) = DateTime::parse_from_rfc3339(&fetched_at) else {
            return Ok(None);
        };
        if Utc::now() - fetched.with_timezone(&Utc) > chrono::Duration::seconds(max_age_secs) {
            return Ok(None);
        }
        Ok(Some(serde_json::from_str(&json)?))
    }

    pub fn prune_thread_cache(&self, older_than: DateTime<Utc>) -> Result<()> {
        let cutoff = older_than.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?
            .execute("DELETE FROM thread_cache WHERE fetched_at < ?1", params![cutoff])?;
        Ok(())
    }

    pub fn get_actor_meta(&self, id: &str) -> Result<Option<Value>> {
        let conn = self.conn()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM actor_meta WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => Ok(Some(
                serde_json::from_str(&json).context("métadonnées d'acteur SQLite invalides")?,
            )),
            None => Ok(None),
        }
    }

    pub fn upsert_actor_meta(&self, id: &str, value: &Value) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(value)?;
        self.conn()?.execute(
            "INSERT INTO actor_meta (id, json, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![id, json, fetched_at],
        )?;
        Ok(())
    }

    pub fn get_remote_object(&self, id: &str) -> Result<Option<Value>> {
        let conn = self.conn()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM remote_objects WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => Ok(Some(
                serde_json::from_str(&json).context("objet distant SQLite invalide")?,
            )),
            None => Ok(None),
        }
    }

    pub fn upsert_remote_object(&self, id: &str, value: &Value) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(value)?;
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO remote_objects (id, json, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![id, json, fetched_at],
        )?;
        let note = if value["type"].as_str() == Some("Create") {
            value.get("object").filter(|object| object.is_object())
        } else if value["type"].as_str() == Some("Note") {
            Some(value)
        } else {
            None
        };
        if let Some(note) = note {
            if let Err(error) = index_message_conn(&conn, note, None, None) {
                tracing::debug!(%error, "objet distant non indexé");
            }
        }
        Ok(())
    }

    pub fn claim_quote_request(
        &self,
        request_id: &str,
        local_id: &str,
        object_id: &str,
    ) -> Result<bool> {
        let conn = self.conn()?;
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let changed = conn.execute(
            "INSERT OR IGNORE INTO quote_requests (request_id, local_id, object_id, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![request_id, local_id, object_id, now],
        )?;
        Ok(changed > 0)
    }

    pub fn complete_quote_request(&self, request_id: &str) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM quote_requests WHERE request_id = ?1",
            params![request_id],
        )?;
        Ok(())
    }

    pub fn get_legacy_object(&self, legacy_uri: &str) -> Result<Option<String>> {
        let conn = self.conn()?;
        Ok(conn
            .query_row(
                "SELECT object_id FROM legacy_objects WHERE legacy_uri = ?1",
                params![legacy_uri],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn emails_for_actor(&self, actor_id: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT email, verified_at FROM email_accounts WHERE actor_id = ?1 ORDER BY verified_at",
        )?;
        let rows = stmt.query_map(params![actor_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn actors_for_email(&self, email: &str) -> Result<Vec<String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT actor_id FROM email_accounts WHERE email = ?1 ORDER BY actor_id",
        )?;
        let rows = stmt.query_map(params![email], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn linked_actors_for_actor(&self, actor_id: &str) -> Result<Vec<String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT e2.actor_id
             FROM email_accounts e1
             JOIN email_accounts e2 ON e2.email = e1.email
             WHERE e1.actor_id = ?1
             ORDER BY e2.actor_id",
        )?;
        let rows = stmt.query_map(params![actor_id], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            items.push(row?);
        }
        Ok(items)
    }

    pub fn upsert_actor_email(&self, email: &str, actor_id: &str) -> Result<()> {
        let verified_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO email_accounts (email, actor_id, verified_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(email, actor_id) DO UPDATE SET
                verified_at = excluded.verified_at",
            params![email, actor_id, verified_at],
        )?;
        Ok(())
    }

    pub fn insert_email_login(
        &self,
        token: &str,
        email: &str,
        actor_id: Option<&str>,
        purpose: &str,
        code: &str,
        browser_token: &str,
        expires_at: &str,
    ) -> Result<()> {
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO email_logins (token, email, actor_id, purpose, code, browser_token, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                token,
                email,
                actor_id,
                purpose,
                code,
                browser_token,
                created_at,
                expires_at
            ],
        )?;
        Ok(())
    }

    pub fn confirm_email_login(
        &self,
        token: &str,
        code: Option<&str>,
        browser_token: Option<&str>,
    ) -> Result<EmailLoginOutcome> {
        let conn = self.conn()?;
        let row: Option<(
            String,
            Option<String>,
            String,
            String,
            String,
            String,
            Option<String>,
        )> = conn
            .query_row(
                "SELECT email, actor_id, purpose, expires_at, code, browser_token, confirmed_at
                 FROM email_logins WHERE token = ?1",
                params![token],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((email, actor_id, purpose, expires_at, stored_code, stored_browser, confirmed_at)) =
            row
        else {
            return Ok(EmailLoginOutcome::Invalid);
        };
        let expires = DateTime::parse_from_rfc3339(&expires_at)
            .context("date d'expiration invalide")
            .map(|value| value.with_timezone(&Utc))?;
        if expires <= Utc::now() {
            return Ok(EmailLoginOutcome::Invalid);
        }
        let same_browser = browser_token
            .map(|value| !value.is_empty() && value == stored_browser)
            .unwrap_or(false);
        let valid_code = code
            .map(|value| !value.trim().is_empty() && value.trim() == stored_code)
            .unwrap_or(false);
        if !same_browser && !valid_code {
            return Ok(EmailLoginOutcome::CodeRequired);
        }
        // Confirmation idempotente : si le navigateur a bien été confirmé mais
        // que la page a été rechargée avant d'appliquer la session, on renvoie
        // le même résultat au lieu de perdre le lien.
        if confirmed_at.is_some() {
            return Ok(EmailLoginOutcome::Confirmed {
                email,
                actor_id,
                purpose,
            });
        }
        let confirmed_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        conn.execute(
            "UPDATE email_logins SET confirmed_at = ?1 WHERE token = ?2",
            params![confirmed_at, token],
        )?;
        let actor_id = if purpose == "link" {
            if let Some(actor_id) = actor_id.as_deref() {
                let verified_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                conn.execute(
                    "INSERT INTO email_accounts (email, actor_id, verified_at)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT(email, actor_id) DO UPDATE SET
                        verified_at = excluded.verified_at",
                    params![email, actor_id, verified_at],
                )?;
            }
            actor_id
        } else {
            actor_id
        };
        Ok(EmailLoginOutcome::Confirmed {
            email,
            actor_id,
            purpose,
        })
    }

    pub fn enqueue_mail(&self, to_address: &str, subject: &str, body: &str) -> Result<()> {
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO mail_outbox (to_address, subject, body, created_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![to_address, subject, body, created_at],
        )?;
        Ok(())
    }

    pub fn get_link_preview(&self, url: &str) -> Result<Option<Value>> {
        let conn = self.conn()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT json FROM link_previews WHERE url = ?1",
                params![url],
                |row| row.get(0),
            )
            .optional()?;
        match json {
            Some(json) => Ok(Some(
                serde_json::from_str(&json).context("aperçu SQLite invalide")?,
            )),
            None => Ok(None),
        }
    }

    pub fn upsert_link_preview(&self, url: &str, preview: &Value) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(preview)?;
        self.conn()?.execute(
            "INSERT INTO link_previews (url, json, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(url) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![url, json, fetched_at],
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

    pub fn delete_following(&self, local_id: &str, target_id: &str) -> Result<()> {
        self.conn()?.execute(
            "DELETE FROM following WHERE local_id = ?1 AND target_id = ?2",
            params![local_id, target_id],
        )?;
        Ok(())
    }

    pub fn insert_timeline_item(
        &self,
        local_id: &str,
        object_id: &str,
        published: &str,
        item: &Value,
    ) -> Result<()> {
        let conn = self.conn()?;
        let already_cached: bool = conn.query_row(
            "SELECT EXISTS(
                SELECT 1 FROM timeline_cache WHERE local_id = ?1 AND object_id = ?2
             )",
            params![local_id, object_id],
            |row| row.get(0),
        )?;
        if already_cached {
            return Ok(());
        }
        let actor_id = timeline_item_actor(item);
        conn.execute(
            "INSERT OR REPLACE INTO timeline_cache (local_id, object_id, published, json, actor_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                local_id,
                object_id,
                published,
                serde_json::to_string(item)?,
                actor_id
            ],
        )?;
        let note = if item["type"].as_str() == Some("Create") {
            item.get("object").filter(|value| value.is_object())
        } else if item["type"].as_str() == Some("Note") {
            Some(item)
        } else {
            None
        };
        if let Some(note) = note {
            let name = item["_actor"]["name"].as_str();
            let icon = item["_actor"]["icon"].as_str();
            if let Err(error) = index_message_conn(&conn, note, name, icon) {
                tracing::debug!(%error, "message de timeline non indexé");
            }
        }
        Ok(())
    }

    pub fn timeline_object_ids(&self, local_id: &str) -> Result<HashSet<String>> {
        let conn = self.conn()?;
        let mut stmt =
            conn.prepare("SELECT object_id FROM timeline_cache WHERE local_id = ?1")?;
        let rows = stmt.query_map(params![local_id], |row| row.get::<_, String>(0))?;
        let mut ids = HashSet::new();
        for row in rows {
            ids.insert(row?);
        }
        Ok(ids)
    }

    pub fn load_timeline_items(&self, local_id: &str, limit: usize) -> Result<Vec<Value>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT json FROM timeline_cache WHERE local_id = ?1 ORDER BY published DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![local_id, limit as i64], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            let json = row?;
            if let Ok(value) = serde_json::from_str(&json) {
                items.push(value);
            }
        }
        Ok(items)
    }

    pub fn load_timeline_items_for_accounts(
        &self,
        local_id: &str,
        accounts: &[String],
        limit: usize,
    ) -> Result<Vec<Value>> {
        if accounts.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        let placeholders = std::iter::repeat("?")
            .take(accounts.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT json FROM timeline_cache
             WHERE local_id = ?1 AND actor_id IN ({placeholders})
             ORDER BY published DESC LIMIT ?{}",
            accounts.len() + 2
        );
        let mut values: Vec<String> = Vec::new();
        let mut params_vec: Vec<&dyn rusqlite::ToSql> = Vec::new();
        let limit_i64 = limit as i64;
        values.push(local_id.to_string());
        values.extend(accounts.iter().cloned());
        for value in &values {
            params_vec.push(value);
        }
        params_vec.push(&limit_i64);
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_vec.as_slice(), |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for row in rows {
            let json = row?;
            if let Ok(value) = serde_json::from_str(&json) {
                items.push(value);
            }
        }
        Ok(items)
    }

    pub fn timeline_has_actor(&self, local_id: &str, actor_id: &str) -> Result<bool> {
        let conn = self.conn()?;
        let found: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM timeline_cache WHERE local_id = ?1 AND actor_id = ?2)",
            params![local_id, actor_id],
            |row| row.get(0),
        )?;
        Ok(found)
    }

    pub fn record_timeline_backfill(&self, local_id: &str, actor_id: &str) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?.execute(
            "INSERT INTO timeline_backfill (local_id, actor_id, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(local_id, actor_id) DO UPDATE SET fetched_at = excluded.fetched_at",
            params![local_id, actor_id, fetched_at],
        )?;
        Ok(())
    }

    pub fn timeline_backfill_recent(
        &self,
        local_id: &str,
        actor_id: &str,
        max_age_secs: i64,
    ) -> Result<bool> {
        let conn = self.conn()?;
        let fetched_at: Option<String> = conn
            .query_row(
                "SELECT fetched_at FROM timeline_backfill WHERE local_id = ?1 AND actor_id = ?2",
                params![local_id, actor_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(fetched_at) = fetched_at else {
            return Ok(false);
        };
        let Ok(fetched) = DateTime::parse_from_rfc3339(&fetched_at) else {
            return Ok(false);
        };
        Ok(Utc::now() - fetched.with_timezone(&Utc)
            <= chrono::Duration::seconds(max_age_secs))
    }

    pub fn delete_timeline_object(&self, object_id: &str) -> Result<usize> {
        let removed = self.conn()?.execute(
            "DELETE FROM timeline_cache WHERE object_id = ?1 OR instr(json, ?1) > 0",
            params![object_id],
        )?;
        Ok(removed)
    }

    pub fn update_timeline_object(&self, object: &Value) -> Result<usize> {
        let Some(object_id) = object.get("id").and_then(Value::as_str) else {
            return Ok(0);
        };
        let conn = self.conn()?;
        let rows: Vec<(String, String, String)> = {
            let mut stmt = conn.prepare(
                "SELECT local_id, object_id, json FROM timeline_cache
                 WHERE object_id = ?1 OR instr(json, ?1) > 0",
            )?;
            let mapped = stmt.query_map(params![object_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row?);
            }
            rows
        };
        let mut updated = 0usize;
        for (local_id, cached_id, json) in rows {
            let Ok(mut item) = serde_json::from_str::<Value>(&json) else {
                continue;
            };
            let matches = item.get("object").map(|value| {
                value.get("id").and_then(Value::as_str) == Some(object_id)
            }).unwrap_or(false);
            if !matches {
                continue;
            }
            item["object"] = object.clone();
            conn.execute(
                "UPDATE timeline_cache SET json = ?1 WHERE local_id = ?2 AND object_id = ?3",
                params![serde_json::to_string(&item)?, local_id, cached_id],
            )?;
            updated += 1;
        }
        Ok(updated)
    }

    fn fresh_cache_json(
        &self,
        query: &str,
        params: &[&dyn rusqlite::ToSql],
        max_age_secs: i64,
    ) -> Result<Option<String>> {
        let conn = self.conn()?;
        let row: Option<(String, String)> = conn
            .query_row(query, params, |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((json, fetched_at)) = row else {
            return Ok(None);
        };
        let Ok(fetched) = DateTime::parse_from_rfc3339(&fetched_at) else {
            return Ok(None);
        };
        if Utc::now() - fetched.with_timezone(&Utc) > chrono::Duration::seconds(max_age_secs) {
            return Ok(None);
        }
        Ok(Some(json))
    }

    pub fn get_fresh_profile_posts(
        &self,
        actor_id: &str,
        max_age_secs: i64,
    ) -> Result<Option<Vec<Value>>> {
        let Some(json) = self.fresh_cache_json(
            "SELECT json, fetched_at FROM profile_posts_cache WHERE actor_id = ?1",
            params![actor_id],
            max_age_secs,
        )? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&json)?))
    }

    pub fn upsert_profile_posts(&self, actor_id: &str, items: &[Value]) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(items)?;
        self.conn()?.execute(
            "INSERT INTO profile_posts_cache (actor_id, json, fetched_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(actor_id) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![actor_id, json, fetched_at],
        )?;
        Ok(())
    }

    pub fn get_fresh_reactions(
        &self,
        object_id: &str,
        kind: &str,
        max_age_secs: i64,
    ) -> Result<Option<Vec<Value>>> {
        let Some(json) = self.fresh_cache_json(
            "SELECT json, fetched_at FROM reactions_cache
             WHERE object_id = ?1 AND kind = ?2",
            params![object_id, kind],
            max_age_secs,
        )? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&json)?))
    }

    pub fn upsert_reactions(&self, object_id: &str, kind: &str, items: &[Value]) -> Result<()> {
        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let json = serde_json::to_string(items)?;
        self.conn()?.execute(
            "INSERT INTO reactions_cache (object_id, kind, json, fetched_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(object_id, kind) DO UPDATE SET
                json = excluded.json,
                fetched_at = excluded.fetched_at",
            params![object_id, kind, json, fetched_at],
        )?;
        Ok(())
    }

    pub fn create_list(&self, local_id: &str, name: &str) -> Result<i64> {
        let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO lists (local_id, name, created_at) VALUES (?1, ?2, ?3)",
            params![local_id, name, created_at],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn rename_list(&self, local_id: &str, id: i64, name: &str) -> Result<bool> {
        let updated = self.conn()?.execute(
            "UPDATE lists SET name = ?1 WHERE id = ?2 AND local_id = ?3",
            params![name, id, local_id],
        )?;
        Ok(updated > 0)
    }

    pub fn delete_list(&self, local_id: &str, id: i64) -> Result<bool> {
        let conn = self.conn()?;
        let owned: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM lists WHERE id = ?1 AND local_id = ?2)",
            params![id, local_id],
            |row| row.get(0),
        )?;
        if !owned {
            return Ok(false);
        }
        conn.execute("DELETE FROM list_accounts WHERE list_id = ?1", params![id])?;
        conn.execute(
            "DELETE FROM lists WHERE id = ?1 AND local_id = ?2",
            params![id, local_id],
        )?;
        Ok(true)
    }

    pub fn load_lists(&self, local_id: &str) -> Result<Vec<(i64, String, String)>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, created_at FROM lists WHERE local_id = ?1 ORDER BY name COLLATE NOCASE, id",
        )?;
        let rows = stmt.query_map(params![local_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut lists = Vec::new();
        for row in rows {
            lists.push(row?);
        }
        Ok(lists)
    }

    pub fn list_owned_by(&self, local_id: &str, id: i64) -> Result<bool> {
        let conn = self.conn()?;
        let owned: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM lists WHERE id = ?1 AND local_id = ?2)",
            params![id, local_id],
            |row| row.get(0),
        )?;
        Ok(owned)
    }

    pub fn list_name_exists(&self, local_id: &str, name: &str, except_id: Option<i64>) -> Result<bool> {
        let conn = self.conn()?;
        let exists: bool = match except_id {
            Some(id) => conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM lists WHERE local_id = ?1 AND name = ?2 AND id != ?3)",
                params![local_id, name, id],
                |row| row.get(0),
            )?,
            None => conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM lists WHERE local_id = ?1 AND name = ?2)",
                params![local_id, name],
                |row| row.get(0),
            )?,
        };
        Ok(exists)
    }

    pub fn list_accounts(&self, local_id: &str, list_id: i64) -> Result<Vec<String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT list_accounts.actor_id
             FROM list_accounts
             JOIN lists ON lists.id = list_accounts.list_id
             WHERE lists.local_id = ?1 AND lists.id = ?2
             ORDER BY list_accounts.added_at, list_accounts.actor_id",
        )?;
        let rows = stmt.query_map(params![local_id, list_id], |row| row.get::<_, String>(0))?;
        let mut accounts = Vec::new();
        for row in rows {
            accounts.push(row?);
        }
        Ok(accounts)
    }

    pub fn add_list_account(&self, local_id: &str, list_id: i64, actor_id: &str) -> Result<bool> {
        if !self.list_owned_by(local_id, list_id)? {
            return Ok(false);
        }
        let added_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        let inserted = self.conn()?.execute(
            "INSERT OR IGNORE INTO list_accounts (list_id, actor_id, added_at)
             VALUES (?1, ?2, ?3)",
            params![list_id, actor_id, added_at],
        )?;
        Ok(inserted > 0)
    }

    pub fn remove_list_account(&self, local_id: &str, list_id: i64, actor_id: &str) -> Result<bool> {
        if !self.list_owned_by(local_id, list_id)? {
            return Ok(false);
        }
        let removed = self.conn()?.execute(
            "DELETE FROM list_accounts WHERE list_id = ?1 AND actor_id = ?2",
            params![list_id, actor_id],
        )?;
        Ok(removed > 0)
    }

    pub fn delete_activity(&self, id: &str) -> Result<()> {
        self.conn()?
            .execute("DELETE FROM activities WHERE id = ?1", params![id])?;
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
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO activities (id, actor_id, direction, at, json)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![record.id, actor_id, direction, at, json],
        )?;
        let activity = &record.activity;
        let note = if activity["type"].as_str() == Some("Create") {
            activity.get("object").filter(|value| value.is_object())
        } else if activity["type"].as_str() == Some("Note") {
            Some(activity)
        } else {
            None
        };
        if let Some(note) = note {
            if let Err(error) = index_message_conn(&conn, note, None, None) {
                tracing::debug!(%error, "message d'activité non indexé");
            }
        }
        Ok(())
    }

    /// Purge les caches distants anciens et les entrées de recherche
    /// devenues orphelines, en conservant les objets locaux.
    pub fn prune_caches(&self, cutoff: DateTime<Utc>, local_prefix: &str) -> Result<usize> {
        let cutoff = cutoff.to_rfc3339_opts(SecondsFormat::Secs, true);
        let conn = self.conn()?;
        let mut removed = 0usize;
        removed += conn.execute(
            "DELETE FROM timeline_cache WHERE published < ?1",
            params![cutoff],
        )?;
        removed += conn.execute(
            "DELETE FROM remote_objects WHERE fetched_at < ?1",
            params![cutoff],
        )?;
        removed += conn.execute(
            "DELETE FROM link_previews WHERE fetched_at < ?1",
            params![cutoff],
        )?;
        removed += conn.execute(
            "DELETE FROM profile_posts_cache WHERE fetched_at < ?1",
            params![cutoff],
        )?;
        removed += conn.execute(
            "DELETE FROM reactions_cache WHERE fetched_at < ?1",
            params![cutoff],
        )?;
        for table in ["message_fts", "message_tags"] {
            let sql = format!(
                "DELETE FROM {table}
                 WHERE substr(object_id, 1, length(?1)) != ?1
                   AND object_id NOT IN (SELECT object_id FROM timeline_cache)
                   AND object_id NOT IN (SELECT id FROM remote_objects)"
            );
            removed += conn.execute(&sql, params![local_prefix])?;
        }
        Ok(removed)
    }

    pub fn vacuum(&self) -> Result<()> {
        let conn = self.conn()?;
        conn.execute_batch("VACUUM")?;
        conn.execute_batch("PRAGMA optimize")?;
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(())
    }

    pub fn prune(&self, cutoff: DateTime<Utc>) -> Result<()> {
        let cutoff = cutoff.to_rfc3339_opts(SecondsFormat::Secs, true);
        self.conn()?
            .execute("DELETE FROM activities WHERE at < ?1", params![cutoff])?;
        Ok(())
    }
}
