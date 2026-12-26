//! Relay state contains packet bytes and routing metadata only.
use crate::{
    DOMAIN, HEADER, KEM, MAX_BODY, RESULT, SIG,
    identity::{DELEGATES, encode, field, read, valid},
};
use anyhow::{Result, anyhow, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};

/// The coordination service never needs a signing or decryption key.
/// Implementations must scope every operation by node and lease polls atomically.
pub trait RelayBackend: Send + Sync + 'static {
    fn token_digest(&self, node: &str, role: &str) -> Result<String>;
    fn exchange(&self, node: &str, op: &str, body: &[u8], now: i64) -> Result<Vec<u8>>;
}

pub struct LocalRelay {
    profiles: PathBuf,
    queue: Mutex<Queue>,
}

impl LocalRelay {
    pub fn load(root: &Path) -> Result<Self> {
        let profiles = root.canonicalize()?;
        let queue = Mutex::new(Queue::load(&profiles.join("relay.sqlite"))?);
        Ok(Self { profiles, queue })
    }
}

impl RelayBackend for LocalRelay {
    fn token_digest(&self, node: &str, role: &str) -> Result<String> {
        ensure!(valid(node), "invalid profile");
        let name = match role {
            "client" | "agent" => format!("{node}.secret.json"),
            role if role == "fleet" || DELEGATES.contains(&role) => {
                format!("{node}.{role}.secret.json")
            }
            _ => anyhow::bail!("invalid role"),
        };
        let profile = read(&self.profiles.join(name))?;
        ensure!(profile["node"] == node, "profile");
        Ok(field(&profile, role)?.to_owned())
    }

    fn exchange(&self, node: &str, op: &str, body: &[u8], now: i64) -> Result<Vec<u8>> {
        self.queue
            .lock()
            .map_err(|_| anyhow!("database"))?
            .exchange(node, op, body, now)
    }
}

pub struct Queue(Connection);

