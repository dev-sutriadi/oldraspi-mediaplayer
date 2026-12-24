//! Thin helpers over the X11 connection.

use crate::draw::{Canvas, Rect, FACE};
use x11rb::connection::Connection;
use x11rb::properties::WmSizeHints;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

x11rb::atom_manager! {
    pub Atoms: AtomsCookie {
        UTF8_STRING,
        WM_DELETE_WINDOW,
        WM_PROTOCOLS,
        _NET_ACTIVE_WINDOW,
        _NET_WM_ICON,
        _NET_WM_NAME,
        _NET_WM_PID,
    }
}

pub struct X {
    pub conn: RustConnection,
    root: Window,
    pub a: Atoms,
    pub win: Window,
    gc: Gcontext,
    depth: u8,
    bytes: usize,
    masks: [u32; 3],
}

impl X {
    /// Connect and show a fixed-size window.
    pub fn open(w: i32, h: i32, title: &str, icon: &[u32]) -> Res<Self> {
        let (conn, n) = RustConnection::connect(None)?;
        let s = &conn.setup().roots[n];
        let (root, depth, visual) = (s.root, s.root_depth, s.root_visual);
        let masks = s
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == visual && v.class == VisualClass::TRUE_COLOR)
            .map(|v| [v.red_mask, v.green_mask, v.blue_mask])
            .ok_or("a TrueColor display is required")?;
        let bytes = conn
            .setup()
            .pixmap_formats
            .iter()
            .find(|f| f.depth == depth)
            .map_or(4, |f| f.bits_per_pixel as usize / 8);
        if bytes != 2 && bytes != 4 {
            return Err(format!("unsupported display depth: {depth}").into());
        }
        let a = Atoms::new(&conn)?.reply()?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, root, &CreateGCAux::new().graphics_exposures(0))?;
        let win = conn.generate_id()?;
        let x = X {
            conn,
            root,
            a,
            win,
            gc,
            depth,
            bytes,
            masks,
        };
        x.conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            root,
            0,
            0,
            w as u16,
            h as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(x.pixel(FACE))
                .event_mask(
                    EventMask::EXPOSURE
                        | EventMask::KEY_PRESS
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::BUTTON1_MOTION,
                ),
        )?;
        let (c, a) = (&x.conn, &x.a);
        c.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"rplay\0Rplay\0",
        )?;
        x.set_title(title)?;
        c.change_property32(
            PropMode::REPLACE,
            win,
            a.WM_PROTOCOLS,
            AtomEnum::ATOM,
            &[a.WM_DELETE_WINDOW],
        )?;
        c.change_property32(
            PropMode::REPLACE,
            win,
            a._NET_WM_PID,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )?;
        c.change_property32(
            PropMode::REPLACE,
            win,
            a._NET_WM_ICON,
            AtomEnum::CARDINAL,
            icon,
        )?;
        let hints = WmSizeHints {
            min_size: Some((w, h)),
            max_size: Some((w, h)),
            ..Default::default()
        };
        hints.set_normal_hints(c, win)?;
        c.map_window(win)?;
        Ok(x)
    }

    pub fn set_title(&self, title: &str) -> Res<()> {
        let c = &self.conn;
        c.change_property8(
            PropMode::REPLACE,
            self.win,
            self.a._NET_WM_NAME,
            self.a.UTF8_STRING,
            title.as_bytes(),
        )?;
        c.change_property8(
            PropMode::REPLACE,
            self.win,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            title.as_bytes(),
        )?;
        Ok(())
    }

    /// Ask the window manager to bring the window to the front.
    pub fn raise(&self) -> Res<()> {
        let ev = ClientMessageEvent::new(32, self.win, self.a._NET_ACTIVE_WINDOW, [2, 0, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn.send_event(false, self.root, mask, ev)?;
        self.conn.map_window(self.win)?;
        Ok(())
    }

    /// Send part of a canvas to the window.
    pub fn put(&self, c: &Canvas, r: Rect) -> Res<()> {
        let stride = (r.w as usize * self.bytes).div_ceil(4) * 4;
        // Stay below the 256 KiB core request limit.
        let max_rows = (65536 / stride).max(1) as i32;
        let mut y = r.y;
        while y < r.y + r.h {
            let rows = max_rows.min(r.y + r.h - y);
            let mut buf = Vec::with_capacity(stride * rows as usize);
            for j in y..y + rows {
                let i = (j * c.w + r.x) as usize;
                for &p in &c.px[i..i + r.w as usize] {
                    let v = self.pixel(p).to_le_bytes();
                    buf.extend_from_slice(&v[..self.bytes]);
                }
                buf.resize(buf.len().div_ceil(4) * 4, 0);
            }
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.win,
                self.gc,
                r.w as u16,
                rows as u16,
                r.x as i16,
                y as i16,
                0,
                self.depth,
                &buf,
            )?;
            y += rows;
        }
        Ok(())
    }

    fn pixel(&self, p: u32) -> u32 {
        if self.masks == [0xff0000, 0xff00, 0xff] {
            return p;
        }
        let ch = |v: u32, m: u32| (v >> (8 - m.count_ones().min(8))) << m.trailing_zeros();
        ch(p >> 16 & 255, self.masks[0])
            | ch(p >> 8 & 255, self.masks[1])
            | ch(p & 255, self.masks[2])
    }
}
