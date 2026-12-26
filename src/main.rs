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
maacloud grant ROOT NODE assistant|responder|fleet
maacloud mcp URL ASSISTANT_PROFILE
maacloud respond URL RESPONDER_PROFILE [MODEL.json] [--once]
maacloud serve RELAY_DIR [BIND]
maacloud ui URL CLIENT_DIR [PORT]
maacloud agent URL AGENT_PROFILE [--idle-seconds N]
maacloud fleet URL PROFILE_DIR FLEET.json
maacloud call URL CLIENT_PROFILE JSON
maacloud seen URL CLIENT_PROFILE";
const LAUNCH_HELP: &str = r#"maacloud launch GAME_PROFILE.json

Run a locally installed program in the foreground. Use only trusted launch profiles.
program must be an absolute path. args, cwd and env are optional. Shell expressions are not expanded.
{"program":"/opt/games/demo","args":["--windowed"],"cwd":"/opt/games"}

For on-demand launch, run maacloud setup ROOT NODE --game GAME_PROFILE.json."#;

fn launch(profile: &Path) -> Result<i32> {
    use game_launcher::{Profile, Session};
    use std::os::unix::process::ExitStatusExt;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    let stop = Arc::new(AtomicUsize::new(0));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register_usize(signal, stop.clone(), signal as usize)?;
    }
    let mut session = Session::default();
    session.start(&mut Profile::read(profile)?.command()?)?;
    loop {
        if let Some(status) = session.try_wait()? {
            return Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)));
        }
        let signal = stop.load(Ordering::Acquire);
        if signal != 0 {
            session.stop()?;
            return Ok(128 + signal as i32);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let a = args.iter().map(String::as_str).collect::<Vec<_>>();
    match a.as_slice() {
        ["__worker", parent] => maacloud::native::worker(parent.parse()?)?,
        ["launch"] | ["launch", "--help" | "-h"] => println!("{LAUNCH_HELP}"),
        ["launch", profile] => std::process::exit(launch(Path::new(profile))?),
        [] | ["help" | "--help" | "-h"] => println!("{HELP}\n{}", setup::USAGE),
        ["setup"] | ["setup", "--help" | "-h"] => println!("{}", setup::USAGE),
        ["setup", root, node, options @ ..] => setup::run(Path::new(root), node, options)?,
        ["standalone"] => maacloud::http::standalone(Path::new("state"), 8787)?,
        ["standalone", root] => maacloud::http::standalone(Path::new(root), 8787)?,
        ["standalone", root, port] => maacloud::http::standalone(Path::new(root), port.parse()?)?,
        ["provision", root, name] => provision(Path::new(root), name)?,
        ["grant", root, node, role] => maacloud::identity::grant(Path::new(root), node, role)?,
        ["serve", root] => serve(Path::new(root), "127.0.0.1:8080")?,
        ["serve", root, bind] => serve(Path::new(root), bind)?,
        ["ui", url, root] => maacloud::ui::start(url, Path::new(root), 8787)?,
        ["ui", url, root, port] => maacloud::ui::start(url, Path::new(root), port.parse()?)?,
        ["agent", url, path] => agent::run(url, Path::new(path))?,
        ["fleet", url, dir, config] => {
            maacloud::fleet::run(url, Path::new(dir), Path::new(config))?
        }
        ["agent", url, path, "--idle-seconds", seconds] => {
            agent::managed(url, Path::new(path), Some(seconds.parse()?), None)?
        }
        ["__managed", url, path, seconds, parent] => {
            let idle = seconds.parse::<u64>()?;
            agent::managed(
                url,
                Path::new(path),
                (idle > 0).then_some(idle),
                Some(parent.parse()?),
            )?
        }
        ["mcp", url, path] => maacloud::mcp::run(url, Path::new(path))?,
        ["respond", url, path, rest @ ..] => {
            let once = rest.last() == Some(&"--once");
            let config = match rest.strip_suffix(&["--once"]).unwrap_or(rest) {
                [] => None,
                [file] => Some(Path::new(file)),
                _ => bail!("{HELP}"),
            };
            maacloud::responder::run(url, Path::new(path), config, once)?
        }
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
