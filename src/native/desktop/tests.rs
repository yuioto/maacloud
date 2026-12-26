use super::*;
use std::{
    io::{Read, Write},
    net::TcpStream,
};

#[derive(Default)]
struct Fixture {
    clicks: Vec<bool>,
    points: Vec<(u32, u32)>,
}

impl Window for Fixture {
    fn frame(&mut self) -> Result<RgbaImage> {
        Ok(RgbaImage::from_pixel(
            1280,
            720,
            image::Rgba([1, 2, 3, 255]),
        ))
    }
    fn motion(&mut self, x: u32, y: u32) -> Result<()> {
        self.points.push((x, y));
        Ok(())
    }
    fn button(&mut self, down: bool) -> Result<()> {
        self.clicks.push(down);
        Ok(())
    }
}

fn pair() -> Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let client = TcpStream::connect(listener.local_addr()?)?;
    client.set_read_timeout(Some(Duration::from_secs(3)))?;
    let (stream, _) = listener.accept()?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    Ok((client, stream))
}

const START: &[u8] = b"MAA\0\0\x04VERN\0\x04SIZE";

#[test]
fn handshake_frame_order_and_touch() -> Result<()> {
    let (mut client, server) = pair()?;
    assert!(protocol::own_peer(&server)?);
    let handle = thread::spawn(move || {
        let mut window = Fixture::default();
        protocol::exchange(&server, &mut window).unwrap();
        window
    });
    client.write_all(START)?;
    let mut hello = [0; 12];
    client.read_exact(&mut hello)?;
    assert_eq!(&hello, b"OKAY\0\0\0\x03\x05\0\x02\xd0");
    client.write_all(b"\0\x04BGR\x01\0\x04SCRN")?;
    let mut data = vec![0; 1280 * 720 * 3 + 12];
    client.read_exact(&mut data)?;
    assert_eq!(&data[..8], b"\0\0\x05\0\0\0\x02\xd0");
    assert_eq!(&data[8..12], &(1280u32 * 720 * 3).to_be_bytes());
    assert_eq!(&data[12..15], &[3, 2, 1]);
    data.resize(1280 * 720 * 4 + 4, 0);
    client.read_exact(&mut data)?;
    assert_eq!(&data[4..8], &[1, 2, 3, 255]);
    for phase in [0, 1, 3] {
        client.write_all(b"\0\x09TUCH")?;
        client.write_all(&[phase, 0, 20 + phase, 0, 30])?;
    }
    drop(client);
    let view = handle.join().unwrap();
    assert_eq!(view.clicks, [true, false]);
    assert_eq!(view.points, [(20, 30), (21, 30), (23, 30)]);
    Ok(())
}

#[test]
fn reject_truncation_invalid_touch_and_interrupted_drag() -> Result<()> {
    for bytes in [
        b"\0\x09TUCH".as_slice(),
        b"\0\x04TERM",
        b"\xff\xff",
        b"\0\x09TUCH\x03\0\0\0\0",
        b"\0\x09TUCH\0\x05\0\0\0",
        b"\0\x09TUCH\0\0\0\0\0",
    ] {
        let (mut client, server) = pair()?;
        client.write_all(START)?;
        client.write_all(bytes)?;
        client.shutdown(Shutdown::Write)?;
        assert!(protocol::exchange(&server, &mut Fixture::default()).is_err());
    }
    Ok(())
}

#[test]
fn reject_unrelated_client_on_loopback() -> Result<()> {
    use std::process::{Command, Stdio};
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "native::desktop::tests::external_peer"])
        .env("MAACLOUD_TEST_TCP_ADDR", listener.local_addr()?.to_string())
        .stdout(Stdio::null())
        .spawn()?;
    listener.set_nonblocking(true)?;
    let start = std::time::Instant::now();
    loop {
        if let Ok((stream, _)) = listener.accept() {
            assert!(!protocol::own_peer(&stream)?);
            break;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(3),
            "missing test client"
        );
        thread::sleep(Duration::from_millis(5));
    }
    assert!(child.wait()?.success());
    Ok(())
}

#[test]
fn external_peer() {
    if let Ok(addr) = std::env::var("MAACLOUD_TEST_TCP_ADDR") {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    }
}
