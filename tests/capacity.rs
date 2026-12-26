use anyhow::Result;
use maacloud::{
    Ticket,
    identity::{Identity, digest, encode, field, grant, provision, read},
    queue::{LocalRelay, Queue, RelayBackend},
    seal, seal_result,
};
use tempfile::tempdir;

#[test]
fn capacity_observation_is_scoped_and_cannot_lease_or_forge_presence() -> Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    provision(root, "A")?;
    grant(root, "A", "fleet")?;
    let routing = read(&root.join("fleet/A.secret.json"))?;
    assert!(routing.get("secret").is_none() && routing.get("peer").is_none());
    assert!(Identity::load(&root.join("fleet/A.secret.json"), "client").is_err());
    let relay = LocalRelay::load(&root.join("relay"))?;
    let digest = digest(field(&routing, "token")?);
    assert_eq!(relay.token_digest("A", "fleet")?, digest);
    assert_ne!(relay.token_digest("A", "agent")?, digest);
    let client = Identity::load(&root.join("client/A.secret.json"), "client")?;
    let agent = Identity::load(&root.join("agent/A.secret.json"), "agent")?;
    let t = Ticket {
        id: [5; 16],
        issued: 100,
        expires: 160,
    };
    let packet = seal(&client.sign, &client.encrypt, t, b"start")?;
    let reply = seal_result(&agent.sign, &agent.encrypt, t, b"started")?;
    let path = root.join("queue.db");
    let mut q = Queue::load(&path)?;
    assert_eq!(q.exchange("A", "demand", &[], 100)?, b"0");
    q.exchange("A", "poll", b"1", 100)?;
    assert_eq!(q.exchange("A", "attention", &[], 100)?, b"1");
    assert_eq!(q.exchange("B", "attention", &[], 100)?, b"0");
    q.exchange("A", "submit", &packet, 101)?;
    for _ in 0..2 {
        assert_eq!(q.exchange("A", "demand", &[], 102)?, b"1");
    }
    assert_eq!(q.exchange("B", "demand", &[], 102)?, b"0");
    assert_eq!(q.exchange("A", "seen", &[], 102)?, b"100");
    let wake = 200i64.to_be_bytes();
    assert_eq!(q.exchange("A", "sleep", &wake, 103)?, b"0");
    assert_eq!(q.exchange("A", "poll", &[], 103)?, packet);
    assert_eq!(q.exchange("A", "attention", &[], 103)?, b"0");
    assert_eq!(q.exchange("A", "demand", &[], 104)?, b"0");
    assert_eq!(q.exchange("A", "demand", &[], 113)?, b"1");
    q.exchange("A", "reply", &reply, 114)?;
    assert!(q.exchange("A", "sleep", &5i64.to_be_bytes(), 115).is_err());
    assert_eq!(q.exchange("A", "sleep", &wake, 115)?, b"1");
    assert_eq!(q.exchange("A", "seen", &[], 115)?, b"0");
    assert_eq!(
        q.exchange("A", "result", encode(t.id).as_bytes(), 116)?,
        reply
    );
    drop(q);
    let mut q = Queue::load(&path)?;
    assert_eq!(q.exchange("A", "demand", &[], 199)?, b"0");
    assert_eq!(q.exchange("A", "demand", &[], 200)?, b"1");
    q.exchange("A", "poll", &[], 201)?;
    assert_eq!(q.exchange("A", "demand", &[], 201)?, b"0");
    Ok(())
}
