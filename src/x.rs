//! The X11 side: one connection, the windows, their pictures, the monitors and the keyboard.
use std::collections::HashMap;
use std::sync::OnceLock;

use tiny_skia::Pixmap;
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub struct Display {
    pub conn: RustConnection,
    pub root: Window,
    pub screen: Screen,
    /// The 32 bit visual and its colour map, for windows with transparency.
    argb: Option<(Visualid, Colormap)>,
    atoms: std::sync::Mutex<HashMap<&'static str, Atom>>,
}

static DISPLAY: OnceLock<Display> = OnceLock::new();

pub fn open() -> Result<&'static Display, String> {
    if let Some(d) = DISPLAY.get() {
        return Ok(d);
    }
    let (conn, n) = x11rb::connect(None).map_err(|e| format!("cannot reach the X server: {e}"))?;
    let screen = conn.setup().roots[n].clone();
    let visual = screen.allowed_depths.iter().filter(|d| d.depth == 32)
        .flat_map(|d| &d.visuals).find(|v| v.class == VisualClass::TRUE_COLOR).map(|v| v.visual_id);
    let argb = visual.and_then(|v| {
        let map = conn.generate_id().ok()?;
        conn.create_colormap(ColormapAlloc::NONE, map, screen.root, v).ok()?;
        Some((v, map))
    });
    Ok(DISPLAY.get_or_init(|| Display { root: screen.root, screen, conn, argb, atoms: Default::default() }))
}

pub fn get() -> &'static Display {
    open().expect("X server")
}

/// x, y, width, height on the screen.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn holds(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

impl Display {
    pub fn atom(&self, name: &'static str) -> Atom {
        if let Some(a) = self.atoms.lock().unwrap().get(name) {
            return *a;
        }
        let a = self.conn.intern_atom(false, name.as_bytes()).ok().and_then(|c| c.reply().ok()).map_or(0, |r| r.atom);
        self.atoms.lock().unwrap().insert(name, a);
        a
    }

    pub fn flush(&self) {
        let _ = self.conn.flush();
    }

    /// Interface scale, from the desktop's Xft.dpi setting.
    pub fn scale(&self) -> f32 {
        let dpi = x11rb::resource_manager::new_from_default(&self.conn).ok()
            .and_then(|db| db.get_string("Xft.dpi", "").and_then(|v| v.parse::<f32>().ok()));
        (dpi.unwrap_or(96.0) / 96.0).clamp(0.75, 4.0)
    }

    fn cardinals(&self, window: Window, property: Atom) -> Vec<u32> {
        self.conn.get_property(false, window, property, AtomEnum::ANY, 0, 64).ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    /// The window that has the keyboard, as the window manager sees it; 0 for none.
    pub fn active(&self) -> Window {
        self.cardinals(self.root, self.atom("_NET_ACTIVE_WINDOW")).first().copied().unwrap_or(0)
    }

    pub fn activate(&self, window: Window) {
        self.tell_wm(window, self.atom("_NET_ACTIVE_WINDOW"), [2, 0, 0, 0, 0]);
    }

    /// A request to the window manager about one of the windows.
    pub fn tell_wm(&self, window: Window, message: Atom, data: [u32; 5]) {
        let event = ClientMessageEvent::new(32, window, message, data);
        let _ = self.conn.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event);
        self.flush();
    }

    /// The process a window belongs to, if it says.
    pub fn pid_of(&self, window: Window) -> Option<u32> {
        self.cardinals(window, self.atom("_NET_WM_PID")).first().copied()
    }

    /// The lower-cased WM_CLASS of a window, both names.
    pub fn class_of(&self, window: Window) -> String {
        self.conn.get_property(false, window, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 64).ok()
            .and_then(|c| c.reply().ok())
            .map(|r| String::from_utf8_lossy(&r.value).replace('\0', " ").to_lowercase())
            .unwrap_or_default()
    }

    /// The desktop and the panel take no text.
    pub fn takes_no_text(&self, window: Window) -> bool {
        let kind = self.cardinals(window, self.atom("_NET_WM_WINDOW_TYPE"));
        window == 0 || kind.contains(&self.atom("_NET_WM_WINDOW_TYPE_DESKTOP")) || kind.contains(&self.atom("_NET_WM_WINDOW_TYPE_DOCK"))
    }

