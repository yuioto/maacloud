//! Relay state contains packet bytes and routing metadata only.
use crate::{DOMAIN, HEADER, KEM, MAX_BODY, RESULT, SIG, identity::encode};
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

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
            PRIMARY KEY(node,id));
        CREATE INDEX IF NOT EXISTS expiry ON packets(expires);",
        )?;
        Ok(Self(db))
    }
    pub fn exchange(&mut self, node: &str, op: &str, body: &[u8], now: i64) -> Result<Vec<u8>> {
        let db = &mut self.0;
        db.execute("DELETE FROM packets WHERE expires<=?", [now])?;
        let mut result = vec![];
        match op {
            "submit" => {
                let (raw, expiry) = route(DOMAIN, body, now)?;
                let n: i64 =
                    db.query_row("SELECT count(*) FROM packets WHERE node=?", [node], |r| {
                        r.get(0)
                    })?;
                ensure!(n < 64, "queue full");
                db.execute(
                    "INSERT INTO packets(node,id,expires,command) VALUES(?,?,?,?)",
                    params![node, encode(raw), expiry, body],
                )?;
            }
            "poll" => {
                db.execute("INSERT INTO nodes VALUES(?,?) ON CONFLICT(node) DO UPDATE SET seen=excluded.seen WHERE seen<excluded.seen",params![node,now])?;
                result=db.query_row("UPDATE packets SET lease=?1+10 WHERE rowid=(SELECT rowid FROM packets WHERE node=?2 AND reply IS NULL AND lease<=?1 ORDER BY rowid LIMIT 1) RETURNING command",params![now,node],|r|r.get(0)).optional()?.unwrap_or_default();
            }
            "reply" => {
                let (raw, expiry) = route(RESULT, body, now)?;
                let n=db.execute("UPDATE packets SET reply=? WHERE node=? AND id=? AND expires=? AND (reply IS NULL OR reply=?)",params![body,node,encode(raw),expiry,body])?;
                ensure!(n == 1, "unknown ticket");
            }
            "result" => {
                result = db
                    .query_row(
                        "SELECT reply FROM packets WHERE node=? AND id=? AND reply IS NOT NULL",
                        params![node, std::str::from_utf8(body)?],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or_default()
            }
            "seen" => {
                let seen: i64 = db
                    .query_row("SELECT seen FROM nodes WHERE node=?", [node], |r| r.get(0))
                    .optional()?
                    .unwrap_or(0);
                result = seen.to_string().into_bytes();
            }
            _ => anyhow::bail!("unknown operation"),
        }
        Ok(result)
    }
}
