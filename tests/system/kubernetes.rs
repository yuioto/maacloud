//! The local API stand-in starts a real worker from the submitted Pod arguments.
use super::service::{Node, Process, exe, until};
use anyhow::{Context, Result};
use maacloud::{http::Link, identity::grant};
use serde_json::{Value, json};
use std::{fs, process::Command, thread, time::Duration};
use tiny_http::{Method, Response, Server};

#[test]
#[ignore = "uses an isolated loopback Kubernetes API fixture and worker"]
fn reconcile_persistent_cloud_seat_from_zero() -> Result<()> {
    let tmp = crate::dir::private()?;
    let root = tmp.path();
    let node = Node::new(root, "test")?;
    grant(root, "test", "fleet")?;
    let server = Server::http("127.0.0.1:0").map_err(|e| anyhow::anyhow!("{e}"))?;
    let config = root.join("cluster.json");
    fs::write(&config,json!({"elastic":["test"],"idle_seconds":2,"poll_seconds":1,"kubernetes":{
        "api":format!("http://{}",server.server_addr()),"namespace":"maacloud","image":"fixture:v1",
        "resources":{"requests":{"cpu":"125m"}},"node_selector":{"pool":"workers"}
    }}).to_string())?;
    let profile = root.join("agent/test.secret.json");
    let agent = Link::new(&node.url(), &profile, "agent")?;
    let owner = Link::new(&node.url(), &root.join("client/test.secret.json"), "client")?;
    let request =
        thread::spawn(move || owner.call(&json!({"action":"start","engine":"mock","seconds":0.5})));
    until(5, || Ok((agent.post("demand", &[])? == b"1").then_some(())))?;
    let mut manager = Process::start(
        Command::new(exe())
            .arg("fleet")
            .arg(node.url())
            .arg(root.join("fleet"))
            .arg(&config),
    )?;
    let next = |method: Method| -> Result<_> {
        let r = server
            .recv_timeout(Duration::from_secs(8))?
            .context("missing Kubernetes request")?;
        let path = "/api/v1/namespaces/maacloud/pods";
        assert_eq!(r.method(), &method);
        assert_eq!(
            r.url(),
            if method == Method::Post {
                path.to_owned()
            } else {
                format!("{path}/maacloud-test")
            }
        );
        assert!(!r.headers().iter().any(|h| h.field.equiv("Authorization")));
        Ok(r)
    };
    let get = |code: u16, data: &Value| -> Result<()> {
        next(Method::Get)?
            .respond(Response::from_string(data.to_string()).with_status_code(code))?;
        Ok(())
    };
    // Neither an unrelated completed pod nor a failed status read is authority to delete or replace.
    get(200, &json!({"status":{"phase":"Succeeded"}}))?;
    get(503, &json!({}))?;
    get(404, &json!({}))?;
    let mut create = next(Method::Post)?;
    let mut pod: Value = serde_json::from_reader(create.as_reader())?;
    let spec = &pod["spec"];
    assert_eq!(spec["restartPolicy"], "Never");
    assert_eq!(spec["automountServiceAccountToken"], false);
    assert_eq!(spec["nodeSelector"]["pool"], "workers");
    assert_eq!(
        spec["volumes"][0]["persistentVolumeClaim"]["claimName"],
        "maacloud-test"
    );
    let container = &spec["containers"][0];
    assert_eq!(container["resources"]["requests"]["cpu"], "125m");
    assert_eq!(container["image"], "fixture:v1");
    let mut args: Vec<String> = serde_json::from_value(container["args"].clone())?;
    assert_eq!(
        args,
        [
            "agent",
            &node.url(),
            "/state/test.secret.json",
            "--idle-seconds",
            "2"
        ]
    );
    assert!(!pod.to_string().contains(&agent.keys.token));
    args[2] = profile.to_string_lossy().into_owned();
    let mut worker = Process::start(Command::new(exe()).args(args))?;
    create.respond(Response::empty(201))?;
    pod["metadata"]["uid"] = "first".into();
    pod["metadata"]["resourceVersion"] = "27".into();
    pod["status"] = json!({"phase":"Running"});
    get(200, &pod)?;
    let run = request.join().unwrap()?;
    assert_eq!(run["ok"], true);
    assert!(worker.wait(7)?.success());
    assert_eq!(agent.post("demand", &[])?, b"0");
    pod["status"]["phase"] = "Succeeded".into();
    get(200, &pod)?;
    let mut remove = next(Method::Delete)?;
    let options: Value = serde_json::from_reader(remove.as_reader())?;
    assert_eq!(
        options["preconditions"],
        json!({"uid":"first","resourceVersion":"27"})
    );
    remove.respond(Response::empty(409))?;
    // The name was reused between GET and DELETE. Leave the replacement alone.
    pod["metadata"]["uid"] = "replacement".into();
    pod["status"]["phase"] = "Running".into();
    get(200, &pod)?;
    get(200, &pod)?;
    pod["status"]["phase"] = "Succeeded".into();
    get(200, &pod)?;
    let mut remove = next(Method::Delete)?;
    let options: Value = serde_json::from_reader(remove.as_reader())?;
    assert_eq!(options["preconditions"]["uid"], "replacement");
    remove.respond(Response::empty(200))?;
    get(404, &json!({}))?;
    get(404, &json!({}))?;
    manager.stop()?;
    let db = rusqlite::Connection::open(node.local.join("jobs.sqlite"))?;
    let state: String = db.query_one(
        "SELECT state FROM runs WHERE id=?",
        [run["data"]["id"].as_str().unwrap()],
        |r| r.get(0),
    )?;
    assert_eq!(state, "succeeded");
    Ok(())
}
