//! PlayTools v3. See MaaCore's Controller/PlayToolsController.cpp.
use super::viewport::{HEIGHT, WIDTH};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    os::unix::fs::{FileTypeExt, MetadataExt},
    thread::sleep,
    time::{Duration, Instant},
};

/// Authenticate the *client* socket of this established loopback pair, not
/// merely the accepted endpoint (always ours). Never borrow racing raw FDs.
pub(super) fn own_peer(conn: &TcpStream) -> Result<bool> {
    let source = conn.peer_addr()?;
    let target = conn.local_addr()?;
    if !source.ip().is_loopback() || source.ip() != target.ip() {
        return Ok(false);
    }
    let address = |port| format!("{:08X}:{:04X}", u32::from_ne_bytes([127, 0, 0, 1]), port);
    let (src, dst) = (address(source.port()), address(target.port()));
    for line in BufReader::new(fs::File::open("/proc/self/net/tcp")?).lines() {
        let line = line?;
        let mut fields = line.split_ascii_whitespace().skip(1);
        if fields.next() != Some(&src) || fields.next() != Some(&dst) || fields.next() != Some("01")
        {
            continue;
        }
        let inode: u64 = fields.nth(5).context("missing TCP inode")?.parse()?;
        return Ok(fs::read_dir("/proc/self/fd")?.flatten().any(|file| {
            fs::metadata(file.path()).is_ok_and(|m| m.file_type().is_socket() && m.ino() == inode)
        }));
    }
    Ok(false)
}

pub(super) trait Window {
    fn frame(&mut self) -> Result<RgbaImage>;
    fn motion(&mut self, x: u32, y: u32) -> Result<()>;
    fn button(&mut self, down: bool) -> Result<()>;
}

#[derive(Default)]
struct Touch {
    // Game clients may poll once per frame. Deliver a stable down and up
    // even when both messages arrive in one read. Do not slow a drag.
    release_after: Option<Instant>,
    move_after: Option<Instant>,
}

impl Touch {
    fn apply(&mut self, view: &mut impl Window, phase: u8, x: u32, y: u32) -> Result<()> {
        ensure!(
            matches!(
                (self.release_after.is_some(), phase),
                (false, 0) | (true, 1 | 3)
            ),
            "invalid touch sequence"
        );
        ensure!(x < WIDTH && y < HEIGHT, "touch outside window");
        if phase == 0
            && let Some(end) = self.move_after.take()
        {
            sleep(end.saturating_duration_since(Instant::now()));
        }
        view.motion(x, y)?;
        if phase == 0 {
            sleep(Duration::from_millis(45));
            view.button(true)?;
            self.release_after = Some(Instant::now() + Duration::from_millis(75));
        } else if phase == 3 {
            let end = self.release_after.take().context("not pressed")?;
            sleep(end.saturating_duration_since(Instant::now()));
            view.button(false)?;
            self.move_after = Some(Instant::now() + Duration::from_millis(70));
        }
        Ok(())
    }
}

fn expect(reader: &mut impl Read, expected: &[u8]) -> Result<()> {
    let mut bytes = [0u8; 6];
    reader.read_exact(&mut bytes[..expected.len()])?;
    ensure!(
        &bytes[..expected.len()] == expected,
        "invalid PlayTools handshake"
    );
    Ok(())
}

pub(super) fn exchange(mut socket: &TcpStream, view: &mut impl Window) -> Result<()> {
    let mut input = BufReader::new(socket);
    expect(&mut input, b"MAA\0")?;
    socket.write_all(b"OKAY")?;
    expect(&mut input, b"\0\x04VERN")?;
    socket.write_all(&3u32.to_be_bytes())?;
    expect(&mut input, b"\0\x04SIZE")?;
    ensure!(
        view.frame()?.dimensions() == (WIDTH, HEIGHT),
        "unexpected window size"
    );
    socket.write_all(&(WIDTH as u16).to_be_bytes())?;
    socket.write_all(&(HEIGHT as u16).to_be_bytes())?;
    let mut touch = Touch::default();
    let mut bgr = Vec::new();
    loop {
        let mut header = [0; 2];
        if input.read(&mut header[..1])? == 0 {
            ensure!(touch.release_after.is_none(), "interrupted drag");
            return Ok(());
        }
        input.read_exact(&mut header[1..])?;
        let size = u16::from_be_bytes(header) as usize;
        ensure!(matches!(size, 4 | 9), "invalid PlayTools command length");
        let mut msg = [0; 9];
        input
            .read_exact(&mut msg[..size])
            .context("truncated request")?;
        match &msg[..size] {
            cmd @ (b"BGR\x01" | b"SCRN") => {
                let frame = view.frame()?;
                ensure!(frame.dimensions() == (WIDTH, HEIGHT), "window size changed");
                let pixels: &[u8] = if cmd == b"BGR\x01" {
                    bgr.clear();
                    bgr.reserve((WIDTH * HEIGHT * 3) as usize);
                    for p in frame.as_raw().as_chunks::<4>().0 {
                        bgr.extend_from_slice(&[p[2], p[1], p[0]]);
                    }
                    socket.write_all(&WIDTH.to_be_bytes())?;
                    socket.write_all(&HEIGHT.to_be_bytes())?;
                    &bgr
                } else {
                    frame.as_raw()
                };
                socket.write_all(&(pixels.len() as u32).to_be_bytes())?;
                socket.write_all(pixels)?;
            }
            [b'T', b'U', b'C', b'H', phase, a, b, c, d] => {
                let x = u16::from_be_bytes([*a, *b]);
                let y = u16::from_be_bytes([*c, *d]);
                touch.apply(view, *phase, x.into(), y.into())?;
            }
            _ => bail!("unsupported PlayTools command"),
        }
    }
}
