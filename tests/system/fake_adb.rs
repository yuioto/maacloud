//! Standalone fake ADB for a single synthetic serial. Never forwards a command.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    process,
};

fn main() -> io::Result<()> {
    let dir = env::current_exe()?.with_file_name("");
    let cmd = env::args().skip(1).collect::<Vec<_>>().join(" ");
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("commands"))?
        .write_all(format!("{cmd}\n").as_bytes())?;
    if cmd == "devices" {
        println!("List of devices attached\nfixture\tdevice\n");
        return Ok(());
    }
    let Some(cmd) = cmd.strip_prefix("-s fixture ") else {
        process::exit(1)
    };
    if cmd.contains("get-state") {
        println!("device");
    } else if cmd == "shell getprop sys.boot_completed" {
        if dir.join("booting").exists() {
            // The process checking readiness is the native worker under test.
            let status = fs::read_to_string("/proc/self/status")?;
            let parent = status
                .lines()
                .find_map(|s| s.strip_prefix("PPid:"))
                .and_then(|s| s.trim().parse::<u32>().ok())
                .ok_or(io::ErrorKind::InvalidData)?;
            File::create(dir.join(format!("{parent}.pid")))?;
            println!("0");
        } else {
            println!("1");
        }
    } else if cmd.contains("shell cat") {
        let (mut stdin, mut stdout) = (io::stdin().lock(), io::stdout().lock());
        let mut data = [0; 1024];
        loop {
            let size = stdin.read(&mut data)?;
            if size == 0 {
                break;
            }
            stdout.write_all(&data[..size])?;
            stdout.flush()?;
        }
    } else if cmd.contains("android_id") {
        println!("12345678abcdef01");
    } else if cmd.contains("ro.build.version.release") {
        println!("14");
    } else if cmd.contains("wm size") {
        println!(
            "{}",
            if cmd.contains("grep") {
                "1280\n720"
            } else {
                "Physical size: 1280x720"
            }
        );
    } else if cmd.contains("screencap") && (cmd.contains("gzip") || cmd.contains("-p")) {
        let file = if cmd.contains("-p") {
            "frame.png"
        } else {
            "frame.gz"
        };
        io::copy(&mut File::open(dir.join(file))?, &mut io::stdout().lock())?;
    } else if cmd.starts_with("shell input tap ") && dir.join("after.png").is_file() {
        fs::rename(dir.join("after.png"),dir.join("frame.png"))?;
    } else if !cmd.contains("shell input ") {
        process::exit(1)
    }
    Ok(())
}