fn route<'a>(domain: &[u8], bytes: &'a [u8], now: i64) -> Result<(&'a [u8], i64)> {
    let min = domain.len() + HEADER + KEM + SIG + 16;
    ensure!(
        (min..=min + MAX_BODY).contains(&bytes.len()) && bytes.starts_with(domain),
        "framing"
    );
    let fields = &bytes[domain.len()..];
    let expires = i64::from_be_bytes(fields[24..32].try_into()?);
    ensure!(expires > now && expires <= now + 60, "expired");
    Ok((&fields[..16], expires))
}
impl Queue {
    pub fn load(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS nodes(node TEXT PRIMARY KEY,seen INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS packets(
            node TEXT NOT NULL,id TEXT NOT NULL,expires INTEGER NOT NULL,
            lease INTEGER DEFAULT 0,command BLOB NOT NULL,reply BLOB,
            fetched INTEGER NOT NULL DEFAULT 0,
            PRIMARY KEY(node,id));
        CREATE INDEX IF NOT EXISTS expiry ON packets(expires);",
        )?;
        if !db.column_exists(None, "packets", "fetched")? {
            db.execute_batch("ALTER TABLE packets ADD COLUMN fetched INTEGER NOT NULL DEFAULT 0")?;
        }
        if !db.column_exists(None, "nodes", "attention")? {
            db.execute_batch("ALTER TABLE nodes ADD COLUMN attention INTEGER NOT NULL DEFAULT 0")?;
        }
        if !db.column_exists(None, "nodes", "wake")? {
            db.execute_batch("ALTER TABLE nodes ADD COLUMN wake INTEGER NOT NULL DEFAULT 0")?;
        }
        Ok(Self(db))
    }
    pub fn exchange(&mut self, node: &str, op: &str, body: &[u8], now: i64) -> Result<Vec<u8>> {
        let db = &mut self.0;
        db.execute("DELETE FROM packets WHERE expires<=?", [now])?;
        let mut result = vec![];
        match op {
            "submit" => {
                let (raw, expiry) = route(DOMAIN, body, now)?;
                let id = encode(raw);
                let tx = db.transaction()?;
                let n: i64 =
                    tx.query_row("SELECT count(*) FROM packets WHERE node=?", [node], |r| {
                        r.get(0)
                    })?;
                if n >= 64 {
                    // Status polling must not crowd out a stop request. Only
                    // recycle a reply already served to this node's client.
                    let freed = tx.execute(
                        "DELETE FROM packets WHERE rowid=(
                         SELECT rowid FROM packets WHERE node=? AND id<>?
                         AND fetched=1 AND reply IS NOT NULL ORDER BY rowid LIMIT 1)",
                        params![node, id],
                    )?;
                    ensure!(freed == 1, "queue full");
                }
                tx.execute(
                    "INSERT INTO packets(node,id,expires,command) VALUES(?,?,?,?)",
                    params![node, id, expiry, body],
                )?;
                tx.commit()?;
            }
            "demand" => {
                // Observing capacity must never lease a packet or imply that
                // an execution node has checked in.
                ensure!(body.is_empty(), "unexpected request body");
                let needed:bool=db.query_one(
                    "SELECT EXISTS(SELECT 1 FROM packets WHERE node=?1 AND reply IS NULL AND lease<=?2)
                     OR EXISTS(SELECT 1 FROM nodes WHERE node=?1 AND wake>0 AND wake<=?2)",
                    params![node,now],|r|r.get(0))?;
                result.push(if needed { b'1' } else { b'0' });
            }
            "sleep" => {
                let wake = i64::from_be_bytes(body.try_into()?);
                ensure!(
                    wake == 0 || (wake > now && wake <= now + 367 * 86400),
                    "invalid wake time"
                );
                // Check again in the same statement that marks a node asleep.
                // A later submit immediately makes demand visible to the fleet.
                let n = db.execute(
                    "UPDATE nodes SET seen=0,wake=?3 WHERE node=?1 AND NOT EXISTS(
                       SELECT 1 FROM packets WHERE node=?1 AND reply IS NULL AND lease<=?2
                    )",
                    params![node, now, wake],
                )?;
                result.push(if n == 1 { b'1' } else { b'0' });
            }
            "poll" => {
                ensure!(matches!(body, b"" | b"1" | b"2" | b"3"), "invalid hint");
                let attention = matches!(body, b"1" | b"3");
                // A normal sleep replaces this deadline. An abrupt loss
                // leaves it intact, even if the controller also restarts.
                let wake = if matches!(body, b"2" | b"3") {
                    now.saturating_add(15)
                } else {
                    0
                };
                db.execute(
                    "INSERT INTO nodes(node,seen,attention,wake) VALUES(?,?,?,?) ON CONFLICT(node)
                     DO UPDATE SET seen=excluded.seen,attention=excluded.attention,wake=excluded.wake
                     WHERE seen<excluded.seen OR attention<>excluded.attention OR wake<>excluded.wake",
                    params![node, now, attention, wake],
                )?;
                result = db
                    .query_row(
                        "UPDATE packets SET lease=?1+10 WHERE rowid=(
                       SELECT rowid FROM packets WHERE node=?2 AND reply IS NULL
                       AND lease<=?1 ORDER BY rowid LIMIT 1
                     ) RETURNING command",
                        params![now, node],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_default();
            }
            "reply" => {
                let (raw, expiry) = route(RESULT, body, now)?;
                let n = db.execute(
                    "UPDATE packets SET reply=? WHERE node=? AND id=? AND expires=?
                     AND (reply IS NULL OR reply=?)",
                    params![body, node, encode(raw), expiry, body],
                )?;
                ensure!(n == 1, "unknown ticket");
            }
            "result" => {
                result = db
                    .query_row(
                        "UPDATE packets SET fetched=1
                         WHERE node=? AND id=? AND reply IS NOT NULL RETURNING reply",
                        params![node, std::str::from_utf8(body)?],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_default()
            }
            "attention" => {
                let pending: bool = db.query_one(
                    "SELECT EXISTS(SELECT 1 FROM nodes WHERE node=? AND attention=1)",
                    [node],
                    |r| r.get(0),
                )?;
                result.push(if pending { b'1' } else { b'0' });
            }
            "seen" => {
                let seen: Option<i64> = db
                    .query_row("SELECT seen FROM nodes WHERE node=?", [node], |r| r.get(0))
                    .optional()?;
                result = if body == b"state" && seen == Some(0) {
                    b"sleeping".to_vec()
                } else {
                    seen.unwrap_or(0).to_string().into_bytes()
                };
            }
            _ => anyhow::bail!("unknown operation"),
        }
        Ok(result)
    }
}
