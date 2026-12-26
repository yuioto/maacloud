use maacloud::{Ticket, inbox::Inbox, seal};
use ml_dsa::{Generate, Keypair, MlDsa65, SigningKey};
use ml_kem::{MlKem768, kem::Kem};

#[test]
fn only_valid_commands_claim_ids_across_restarts() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("agent.sqlite");
    let signer = SigningKey::<MlDsa65>::generate();
    let trusted = signer.verifying_key();
    let (dk, ek) = MlKem768::generate_keypair();
    let ticket = Ticket {
        id: [7; 16],
        issued: 100,
        expires: 120,
    };
    let wire = seal(&signer, &ek, ticket, b"mock.start")?;
    let mut agent = Inbox::load(&path)?;
    let mut altered = wire.clone();
    altered[0] ^= 1;
    assert!(agent.accept(&trusted, &dk, 105, &altered).is_err());
    assert_eq!(agent.accept(&trusted, &dk, 105, &wire)?.1, b"mock.start");
    drop(agent);
    let mut restarted = Inbox::load(&path)?;
    assert!(restarted.accept(&trusted, &dk, 106, &wire).is_err());
    let resealed = seal(&signer, &ek, ticket, b"mock.start")?;
    assert!(restarted.accept(&trusted, &dk, 106, &resealed).is_err());
    Ok(())
}
