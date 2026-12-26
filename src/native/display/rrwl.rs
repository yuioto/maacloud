//! rrwl's private socket. A second, long-lived connection leases input.
//! If the worker is killed, the compositor observes EOF and releases the seat.
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde_json::{Value, json};
use std::{
    env,
    io::{ErrorKind, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    process::Command,
    time::Duration,
};

pub(super) struct Rrwl {
    socket: PathBuf,
    id: u64,
    guard: Option<UnixStream>,
}

fn socket(cfg: &Value) -> Result<PathBuf> {
    if let Some(s) = cfg["socket"].as_str().filter(|s| !s.is_empty()) {
        return Ok(s.into());
    }
    if let Some(path) = env::var_os("RRWL_SOCKET").filter(|s| !s.is_empty()) {
        return Ok(path.into());
    }
    let dir = env::var_os("XDG_RUNTIME_DIR").context("no rrwl socket configured")?;
    let name = match env::var("RRWL_INSTANCE") {
        Ok(s) if !s.is_empty() => format!("rrwl-{s}"),
        _ => "rrwl".to_string(),
    };
    Ok(PathBuf::from(dir).join(name).join("control.sock"))
}

impl Rrwl {
    pub(super) fn new(cfg: &Value) -> Result<Self> {
        let id = cfg.get("window").map_or(Some(1), Value::as_u64);
        Ok(Self {
            socket: socket(cfg)?,
            id: id.filter(|&v| v > 0).context("invalid rrwl window")?,
            guard: None,
        })
    }

    pub(super) fn id(&self) -> u64 {
        self.id
    }

    pub(super) fn prepare(
        &self,
        cfg: &mut Value,
        pinned: bool,
        mut command: Command,
    ) -> Result<Option<Command>> {
        let request = json!({"op":"read","path":"/output/info"});
        let info: Value = serde_json::from_slice(&self.exchange(request, 65536)?.1)?;
        ensure!(
            info["layout"] == "fullscreen",
            "Automatic launch requires a dedicated fullscreen rrwl instance"
        );
        let next = info["next_window_id"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("Upgrade rrwl to enable automatic launch")?;
        match info["window_count"].as_u64() {
            Some(0) => {
                ensure!(
                    !pinned || next == self.id,
                    "Next rrwl window does not match the local binding"
                );
                let display = info["wayland_display"]
                    .as_str()
                    .filter(|name| {
                        name.starts_with("wayland-rrwl")
                            && name
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    })
                    .context("invalid rrwl display")?;
                // Clear any inherited desktop route before handing off. This
                // also supports a direct Wayland program, without a wrapper.
                command
                    .env_remove("DISPLAY")
                    .env_remove("XAUTHORITY")
                    .env_remove("WAYLAND_SOCKET")
                    .env(
                        "XDG_RUNTIME_DIR",
                        env::var_os("XDG_RUNTIME_DIR").context("missing XDG_RUNTIME_DIR")?,
                    )
                    .env("RRWL_SOCKET", &self.socket)
                    .env("WAYLAND_DISPLAY", display)
                    .env("XDG_SESSION_TYPE", "wayland");
                cfg["window"] = next.into();
                Ok(Some(command))
            }
            Some(1) => {
                // Only a known ID may be reused, even if it is currently hidden.
                self.read("info", 65536)
                    .context("rrwl already has another window")?;
                Ok(None)
            }
            _ => bail!("Cannot identify a unique rrwl window"),
        }
    }

    fn exchange(&self, req: Value, limit: usize) -> Result<(UnixStream, Vec<u8>)> {
        let mut conn = UnixStream::connect(&self.socket).context("rrwl unavailable")?;
        let timeout = Some(Duration::from_secs(5));
        conn.set_read_timeout(timeout)?;
        conn.set_write_timeout(timeout)?;
        let mut msg = serde_json::to_vec(&req)?;
        msg.push(b'\n');
        conn.write_all(&msg)?;
        let mut header = [0; 5];
        conn.read_exact(&mut header)?;
        let size = u32::from_be_bytes(header[1..].try_into()?) as usize;
        ensure!(size <= limit.max(1024), "oversized rrwl reply");
        let mut data = vec![0; size];
        conn.read_exact(&mut data)?;
        if header[0] != 0 {
            if req["op"] == "guard" && data == b"window already guarded" {
                bail!("rrwl window input is busy. End other control sessions first");
            }
            bail!("rrwl request failed");
        }
        Ok((conn, data))
    }

    pub(super) fn guard(&mut self) -> Result<()> {
        if let Some(conn) = &mut self.guard {
            ensure!(
                matches!(conn.read(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock),
                "rrwl input guard disconnected"
            );
        } else {
            let (conn, _) = self.exchange(json!({"op":"guard","window":self.id}), 0)?;
            conn.set_nonblocking(true)?;
            self.guard = Some(conn);
        }
        Ok(())
    }

    fn read(&self, file: &str, limit: usize) -> Result<Vec<u8>> {
        let path = format!("/windows/{}/{file}", self.id);
        Ok(self.exchange(json!({"op":"read","path":path}), limit)?.1)
    }

    pub(super) fn dimensions(&self) -> Result<(u32, u32)> {
        let info: Value = serde_json::from_slice(&self.read("info", 65536)?)?;
        ensure!(info["mapped"] == true, "window not mapped");
        let size = |key: &str| -> Result<u32> {
            Ok(info[key]
                .as_u64()
                .filter(|n| (1..=4096).contains(n))
                .context("invalid rrwl frame size")? as u32)
        };
        Ok((size("width")?, size("height")?))
    }

    pub(super) fn capture(&self) -> Result<RgbaImage> {
        let (w, h) = self.dimensions()?;
        let expected = (w * h * 4) as usize;
        let frame = self.read("frame.rgba", expected)?;
        ensure!(frame.len() == expected, "rrwl window size changed");
        RgbaImage::from_raw(w, h, frame).context("invalid rrwl frame")
    }

    pub(super) fn input(&mut self, data: String) -> Result<()> {
        self.guard()?;
        let path = format!("/windows/{}/input", self.id);
        self.exchange(json!({"op":"write","path":path,"data":data}), 1024)?;
        Ok(())
    }
}
