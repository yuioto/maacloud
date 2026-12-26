//! Exercise routing and authorization independently with temporary keys.
use super::service::Node;
use anyhow::Result;
use maacloud::{
    Ticket,
    http::Link,
    identity::{encode, grant, now, random},
    seal,
};
use serde_json::json;
use std::{fs, thread, time::Duration};

#[test]
#[ignore = "uses a loopback relay"]
fn transport_role_cannot_elevate_a_delegate() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    let link = |role: &str| Link::new(&node.url(), &root.join(role).join("test.secret.json"), role);
    for role in ["assistant", "responder"] {
        grant(root, "test", role)?;
        assert!(grant(root, "test", role).is_err());
    }
    let owner = link("client")?;
    let ai = link("assistant")?;
    let responder = link("responder")?;
    let mut agent = node.start()?;
    assert!(ai.post("poll", &[]).is_err());
    assert!(ai.post("seen", &[]).is_err());
    assert!(ai.post("reply", &[]).is_err());
    assert_eq!(responder.call(&json!({"action":"overview"}))?["ok"], false);
    let secret = "PRIVATE-TEMPLATE";
    node.call(
        json!({"action":"template_save","name":secret,"job":{"action":"start","engine":"mock"}}),
    )?;
    assert!(node.status()?.to_string().contains(secret));
    let status = ai.call(&json!({"action":"overview"}))?;
    assert_eq!(status["ok"], true);
    assert!(!status.to_string().contains(secret));
    for action in [
        "status",
        "template_get",
        "log",
        "start",
        "offer",
        "schedule",
        "stop",
    ] {
        let result =
            ai.call(&json!({"role":"client","action":action,"engine":"mock","name":secret}))?;
        assert_eq!(
            result,
            json!({"ok":false,"error":"Delegate request rejected"})
        );
    }
    // Even a relay that delivers a delegate packet via the owner queue
    // cannot make the node execute it as an owner command.
    let packet = || -> Result<_> {
        let issued = now()?;
        let ticket = Ticket {
            id: random()?,
            issued,
            expires: issued + 60,
        };
        let bytes = seal(
            &ai.keys.sign,
            &ai.keys.encrypt,
            ticket,
            br#"{"action":"start","engine":"mock"}"#,
        )?;
        owner.post("submit", &bytes)?;
        Ok(ticket)
    };
    let ticket = packet()?;
    assert_eq!(node.status()?["runs"], json!([]));
    let reply = owner.post("result", encode(ticket.id).as_bytes())?;
    let open =
        |l: &Link| maacloud::open_result(&l.keys.verify, &l.keys.decrypt, ticket, now()?, &reply);
    assert!(open(&owner).is_err());
    assert!(open(&responder).is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&open(&ai)?)?["ok"],
        false
    );

    agent.stop()?;
    fs::remove_file(root.join("agent/test.assistant.peer.json"))?;
    let _agent = node.start()?;
    let revoked = packet()?;
    thread::sleep(Duration::from_millis(500));
    assert_eq!(node.status()?["runs"], json!([]));
    assert!(ai.post("result", encode(revoked.id).as_bytes())?.is_empty());
    Ok(())
}
