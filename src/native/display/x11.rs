//! Bind one X11 client. No root capture, global pointer or keyboard injection.
use super::Held;
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use serde_json::Value;
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        xproto::*,
    },
    rust_connection::RustConnection,
};

x11rb::atom_manager! {
    Atoms: AtomCookies { _NET_CLIENT_LIST, _NET_WM_NAME, _NET_WM_PID, }
}

#[derive(PartialEq)]
struct Target {
    id: Window,
    title: Vec<u8>,
    class: Vec<u8>,
    pid: Option<u32>,
    width: u16,
    height: u16,
    border: u16,
    depth: u8,
}

fn property(conn: &RustConnection, id: Window, atom: Atom) -> Result<GetPropertyReply> {
    let reply = conn
        .get_property(false, id, atom, AtomEnum::ANY, 0, 16384)?
        .reply()?;
    ensure!(reply.bytes_after == 0, "truncated window property");
    Ok(reply)
}

fn windows(conn: &RustConnection, root: Window, atoms: &Atoms) -> Result<Vec<Window>> {
    let list = property(conn, root, atoms._NET_CLIENT_LIST)?;
    Ok(match list.value32() {
        Some(ids) => ids.collect(),
        None => conn.query_tree(root)?.reply()?.children,
    })
}

fn title(conn: &RustConnection, atoms: &Atoms, id: Window) -> Result<Vec<u8>> {
    let mut title = property(conn, id, atoms._NET_WM_NAME)?.value;
    if title.is_empty() {
        title = property(conn, id, AtomEnum::WM_NAME.into())?.value;
    }
    Ok(title)
}

