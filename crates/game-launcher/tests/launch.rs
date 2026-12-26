#![cfg(unix)]

use game_launcher::{Profile, Session, Start};
use std::{
    fs, io,
    path::Path,
    time::{Duration, Instant},
};

#[test]
fn keep_literal_arguments_and_child_environment() -> io::Result<()> {
    let here = std::env::current_dir()?;
    let dir = tempfile::tempdir()?;
    let mut profile = Profile::new("/usr/bin/printf");
    profile.cwd = Some(dir.path().to_owned());
    profile.args = vec!["%s".into(), "a b;$HOME $(touch unexpected)".into()];
    profile
        .env
        .insert("LAUNCHER_CHILD_MARKER".into(), "local".into());
    let path = dir.path().join("config.json");
    fs::write(&path, serde_json::to_vec(&profile)?)?;
    let output = Profile::read(&path)?.command()?.output()?;
    assert!(output.status.success());
    assert_eq!(output.stdout, profile.args[1].as_bytes());
    assert!(!dir.path().join("unexpected").exists());
    assert_eq!(std::env::current_dir()?, here);
    profile.program = "/usr/bin/printenv".into();
    profile.args = vec!["LAUNCHER_CHILD_MARKER".into()];
    assert_eq!(profile.command()?.output()?.stdout, b"local\n");
    Ok(())
}

#[test]
fn deny_uncertain_probes_and_only_stop_owned_children() -> io::Result<()> {
    let mut profile = Profile::new("/usr/bin/sleep");
    profile.args.push("30".into());
    let mut external = profile.command()?.spawn()?;
    let mut owner = Session::default();
    let rejected = owner.ensure(&profile, || Err(io::Error::other("ambiguous match")));
    assert!(rejected.is_err());
    assert_eq!(
        owner.ensure(&profile, || Ok::<_, io::Error>(true))?,
        Start::Attached
    );
    assert!(owner.id().is_none());
    owner.stop()?;
    assert!(external.try_wait()?.is_none());
    external.kill()?;
    external.wait()?;
    assert_eq!(
        owner.ensure(&profile, || Ok::<_, io::Error>(false))?,
        Start::Spawned
    );
    let id = owner.id();
    assert_eq!(
        owner.ensure(&profile, || -> io::Result<bool> { panic!("already owned") })?,
        Start::Running
    );
    assert_eq!(owner.id(), id);
    assert!(owner.start(&mut profile.command()?).is_err());
    owner.stop()?;
    assert!(owner.id().is_none());
    owner.stop()
}

#[test]
fn failed_launch_leaves_no_child_and_exit_is_observable_once() -> io::Result<()> {
    let mut owner = Session::default();
    assert!(
        owner
            .start(&mut std::process::Command::new("/not/an/executable"))
            .is_err()
    );
    assert!(owner.id().is_none());
    owner.start(&mut Profile::new("/usr/bin/false").command()?)?;
    let start = Instant::now();
    loop {
        if let Some(status) = owner.try_wait()? {
            assert!(!status.success());
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(owner.try_wait()?.is_none());
    Ok(())
}

#[test]
fn reject_invalid_paths_and_extra_fields_without_running_programs() -> io::Result<()> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("profile");
    for data in [
        r#"{"program":"relative"}"#,
        r#"{"program":"/usr/bin/true","cwd":"."}"#,
        r#"{"program":"/usr/bin/true","shell":"unexpected"}"#,
        r#"{"program":"/usr/bin/true","env":{"X=Y":"z"}}"#,
        r#"{"program":"/usr/bin/true","args":["\u0000"]}"#,
    ] {
        fs::write(&path, data)?;
        assert!(Profile::read(&path).is_err());
    }
    assert!(Profile::new(Path::new("/")).validate().is_err());
    fs::write(&path, vec![b' '; 65537])?;
    assert!(Profile::read(&path).is_err());
    Ok(())
}
