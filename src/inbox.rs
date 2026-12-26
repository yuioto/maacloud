//! Local agent journal. Keep this file private and stable across restarts.
use crate::{DecapsulationKey, MlDsa65, VerifyingKey, open};
use anyhow::{Result, ensure};
use rusqlite::{Connection, params};
use std::path::Path;

pub struct Inbox(Connection);

impl Inbox {
    pub fn load(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        let mode: String = db.query_one("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        ensure!(mode == "wal", "WAL unavailable");
        db.execute_batch(
            "PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS processed_commands(
            id BLOB PRIMARY KEY CHECK(length(id)=16),
            expires INTEGER NOT NULL
        ) WITHOUT ROWID;",
        )?;
        Ok(Self(db))
    }

    /// Record before returning plaintext. A crash after commit may skip work but
    /// cannot dispatch the same ticket twice. Pass the agent's own Unix time.
    pub fn accept(
        &mut self,
        trusted: &VerifyingKey<MlDsa65>,
        recipient: &DecapsulationKey,
        now: u64,
        wire: &[u8],
    ) -> Result<(crate::Ticket, Vec<u8>)> {
        let (ticket, body) = open(trusted, recipient, now, wire)?;
        let tx = self.0.transaction()?;
        let inserted = tx.execute(
            "INSERT INTO processed_commands VALUES(?1,?2) ON CONFLICT(id) DO NOTHING",
            params![ticket.id, i64::try_from(ticket.expires)?],
        )?;
        ensure!(inserted == 1, "command already received");
        tx.commit()?;
        Ok((ticket, body))
    }
}