// A minimized window or a title collision should also suppress a second
// launch. The worker separately checks visibility, uniqueness and identity.
pub(super) fn present(spec: &Value) -> Result<bool> {
    let name = spec["title"].as_str().context("missing X11 title")?;
    let (conn, screen) = x11rb::connect(None).context("X11 display unavailable")?;
    let root = conn.setup().roots[screen].root;
    let atoms = Atoms::new(&conn)?.reply()?;
    for id in windows(&conn, root, &atoms)? {
        if id != root && title(&conn, &atoms, id)? == name.as_bytes() {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Target {
    fn read(conn: &RustConnection, atoms: &Atoms, id: Window) -> Result<Self> {
        let attr = conn.get_window_attributes(id)?;
        let geometry = conn.get_geometry(id)?;
        ensure!(
            attr.reply()?.map_state == MapState::VIEWABLE,
            "window not viewable"
        );
        let g = geometry.reply()?;
        let title = title(conn, atoms, id)?;
        let class = property(conn, id, AtomEnum::WM_CLASS.into())?.value;
        let pid = property(conn, id, atoms._NET_WM_PID)?
            .value32()
            .and_then(|mut v| v.next());
        Ok(Self {
            id,
            title,
            class,
            pid,
            width: g.width,
            height: g.height,
            border: g.border_width,
            depth: g.depth,
        })
    }

    fn matches(&self, spec: &Value) -> bool {
        spec["title"]
            .as_str()
            .is_some_and(|s| s.as_bytes() == self.title)
            && spec.get("id").is_none_or(|v| *v == self.id)
            && spec
                .get("pid")
                .is_none_or(|v| self.pid.is_some_and(|pid| *v == pid))
            && spec.get("class").is_none_or(|v| {
                v.as_str().is_some_and(|s| {
                    !s.is_empty()
                        && self
                            .class
                            .split(|c| *c == 0)
                            .any(|part| s.as_bytes() == part)
                })
            })
    }
}

pub(super) struct X11 {
    conn: RustConnection,
    atoms: Atoms,
    root: Window,
    target: Target,
    pixmap: Option<Pixmap>,
    pub input: bool,
    pub pos: Option<(i16, i16)>,
    lost: bool,
}

impl X11 {
    pub(super) fn open(spec: &Value) -> Result<Self> {
        ensure!(
            spec["title"].as_str().is_some_and(|s| !s.trim().is_empty()),
            "an exact X11 window title is required"
        );
        let (conn, screen) = x11rb::connect(None).context("X11 display unavailable")?;
        let root = conn.setup().roots[screen].root;
        ensure!(
            conn.setup().image_byte_order == ImageOrder::LSB_FIRST,
            "unsupported X11 byte order"
        );
        let atoms = Atoms::new(&conn)?.reply()?;
        let mut found = windows(&conn, root, &atoms)?
            .into_iter()
            .filter(|id| *id != root && spec.get("id").is_none_or(|v| *v == *id))
            .filter_map(|id| Target::read(&conn, &atoms, id).ok())
            .filter(|v| v.matches(spec));
        let target = found.next().context("no matching X11 window")?;
        ensure!(found.next().is_none(), "multiple matching X11 windows");
        ensure!(
            matches!(target.depth, 24 | 32)
                && (1..=4096).contains(&target.width)
                && (1..=4096).contains(&target.height),
            "unsupported X11 window size or depth"
        );
        conn.change_window_attributes(
            target.id,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        let mut this = Self {
            conn,
            atoms,
            root,
            target,
            pixmap: None,
            input: spec["input"] == true,
            pos: None,
            lost: false,
        };
        this.check()?;
        Ok(this)
    }

    pub(super) fn id(&self) -> Window {
        self.target.id
    }

    pub(super) fn check(&mut self) -> Result<()> {
        let current = Target::read(&self.conn, &self.atoms, self.id());
        while let Some(event) = self.conn.poll_for_event()? {
            if matches!(event, Event::DestroyNotify(_) | Event::UnmapNotify(_)) {
                self.lost = true;
            }
        }
        self.lost |= current.as_ref().ok() != Some(&self.target);
        ensure!(!self.lost, "X11 target changed or is no longer visible");
        Ok(())
    }

    fn read(&self, drawable: Drawable, offset: i16) -> Result<Vec<u8>> {
        let t = &self.target;
        Ok(self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                drawable,
                offset,
                offset,
                t.width,
                t.height,
                u32::MAX,
            )?
            .reply()?
            .data)
    }

    pub(super) fn capture(&mut self) -> Result<RgbaImage> {
        self.check()?;
        let border = i16::try_from(self.target.border)?;
        let mut frame = match self.pixmap {
            Some(id) => self.read(id, border)?,
            None => match self.read(self.id(), 0) {
                Ok(bytes) => bytes,
                Err(_) => {
                    // XGetImage on an off-screen edge may fail. A named pixmap
                    // is tied to the selected window and includes its border.
                    self.check()?;
                    self.conn.composite_query_version(0, 4)?.reply()?;
                    self.conn
                        .composite_redirect_window(self.id(), Redirect::AUTOMATIC)?
                        .check()?;
                    let id = self.conn.generate_id()?;
                    self.conn
                        .composite_name_window_pixmap(self.id(), id)?
                        .check()?;
                    self.pixmap = Some(id);
                    self.read(id, border)?
                }
            },
        };
        self.check()?;
        let (w, h) = (u32::from(self.target.width), u32::from(self.target.height));
        ensure!(
            frame.len() == (w * h * 4) as usize,
            "unsupported X11 pixel format"
        );
        for pixel in frame.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        RgbaImage::from_raw(w, h, frame).context("invalid X11 image")
    }

    pub(super) fn motion(&mut self, x: i32, y: i32, held: &Held) -> Result<()> {
        ensure!(
            (0..i32::from(self.target.width)).contains(&x)
                && (0..i32::from(self.target.height)).contains(&y),
            "point outside X11 window"
        );
        self.pos = Some((x as i16, y as i16));
        self.send("motion", 0, false, held)
    }

    pub(super) fn send(&mut self, kind: &str, code: i32, down: bool, held: &Held) -> Result<()> {
        ensure!(self.input, "X11 input disabled by local policy");
        self.check()?;
        let (ty, detail, mask) = match (kind, code, down) {
            ("motion", _, _) => (MOTION_NOTIFY_EVENT, 0, EventMask::POINTER_MOTION),
            ("button", 272, true) if self.pos.is_some() => {
                (BUTTON_PRESS_EVENT, 1, EventMask::BUTTON_PRESS)
            }
            ("button", 272, false) if self.pos.is_some() => {
                (BUTTON_RELEASE_EVENT, 1, EventMask::BUTTON_RELEASE)
            }
            ("key", 1..=247, true) => (KEY_PRESS_EVENT, code as u8 + 8, EventMask::KEY_PRESS),
            ("key", 1..=247, false) => (KEY_RELEASE_EVENT, code as u8 + 8, EventMask::KEY_RELEASE),
            _ => bail!("unsupported X11 event"),
        };
        let (x, y) = self.pos.unwrap_or_default();
        let loc = self
            .conn
            .translate_coordinates(self.id(), self.root, x, y)?
            .reply()?;
        let mut state = KeyButMask::default();
        if held.contains(&("button", 272)) {
            state |= KeyButMask::BUTTON1;
        }
        for (codes, flag) in [
            ([29, 97], KeyButMask::CONTROL),
            ([42, 54], KeyButMask::SHIFT),
            ([56, 100], KeyButMask::MOD1),
        ] {
            if codes.into_iter().any(|key| held.contains(&("key", key))) {
                state |= flag;
            }
        }
        // Core key, button and motion events have the same X11 wire layout.
        let event = KeyPressEvent {
            response_type: ty,
            detail,
            sequence: 0,
            time: x11rb::CURRENT_TIME,
            root: self.root,
            event: self.id(),
            child: x11rb::NONE,
            root_x: loc.dst_x,
            root_y: loc.dst_y,
            event_x: x,
            event_y: y,
            state,
            same_screen: true,
        };
        self.conn
            .send_event(false, self.id(), mask, event)?
            .check()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
