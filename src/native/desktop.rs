//! One PlayTools client and one window for the lifetime of a MaaCore instance.
mod protocol;
#[cfg(test)]
mod tests;
mod viewport;

use super::display::Display;
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use protocol::Window;
use serde_json::Value;
use std::{
    io::ErrorKind,
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use viewport::Viewport;

type Check = Box<dyn Fn(&RgbaImage) -> Result<bool> + Send>;

struct View {
    display: Display,
    mapping: Option<Viewport>,
    check: Option<Check>,
    input: bool,
}

impl View {
    fn capture(&mut self) -> Result<RgbaImage> {
        let frame = self.display.capture()?;
        self.mapping
            .get_or_insert_with(|| Viewport::new(frame.dimensions()))
            .render(frame)
    }
}

struct Link {
    view: Mutex<View>,
    closing: AtomicBool,
    peer: Mutex<Option<TcpStream>>,
    failure: OnceLock<String>,
}

impl Link {
    fn view(&self) -> Result<MutexGuard<'_, View>> {
        self.view
            .lock()
            .map_err(|_| anyhow::anyhow!("window unavailable"))
    }

    fn serve(&self, listener: TcpListener) -> Result<()> {
        while !self.closing.load(Ordering::Acquire) {
            let stream = match listener.accept() {
                Ok((conn, _)) => conn,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if !protocol::own_peer(&stream)? {
                continue;
            }
            drop(listener);
            stream.set_nodelay(true)?;
            stream.set_write_timeout(Some(Duration::from_secs(5)))?;
            {
                let mut peer = self
                    .peer
                    .lock()
                    .map_err(|_| anyhow::anyhow!("bridge unavailable"))?;
                if self.closing.load(Ordering::Acquire) {
                    return Ok(());
                }
                *peer = Some(stream.try_clone()?);
            }
            if let Err(error) = protocol::exchange(&stream, &mut &*self) {
                // MaaCore may report a generic connection error as soon as it
                // sees EOF. Publish the precise guard failure before waking it.
                let _ = self.failure.set(error.to_string());
            }
            // Return EOF even while the core is waiting for a frame.
            let _ = stream.shutdown(Shutdown::Both);
            self.view()?.display.release();
            return Ok(());
        }
        Ok(())
    }
}

impl Window for &Link {
    fn frame(&mut self) -> Result<RgbaImage> {
        let mut view = self.view()?;
        let frame = view.capture()?;
        if let Some(check) = &view.check
            && check(&frame)?
        {
            view.check = None;
        }
        Ok(frame)
    }
    fn motion(&mut self, x: u32, y: u32) -> Result<()> {
        let mut view = self.view()?;
        ensure!(view.input, "window input disabled");
        let (x, y) = view
            .mapping
            .as_ref()
            .context("window not ready")?
            .point(x, y)?;
        view.display.motion(x, y)
    }
    fn button(&mut self, down: bool) -> Result<()> {
        let mut view = self.view()?;
        ensure!(
            view.input && view.mapping.is_some(),
            "window input disabled"
        );
        view.display.press("button", 272, down)
    }
}

pub struct Bridge {
    link: Arc<Link>,
    server: Option<JoinHandle<()>>,
}

impl Bridge {
    pub fn new(cfg: &Value, allow_input: bool) -> Result<Self> {
        let backend = cfg["maa_backend"]
            .as_str()
            .context("desktop backend required")?;
        ensure!(matches!(backend, "rrwl" | "x11"), "invalid desktop backend");
        let mut display = Display::open(cfg, backend)?;
        if allow_input {
            display.guard_input()?;
        }
        let view = View {
            display,
            check: None,
            mapping: None,
            input: allow_input,
        };
        Ok(Self {
            link: Arc::new(Link {
                view: Mutex::new(view),
                closing: AtomicBool::new(false),
                peer: Mutex::new(None),
                failure: OnceLock::new(),
            }),
            server: None,
        })
    }

    pub fn capture(&self) -> Result<RgbaImage> {
        self.link.view()?.capture()
    }

    pub fn watch(&self, check: Option<Check>) -> Result<()> {
        self.link.view()?.check = check;
        Ok(())
    }

    pub fn start(&mut self) -> Result<String> {
        ensure!(self.server.is_none(), "window bridge already running");
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        listener.set_nonblocking(true)?;
        let address = listener.local_addr()?.to_string();
        let link = self.link.clone();
        self.server = Some(
            thread::Builder::new()
                .name("playtools".into())
                .spawn(move || {
                    if let Err(e) = link.serve(listener) {
                        let _ = link.failure.set(e.to_string());
                    }
                })?,
        );
        Ok(address)
    }

    pub fn check(&self) -> Result<()> {
        if let Some(error) = self.link.failure.get() {
            bail!("window bridge: {error}");
        }
        Ok(())
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.link.closing.store(true, Ordering::Release);
        if let Ok(mut peer) = self.link.peer.lock()
            && let Some(conn) = peer.take()
        {
            let _ = conn.shutdown(Shutdown::Both);
        }
        if let Some(thread) = self.server.take() {
            let _ = thread.join();
        }
    }
}
