//! Small HTTP boundary shared by the relay and trusted loopback UI.
use crate::{
    Ticket,
    identity::{Identity, digest, encode, field, now, random, read, valid},
    open_result,
    queue::Queue,
    seal,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde_json::Value;
use std::{
    io::Read,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server};
pub fn listen(
    addr: &str,
    handler: impl Fn(&mut Request) -> Result<(&'static str, Vec<u8>)> + Send + Sync + 'static,
) -> Result<()> {
    let server = Server::http(addr).map_err(|e| anyhow!("{e}"))?;
    run_server(server, handler)
}
fn run_server(
    server: Server,
    handler: impl Fn(&mut Request) -> Result<(&'static str, Vec<u8>)> + Send + Sync + 'static,
) -> Result<()> {
    let server = Arc::new(server);
    eprintln!("Listening on {}", server.server_addr());
    let handler = Arc::new(handler);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            let server = server.clone();
            let handler = handler.clone();
            scope.spawn(move || {
                for mut r in server.incoming_requests() {
                    let (code, mime, data) = match handler(&mut r) {
                        Ok((kind, data)) => (200, kind, data),
                        Err(_) => (400, "text/plain", b"request rejected".to_vec()),
                    };
                    let mut response = Response::from_data(data).with_status_code(code);
                    for (k, v) in [
                        ("Content-Type", mime),
                        ("Cache-Control", "no-store"),
                        ("X-Content-Type-Options", "nosniff"),
                        ("Referrer-Policy", "no-referrer"),
                        ("X-Frame-Options", "DENY"),
                        ("Content-Security-Policy","default-src 'self'; object-src 'none'; frame-ancestors 'none'; base-uri 'none'"),
                    ] {
                        response.add_header(Header::from_bytes(k, v).unwrap());
                    }
                    let _ = r.respond(response);
                }
            });
        }
    });
    Ok(())
}
pub fn auth(r: &Request, expected: &str) -> Result<()> {
    ensure!(r.method() == &Method::Post, "POST required");
    let token = r
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .context("credentials")?;
    ensure!(digest(token) == expected, "unauthorized");
    Ok(())
}
pub fn body(r: &mut Request) -> Result<Vec<u8>> {
    let n = r.body_length().context("length required")?;
    ensure!(n <= crate::MAX_BODY + 8192, "oversize");
    let mut data = vec![];
    r.as_reader().take(n as u64).read_to_end(&mut data)?;
    ensure!(data.len() == n, "truncated");
    Ok(data)
}
pub fn serve(root: &Path, addr: &str) -> Result<()> {
    run_relay(root, Server::http(addr).map_err(|e| anyhow!("{e}"))?)
}
fn run_relay(root: &Path, server: Server) -> Result<()> {
    let root = root.canonicalize()?;
    let queue = Mutex::new(Queue::load(&root.join("relay.sqlite"))?);
    run_server(server, move |r| {
        if r.url() == "/health" {
            return Ok(("text/plain", b"ok".to_vec()));
        }
        let url = r.url().to_owned();
        let (node, op) = url
            .strip_prefix("/v1/")
            .and_then(|p| p.split_once('/'))
            .context("route")?;
        ensure!(valid(node), "node");
        let role = match op {
            "submit" | "result" | "seen" => "client",
            "reply" | "poll" => "agent",
            _ => anyhow::bail!("route"),
        };
        let config = read(&root.join(format!("{node}.secret.json")))?;
        ensure!(config["node"] == node, "profile");
        auth(r, field(&config, role)?)?;
        let input = body(r)?;
        let output = queue.lock().map_err(|_| anyhow!("database"))?.exchange(
            node,
            op,
            &input,
            now()? as i64,
        )?;
        Ok(("application/octet-stream", output))
    })
}

pub struct Link {
    pub keys: Identity,
    base: String,
    http: ureq::Agent,
}
impl Link {
    pub fn new(url: &str, path: &Path, role: &str) -> Result<Self> {
        let url = url.trim_end_matches('/');
        let uri: ureq::http::Uri = url.parse()?;
        ensure!(
            uri.scheme_str() == Some("https")
                || (uri.scheme_str() == Some("http")
                    && matches!(uri.host(), Some("127.0.0.1" | "[::1]" | "localhost"))),
            "use HTTPS for remote connections"
        );
        let keys = Identity::load(path, role)?;
        let base = format!("{url}/v1/{}", keys.node);
        let http = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(6)))
            .build()
            .into();
        Ok(Self { keys, base, http })
    }
    pub fn post(&self, op: &str, body: &[u8]) -> Result<Vec<u8>> {
        let mut response = self
            .http
            .post(format!("{}/{op}", self.base))
            .header("Authorization", format!("Bearer {}", self.keys.token))
            .send(body)?;
        ensure!(response.status() == 200, "relay rejected request");
        Ok(response
            .body_mut()
            .with_config()
            .limit((crate::MAX_BODY + 8192) as u64)
            .read_to_vec()?)
    }
    pub fn call(&self, request: &Value) -> Result<Value> {
        let issued = now()?;
        let ticket = Ticket {
            id: random()?,
            issued,
            expires: issued + 60,
        };
        let id = encode(ticket.id);
        let packet = seal(
            &self.keys.sign,
            &self.keys.encrypt,
            ticket,
            &serde_json::to_vec(request)?,
        )?;
        self.post("submit", &packet)?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(45) {
            std::thread::sleep(Duration::from_millis(150));
            let wire = self.post("result", id.as_bytes())?;
            if !wire.is_empty() {
                let bytes =
                    open_result(&self.keys.verify, &self.keys.decrypt, ticket, now()?, &wire)?;
                return Ok(serde_json::from_slice(&bytes)?);
            }
        }
        anyhow::bail!("no verified reply; execution state unknown")
    }
}

/// Reserve the relay port before starting either local endpoint.
pub fn standalone(dir: &Path, port: u16) -> Result<()> {
    if !dir.join("agent/local.secret.json").exists() {
        crate::identity::provision(dir, "local")?;
    }
    let server = Server::http("127.0.0.1:0").map_err(|e| anyhow!("{e}"))?;
    let base = format!("http://{}", server.server_addr());
    let relay = dir.join("relay");
    let client = dir.join("client");
    let url = base.clone();
    let background = |name: &str, result: Result<()>| {
        if let Err(e) = result {
            eprintln!("{name}: {e}");
            std::process::exit(1);
        }
    };
    std::thread::spawn(move || background("relay", run_relay(&relay, server)));
    std::thread::spawn(move || background("ui", crate::ui::start(&url, &client, port)));
    crate::agent::run(&base, &dir.join("agent/local.secret.json"))
}
