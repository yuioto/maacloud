//! Signing stays on the user's loopback interface, independent of the relay host.
use crate::{
    http::{Link, auth, body, run_server},
    identity::{digest, encode, now, random, valid},
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::Path;
use tiny_http::Method;

pub fn start(url: &str, dir: &Path, port: u16) -> Result<()> {
    let addr = format!("127.0.0.1:{port}");
    let root = dir.canonicalize()?;
    let url = url.to_string();
    let token = encode(random::<32>()?);
    ensure!(port != 0, "specify a port");
    let expected = digest(&token);
    let origin = format!("http://{addr}");
    let server = tiny_http::Server::http(&addr).map_err(|e| anyhow::anyhow!("{e}"))?;
    eprintln!("Open {origin}/#{token}");
    run_server(server, move |r| {
        ensure!(
            r.headers()
                .iter()
                .any(|h| h.field.equiv("Host") && h.value.as_str() == addr),
            "host"
        );
        if r.method() == &Method::Get {
            return match r.url() {
                "/" => Ok((
                    "text/html; charset=utf-8",
                    include_bytes!("../web/index.html").to_vec(),
                )),
                "/app.js" => Ok(("text/javascript", include_bytes!("../web/app.js").to_vec())),
                "/style.css" => Ok(("text/css", include_bytes!("../web/style.css").to_vec())),
                _ => anyhow::bail!("route"),
            };
        }
        auth(r, &expected)?;
        ensure!(
            r.headers()
                .iter()
                .any(|h| h.field.equiv("Origin") && h.value.as_str() == origin),
            "origin"
        );
        let path = r.url().to_owned();
        let response = if path == "/ice" {
            match std::env::var("MAACLOUD_STUN") {
                Ok(s) if s.starts_with("stun:") => json!([{"urls":s}]),
                _ => json!([]),
            }
        } else if path == "/nodes" {
            let mut nodes = vec![];
            for file in root.read_dir()? {
                let name = file?.file_name();
                let Some(node) = name.to_str().and_then(|s| s.strip_suffix(".secret.json")) else {
                    continue;
                };
                if valid(node) {
                    nodes.push(node.to_owned());
                }
            }
            nodes.sort();
            json!(nodes)
        } else {
            let node = path.strip_prefix("/node/").unwrap_or_default();
            ensure!(valid(node), "invalid node");
            let link = Link::new(&url, &root.join(format!("{node}.secret.json")), "client")?;
            let req: Value = serde_json::from_slice(&body(r)?)?;
            if req["action"] == "seen" {
                let seen = String::from_utf8(link.post("seen", b"state")?)?;
                let sleeping = seen == "sleeping";
                let online = !sleeping && now()?.abs_diff(seen.parse::<u64>()?) < 15;
                json!({"ok":true,"data":{"online":online,"sleeping":sleeping}})
            } else {
                link.call(&req)?
            }
        };
        Ok(("application/json", serde_json::to_vec(&response)?))
    })
}
