mod setup;
use anyhow::{Result, bail};
use maacloud::{
    agent,
    http::{Link, serve},
    identity::provision,
};
use std::path::Path;
const HELP: &str = "maacloud standalone [ROOT [UI_PORT]]
maacloud launch GAME_PROFILE.json
maacloud provision ROOT NODE
maacloud serve RELAY_DIR [BIND]
maacloud ui URL CLIENT_DIR [PORT]
maacloud agent URL AGENT_PROFILE
maacloud call URL CLIENT_PROFILE JSON
maacloud seen URL CLIENT_PROFILE";

fn launch(profile: &Path) -> Result<i32> {
    use game_launcher::{Profile, Session};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, stop.clone())?;
    }
    let mut session = Session::default();
    session.start(&mut Profile::read(profile)?.command()?)?;
    loop {
        if let Some(status) = session.try_wait()? {
            return Ok(status.code().unwrap_or(1));
        }
        if stop.load(Ordering::Acquire) {
            session.stop()?;
            return Ok(130);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let a = args.iter().map(String::as_str).collect::<Vec<_>>();
    match a.as_slice() {
        ["__worker", parent] => maacloud::native::worker(parent.parse()?)?,
        ["launch", profile] => std::process::exit(launch(Path::new(profile))?),
        [] | ["help" | "--help" | "-h"] => println!("{HELP}\n{}", setup::USAGE),
        ["setup"] | ["setup", "--help" | "-h"] => println!("{}", setup::USAGE),
        ["setup", root, node, options @ ..] => setup::run(Path::new(root), node, options)?,
        ["standalone"] => maacloud::http::standalone(Path::new("state"), 8787)?,
        ["standalone", root] => maacloud::http::standalone(Path::new(root), 8787)?,
        ["standalone", root, port] => maacloud::http::standalone(Path::new(root), port.parse()?)?,
        ["provision", root, name] => provision(Path::new(root), name)?,
        ["serve", root] => serve(Path::new(root), "127.0.0.1:8080")?,
        ["serve", root, bind] => serve(Path::new(root), bind)?,
        ["ui", url, root] => maacloud::ui::start(url, Path::new(root), 8787)?,
        ["ui", url, root, port] => maacloud::ui::start(url, Path::new(root), port.parse()?)?,
        ["agent", url, path] => agent::run(url, Path::new(path))?,
        ["call", url, path, raw] => {
            let req = if *raw == "-" {
                serde_json::from_reader(std::io::stdin())?
            } else {
                serde_json::from_str(raw)?
            };
            let result = Link::new(url, Path::new(path), "client")?.call(&req)?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result["ok"] != true {
                bail!("command rejected")
            }
        }
        ["seen", url, path] => println!(
            "{}",
            String::from_utf8(Link::new(url, Path::new(path), "client")?.post("seen", &[])?)?
        ),
        _ => bail!("{HELP}"),
    }
    Ok(())
}
