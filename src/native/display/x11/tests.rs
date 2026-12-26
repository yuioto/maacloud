//! Exercise the public Display boundary on a temporary Xwayland server only.
use super::super::Display;
use super::*;
use serde_json::json;
use std::env;
use x11rb::wrapper::ConnectionExt as _;

#[test]
#[ignore = "requires the isolated rrwl + Xwayland fixture in tests/x11.py"]
fn pinned_x11_windows() -> Result<()> {
    ensure!(
        env::var("MAACLOUD_TEST_X11").as_deref() == Ok("1")
            && env::var("DISPLAY").ok().is_some_and(|d| {
                d.strip_prefix(':')
                    .is_some_and(|n| n.parse::<u16>().is_ok())
            })
            && env::var("WAYLAND_DISPLAY").as_deref() == Ok("wayland-rrwl-x11"),
        "use the isolated Xwayland fixture"
    );
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    overhanging_window(&conn, root)?;
    pinned_geometry(&conn, root)?;
    directed_input(&conn, root)
}

fn set_title(c: &RustConnection, id: Window, title: &str) -> Result<()> {
    c.change_property8(
        PropMode::REPLACE,
        id,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        title.as_bytes(),
    )?
    .check()?;
    Ok(())
}

fn window(c: &RustConnection, root: Window, x: i16, title: &str, color: u32) -> Result<Window> {
    let id = c.generate_id()?;
    let mask = EventMask::BUTTON_PRESS
        | EventMask::BUTTON_RELEASE
        | EventMask::POINTER_MOTION
        | EventMask::KEY_PRESS
        | EventMask::KEY_RELEASE;
    c.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        id,
        root,
        x,
        80,
        320,
        240,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(color)
            .event_mask(mask),
    )?
    .check()?;
    set_title(c, id, title)?;
    c.map_window(id)?.check()?;
    assert_eq!(
        c.get_window_attributes(id)?.reply()?.map_state,
        MapState::VIEWABLE
    );
    Ok(id)
}

fn open(spec: &Value) -> Result<Display> {
    Display::open(&json!({"x11":spec}), "x11")
}

fn lost(display: &mut Display) {
    assert!(display.capture().is_err());
    assert!(display.motion(20, 30).is_err());
    assert!(display.press("key", 30, true).is_err());
}

fn overhanging_window(c: &RustConnection, root: Window) -> Result<()> {
    let spec = json!({"title":"Overhang"});
    assert!(!present(&spec)?);
    let target = window(c, root, -40, "Overhang", 0x648512)?;
    assert!(present(&spec)?);
    c.unmap_window(target)?.check()?;
    assert!(present(&spec)?);
    assert!(open(&spec).is_err());
    c.map_window(target)?.check()?;
    let mut view = open(&json!({"title":"Overhang", "input":true}))?;
    assert_eq!(view.name(), format!("x11-{target}"));
    assert_eq!(view.capture()?.dimensions(), (320, 240));
    // Draw inside the part outside the root to distinguish a named pixmap
    // from a crop of the visible desktop.
    c.clear_area(false, target, 0, 0, 0, 0)?.check()?;
    let gc = c.generate_id()?;
    c.create_gc(gc, target, &CreateGCAux::new().foreground(0xE7A250))?
        .check()?;
    c.poly_fill_rectangle(
        target,
        gc,
        &[Rectangle {
            x: 0,
            y: 0,
            width: 24,
            height: 24,
        }],
    )?
    .check()?;
    c.free_gc(gc)?.check()?;
    let frame = view.capture()?;
    assert_eq!(frame[(8, 8)].0, [231, 162, 80, 255]);
    assert_eq!(frame[(80, 80)].0, [100, 133, 18, 255]);
    c.unmap_window(target)?.check()?;
    c.map_window(target)?.check()?;
    lost(&mut view);
    assert!(events(c, target)?.is_empty());
    c.destroy_window(target)?.check()?;
    Ok(())
}

