use super::service::{Node, Process, exe};
use anyhow::Result;
use maacloud::identity::grant;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{ChildStdin, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

pub(super) fn connect(
    node: &Node,
    profile: &Path,
) -> Result<(Process, ChildStdin, impl Fn() -> Result<Value> + use<>)> {
    let mut process = Process::start(
        Command::new(exe())
            .arg("mcp")
            .arg(node.url())
            .arg(profile)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped()),
    )?;
    let input = process.0.stdin.take().unwrap();
    let output = process.0.stdout.take().unwrap();
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let response = move || -> Result<Value> {
        let line = recv.recv_timeout(Duration::from_secs(10))?;
        assert!(!line.contains("TOP_SECRET"));
        Ok(serde_json::from_str(&line)?)
    };
    Ok((process, input, response))
}

fn msg(id: i32, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}

pub(super) fn call(id: i32, name: &str, args: Value) -> Value {
    msg(id, "tools/call", json!({"name":name,"arguments":args}))
}

pub(super) fn initialize(
    input: &mut ChildStdin,
    response: &impl Fn() -> Result<Value>,
) -> Result<()> {
    writeln!(
        input,
        "{}",
        msg(
            1,
            "initialize",
            json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}})
        )
    )?;
    assert_eq!(response()?["result"]["protocolVersion"], "2025-11-25");
    writeln!(
        input,
        "{}",
        json!({"jsonrpc":"2.0","method":"notifications/initialized"})
    )?;
    Ok(())
}

#[test]
#[ignore = "uses a loopback relay and a stdio client"]
fn stdio_tools_use_the_delegated_path() -> Result<()> {
    let temp = crate::dir::private()?;
    let root = temp.path();
    let node = Node::new(root, "seat")?;
    grant(root, "seat", "assistant")?;
    fs::write(
        node.local.join("local.json"),
        json!({
            "assistant":{"allow_stop":true,"jobs":{"check":{
                "action":"start","engine":"mock","seconds":100,"private":"TOP_SECRET"
            }}}
        })
        .to_string(),
    )?;
    let _agent = node.start()?;
    let mut process = Process::start(
        Command::new(exe())
            .arg("mcp")
            .arg(node.url())
            .arg(root.join("assistant/seat.secret.json"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped()),
    )?;
    let mut input = process.0.stdin.take().unwrap();
    let output = process.0.stdout.take().unwrap();
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let response = || -> Result<Value> {
        let line = recv.recv_timeout(Duration::from_secs(10))?;
        assert!(!line.contains("TOP_SECRET"));
        Ok(serde_json::from_str(&line)?)
    };
    let msg = |id: i32, method: &str, params: Value| json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
    let call = |id: i32, name: &str, args: Value| {
        msg(id, "tools/call", json!({"name":name,"arguments":args}))
    };
    let start = call(5, "run_job", json!({"name":"check","request_id":"first"}));
    writeln!(input, "broken")?;
    assert_eq!(response()?["error"]["code"], -32700);
    writeln!(input, "{start}")?;
    assert_eq!(response()?["error"]["code"], -32002);
    initialize(&mut input, &response)?;
    let mut notification = start.clone();
    notification.as_object_mut().unwrap().remove("id");
    writeln!(input, "{notification}")?;
    writeln!(input, "{}", msg(2, "tools/list", json!({})))?;
    let tools = response()?;
    assert_eq!(tools["id"], 2);
    assert_eq!(tools["result"]["tools"].as_array().unwrap().len(), 7);
    writeln!(input, "{}", call(3, "node_overview", json!({})))?;
    let status = response()?["result"]["structuredContent"].take();
    assert_eq!(status["jobs"], json!(["check"]));
    assert_eq!(status["runs"], json!([]));
    writeln!(
        input,
        "{}",
        call(
            4,
            "run_job",
            json!({"name":"check","request_id":"first","engine":"maa"})
        )
    )?;
    assert_eq!(response()?["result"]["isError"], true);
    writeln!(input, "{start}")?;
    let run = response()?["result"]["structuredContent"].take();
    assert_eq!(run["state"], "running");
    writeln!(input, "{start}")?;
    assert_eq!(
        response()?["result"]["structuredContent"]["duplicate"],
        true
    );
    writeln!(input, "{}", call(6, "stop_job", json!({"id":run["id"]})))?;
    assert_eq!(response()?["result"]["isError"], false);
    writeln!(input, "{}", call(7, "log", json!({})))?;
    assert_eq!(response()?["error"]["code"], -32602);
    drop(input);
    assert!(process.wait(4)?.success());
    let runs = node.status()?["runs"].take();
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert_eq!(runs[0]["state"], "cancelled");
    Ok(())
}