    fn monitors(&self) -> Vec<Rect> {
        let found: Vec<Rect> = self.conn.randr_get_monitors(self.root, true).ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.monitors.iter().map(|m| Rect { x: m.x.into(), y: m.y.into(), w: m.width.into(), h: m.height.into() }).collect())
            .unwrap_or_default();
        if found.is_empty() {
            vec![Rect { x: 0, y: 0, w: self.screen.width_in_pixels.into(), h: self.screen.height_in_pixels.into() }]
        } else {
            found
        }
    }

    /// The usable part of the monitor that holds the point (without the panels).
    pub fn work_area(&self, x: i32, y: i32) -> Rect {
        let all = self.monitors();
        let m = *all.iter().find(|m| m.holds(x, y)).unwrap_or(&all[0]);
        let work = self.cardinals(self.root, self.atom("_NET_WORKAREA"));
        let Some(&[wx, wy, ww, wh]) = work.get(0..4) else { return m };
        let (left, top) = (m.x.max(wx as i32), m.y.max(wy as i32));
        let (right, bottom) = ((m.x + m.w).min((wx + ww) as i32), (m.y + m.h).min((wy + wh) as i32));
        if right > left && bottom > top { Rect { x: left, y: top, w: right - left, h: bottom - top } } else { m }
    }

    /// Where a window is on the screen.
    pub fn place_of(&self, window: Window) -> Option<Rect> {
        let size = self.conn.get_geometry(window).ok()?.reply().ok()?;
        let at = self.conn.translate_coordinates(window, self.root, 0, 0).ok()?.reply().ok()?;
        Some(Rect { x: at.dst_x.into(), y: at.dst_y.into(), w: size.width.into(), h: size.height.into() })
    }

    /// The modifiers held right now, as in a key event's state.
    pub fn modifiers(&self) -> u16 {
        self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok()).map_or(0, |p| p.mask.into())
    }

    /// The pointer on the screen, and whether the left or right button is down.
    pub fn pointer(&self) -> (i32, i32, bool) {
        let Some(p) = self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok()) else { return (0, 0, false) };
        let pressed = u16::from(p.mask) & u16::from(KeyButMask::BUTTON1 | KeyButMask::BUTTON3) != 0;
        (p.root_x.into(), p.root_y.into(), pressed)
    }

    /// A floating window with transparency that never takes the keyboard.
    pub fn floating(&self, title: &str) -> Result<Window, String> {
        let (visual, map) = self.argb.ok_or("this X server has no 32 bit visual")?;
        let window = self.conn.generate_id().map_err(|e| e.to_string())?;
        let values = CreateWindowAux::new().override_redirect(1).border_pixel(0).background_pixel(0).colormap(map)
            .event_mask(EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::EXPOSURE);
        self.conn.create_window(32, window, self.root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, visual, &values).map_err(|e| e.to_string())?;
        self.name(window, title);
        Ok(window)
    }

    pub fn name(&self, window: Window, title: &str) {
        let _ = self.conn.change_property8(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, title.as_bytes());
        let _ = self.conn.change_property8(PropMode::REPLACE, window, self.atom("_NET_WM_NAME"), self.atom("UTF8_STRING"), title.as_bytes());
        let _ = self.conn.change_property8(PropMode::REPLACE, window, AtomEnum::WM_CLASS, AtomEnum::STRING, b"dictagram\0Dictagram\0");
    }

    pub fn show(&self, window: Window) {
        let _ = self.conn.map_window(window);
        let _ = self.conn.configure_window(window, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE));
        self.flush();
    }

    pub fn hide(&self, window: Window) {
        let _ = self.conn.unmap_window(window);
        self.flush();
    }

    /// Sends premultiplied RGBA pixels to a window of the given depth.
    fn put(&self, window: Window, depth: u8, pix: &Pixmap, alpha: u8) {
        let (w, h) = (pix.width() as usize, pix.height() as usize);
        let mut data = Vec::with_capacity(w * h * 4);
        for p in pix.data().chunks_exact(4) {
            let k = |v: u8| if alpha == 255 { v } else { (v as u32 * alpha as u32 / 255) as u8 };
            data.extend_from_slice(&[k(p[2]), k(p[1]), k(p[0]), k(p[3])]);
        }
        let Ok(gc) = self.conn.generate_id() else { return };
        let _ = self.conn.create_gc(gc, window, &CreateGCAux::new());
        let rows = ((self.conn.maximum_request_bytes() - 64) / (w * 4)).max(1);
        for (n, part) in data.chunks(rows * w * 4).enumerate() {
            let _ = self.conn.put_image(ImageFormat::Z_PIXMAP, window, gc, w as u16, (part.len() / (w * 4)) as u16, 0, (n * rows) as i16, 0, depth, part);
        }
        let _ = self.conn.free_gc(gc);
    }

    /// Clicks go through wherever the picture is (almost) transparent.
    fn shape(&self, window: Window, pix: &Pixmap) {
        let w = pix.width() as usize;
        let mut boxes: Vec<Rectangle> = Vec::new();
        // boxes of the row above, to grow instead of adding the same again
        let mut above: Vec<usize> = Vec::new();
        for (y, row) in pix.data().chunks_exact(w * 4).enumerate() {
            let mut now = Vec::new();
            let mut x = 0;
            while x < w {
                while x < w && row[x * 4 + 3] <= 100 {
                    x += 1;
                }
                let start = x;
                while x < w && row[x * 4 + 3] > 100 {
                    x += 1;
                }
                if x > start {
                    let same = above.iter().copied().find(|&i| boxes[i].x == start as i16 && boxes[i].width == (x - start) as u16);
                    now.push(match same {
                        Some(i) => {
                            boxes[i].height += 1;
                            i
                        }
                        None => {
                            boxes.push(Rectangle { x: start as i16, y: y as i16, width: (x - start) as u16, height: 1 });
                            boxes.len() - 1
                        }
                    });
                }
            }
            above = now;
        }
        let _ = self.conn.shape_rectangles(shape::SO::SET, shape::SK::INPUT, ClipOrdering::UNSORTED, window, 0, 0, &boxes);
    }

    /// Shows the picture as the whole of a floating window at (x, y).
    pub fn present(&self, window: Window, pix: &Pixmap, x: i32, y: i32, alpha: u8) {
        let place = ConfigureWindowAux::new().x(x).y(y).width(pix.width()).height(pix.height());
        let _ = self.conn.configure_window(window, &place);
        self.shape(window, pix);
        self.put(window, 32, pix, alpha);
        self.flush();
    }

    /// Paints an ordinary (opaque) window.
    pub fn paint(&self, window: Window, pix: &Pixmap) {
        self.put(window, self.screen.root_depth, pix, 255);
        self.flush();
    }

    /// The pixels of a screen rectangle, as BGRA. Parts outside the screen are cut off first.
    pub fn grab(&self, x: i32, y: i32, w: i32, h: i32) -> Option<(Rect, Vec<u8>)> {
        let (sw, sh) = (self.screen.width_in_pixels as i32, self.screen.height_in_pixels as i32);
        let (l, t, r, b) = (x.max(0), y.max(0), (x + w).min(sw), (y + h).min(sh));
        if r <= l || b <= t {
            return None;
        }
        let image = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, l as i16, t as i16, (r - l) as u16, (b - t) as u16, !0).ok()?.reply().ok()?;
        let area = Rect { x: l, y: t, w: r - l, h: b - t };
        (image.data.len() == (area.w * area.h * 4) as usize).then_some((area, image.data))
    }

    /// Keysyms of every key, level by level.
    pub fn keymap(&self) -> Keymap {
        let (lo, hi) = (self.conn.setup().min_keycode, self.conn.setup().max_keycode);
        let reply = self.conn.get_keyboard_mapping(lo, hi - lo + 1).ok().and_then(|c| c.reply().ok());
        let (per, syms) = reply.map_or((1, Vec::new()), |r| (r.keysyms_per_keycode as usize, r.keysyms));
        Keymap { first: lo, per: per.max(1), syms }
    }

    /// Presses or releases a key as if it came from the keyboard.
    pub fn fake_key(&self, code: u8, down: bool) {
        let kind = if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
        let _ = self.conn.xtest_fake_input(kind, code, 0, self.root, 0, 0, 0);
        self.flush();
    }

    pub fn is_down(&self, code: u8) -> bool {
        self.conn.query_keymap().ok().and_then(|c| c.reply().ok())
            .is_some_and(|r| r.keys[code as usize / 8] & (1 << (code % 8)) != 0)
    }
}

pub struct Keymap {
    first: u8,
    per: usize,
    syms: Vec<u32>,
}

impl Keymap {
    pub fn sym(&self, code: u8, level: usize) -> u32 {
        let at = code.saturating_sub(self.first) as usize * self.per;
        let sym = |level: usize| self.syms.get(at + level.min(self.per - 1)).copied().unwrap_or(0);
        match sym(level) {
            0 => sym(0),
            s => s,
        }
    }

    /// The key that types this keysym without or with Shift.
    pub fn code(&self, sym: u32) -> Option<u8> {
        (0..2).find_map(|level| {
            self.syms.chunks(self.per).position(|k| k.get(level) == Some(&sym)).map(|i| self.first + i as u8)
        })
    }
}

/// The character a keysym types, for searching.
pub fn character(sym: u32) -> Option<char> {
    match sym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(sym),
        0x0100_0100..=0x0110_ffff => char::from_u32(sym - 0x0100_0000),
        _ => None,
    }
}