fn pinned_geometry(c: &RustConnection, root: Window) -> Result<()> {
    let title = "Duplicate title";
    let target = window(c, root, 80, title, 0xA42326)?;
    let other = window(c, root, 540, title, 0xCB4508)?;
    c.change_property8(
        PropMode::REPLACE,
        target,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"fixture\0First\0",
    )?
    .check()?;
    let atoms = Atoms::new(c)?.reply()?;
    c.change_property32(
        PropMode::REPLACE,
        target,
        atoms._NET_WM_PID,
        AtomEnum::CARDINAL,
        &[7],
    )?
    .check()?;
    let spec = json!({"title":title,"id":target,"class":"First","pid":7,"input":true});
    for (key, wrong) in [
        ("title", json!("Duplicate")),
        ("class", json!("Second")),
        ("pid", json!(8)),
        ("id", json!(other)),
    ] {
        let mut bad = spec.clone();
        bad[key] = wrong;
        assert!(open(&bad).is_err());
    }
    for key in ["id", "pid", "class"] {
        let one = open(&json!({"title":title,key:spec[key]}))?;
        assert_eq!(one.name(), format!("x11-{target}"));
    }
    let mut view = open(&spec)?;
    assert_eq!(view.capture()?[(80, 80)].0, [0xA4, 0x23, 0x26, 255]);
    c.configure_window(target, &ConfigureWindowAux::new().width(321))?
        .check()?;
    lost(&mut view);
    assert!(events(c, target)?.is_empty());
    c.destroy_window(target)?.check()?;
    c.destroy_window(other)?.check()?;
    Ok(())
}

fn events(c: &RustConnection, target: Window) -> Result<Vec<(u8, u8)>> {
    c.sync()?;
    let mut received = Vec::new();
    while let Some(event) = c.poll_for_event()? {
        let (id, x, y, detail) = match &event {
            Event::MappingNotify(_) => continue,
            Event::MotionNotify(e) => (e.event, e.event_x, e.event_y, 0),
            Event::ButtonPress(e) | Event::ButtonRelease(e) => {
                (e.event, e.event_x, e.event_y, e.detail)
            }
            Event::KeyPress(e) | Event::KeyRelease(e) => (e.event, e.event_x, e.event_y, e.detail),
            _ => bail!("unexpected fixture event"),
        };
        assert!(event.sent_event());
        assert_eq!((id, x, y), (target, 20, 30));
        received.push((event.response_type(), detail));
    }
    Ok(received)
}

fn directed_input(c: &RustConnection, root: Window) -> Result<()> {
    let title = "Unique title";
    let target = window(c, root, 80, title, 0x124386)?;
    // A distinct observer verifies actual delivery, independent of the window
    // ID carried inside the synthetic event.
    let (observer, _) = x11rb::connect(None)?;
    let other = window(&observer, root, 540, "Other", 0xCB4508)?;
    let mut view = open(&json!({"title":title}))?;
    let frame = view.capture()?;
    assert_eq!(frame.dimensions(), (320, 240));
    assert_eq!(frame[(120, 60)].0, [0x12, 0x43, 0x86, 255]);
    assert!(view.motion(20, 30).is_err());
    assert!(view.press("button", 272, true).is_err());

    let spec = json!({"title":title,"input":true});
    let mut control = open(&spec)?;
    assert_eq!(control.name(), format!("x11-{target}"));
    for (x, y) in [(-1, 0), (0, -1), (320, 0), (0, 240)] {
        assert!(control.motion(x, y).is_err());
    }
    control.motion(20, 30)?;
    control.press("button", 272, true)?;
    control.press("button", 272, false)?;
    control.press("button", 272, true)?;
    control.release();
    control.press("key", 30, true)?;
    control.release();
    assert_eq!(
        events(c, target)?,
        [
            (MOTION_NOTIFY_EVENT, 0),
            (BUTTON_PRESS_EVENT, 1),
            (BUTTON_RELEASE_EVENT, 1),
            (BUTTON_PRESS_EVENT, 1),
            (BUTTON_RELEASE_EVENT, 1),
            (KEY_PRESS_EVENT, 38),
            (KEY_RELEASE_EVENT, 38)
        ]
    );

    assert!(events(&observer, other)?.is_empty());
    set_title(&observer, other, title)?;
    assert!(open(&spec).is_err());
    observer.unmap_window(other)?.check()?;
    let mut second = open(&spec)?;
    assert_eq!(second.capture()?[(120, 60)].0, [0x12, 0x43, 0x86, 255]);
    observer.map_window(other)?.check()?;
    // Another visible window now owns the matching title. Neither the handle
    // that sees a rename nor the one that sees destruction may rebind.
    set_title(c, target, "Renamed")?;
    lost(&mut control);
    c.destroy_window(target)?.check()?;
    lost(&mut second);
    assert!(events(c, target)?.is_empty());
    assert!(events(&observer, other)?.is_empty());
    Ok(())
}
