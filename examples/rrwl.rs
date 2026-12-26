//! Smoke test with ephemeral credentials. One local process plays both roles.
use anyhow::{Context, Result, ensure};
use maacloud::{Ticket, inbox::Inbox, open_result, seal, seal_result};
use ml_dsa::{Generate, Keypair, MlDsa65, SigningKey};
use ml_kem::{MlKem768, kem::Kem};
use std::{
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}

fn main() -> Result<()> {
    let rrwl = std::env::args_os()
        .nth(1)
        .context("expected path to local rrwl executable")?;
    let client = SigningKey::<MlDsa65>::generate();
    let agent = SigningKey::<MlDsa65>::generate();
    let (agent_secret, agent_public) = MlKem768::generate_keypair();
    let (client_secret, client_public) = MlKem768::generate_keypair();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("agent.sqlite");
    let issued = now()?;
    // One command per disposable database.
    let ticket = Ticket {
        id: [1; 16],
        issued,
        expires: issued + 60,
    };
    let packet = seal(&client, &agent_public, ticket, b"output.info")?;

    let mut inbox = Inbox::load(&path)?;
    let trusted = client.verifying_key();
    let (received, action) = inbox.accept(&trusted, &agent_secret, now()?, &packet)?;
    ensure!(action == b"output.info", "action not allowed");
    let result = Command::new(rrwl).args(["read", "/output/info"]).output()?;
    ensure!(
        result.status.success(),
        "rrwl failed: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let reply = seal_result(&agent, &client_public, received, &result.stdout)?;
    drop(inbox);
    ensure!(
        Inbox::load(&path)?
            .accept(&trusted, &agent_secret, now()?, &packet)
            .is_err(),
        "replayed command"
    );

    let info = open_result(
        &agent.verifying_key(),
        &client_secret,
        ticket,
        now()?,
        &reply,
    )?;
    println!("{}", String::from_utf8(info)?);
    Ok(())
}
