//! Thin helpers over the X11 connection.

use crate::draw::{Rect, FACE};
use x11rb::connection::Connection;
use x11rb::properties::{WmSizeHints, WmSizeHintsSpecification};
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
        _NET_WM_STATE,
        _NET_WM_STATE_FULLSCREEN,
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
        let win = x11rb::NONE;
        let mut x = X {
            conn,
            root,
            a,
            win,
            gc,
            depth,
            bytes,
            masks,
        };
        x.win = x.create(w, h, title, icon, None)?;
        Ok(x)
    }

    /// Show a fixed-size dialog over the main window.
    pub fn dialog(&self, w: i32, h: i32, title: &str, icon: &[u32]) -> Res<Window> {
        self.create(w, h, title, icon, Some(self.win))
    }

    fn create(
        &self,
        w: i32,
        h: i32,
        title: &str,
        icon: &[u32],
        parent: Option<Window>,
    ) -> Res<Window> {
        let win = self.conn.generate_id()?;
        let mut hints = WmSizeHints {
            min_size: Some((w, h)),
            max_size: Some((w, h)),
            ..Default::default()
        };
        let (mut px, mut py) = (0, 0);
        if let Some(p) = parent {
            let g = self.conn.get_geometry(p)?.reply()?;
            let o = self
                .conn
                .translate_coordinates(p, self.root, 0, 0)?
                .reply()?;
            let s = self.conn.get_geometry(self.root)?.reply()?;
            px = (o.dst_x as i32 + (g.width as i32 - w) / 2).clamp(0, (s.width as i32 - w).max(0));
            py =
                (o.dst_y as i32 + (g.height as i32 - h) / 2).clamp(0, (s.height as i32 - h).max(0));
            hints.position = Some((WmSizeHintsSpecification::ProgramSpecified, px, py));
        }
        self.conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            self.root,
            px as i16,
            py as i16,
            w as u16,
            h as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(self.pixel(FACE))
                .event_mask(
                    EventMask::EXPOSURE
                        | EventMask::KEY_PRESS
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::BUTTON1_MOTION
                        | EventMask::STRUCTURE_NOTIFY,
                ),
        )?;
        let (c, a) = (&self.conn, &self.a);
        c.change_property8(
            PropMode::REPLACE,
            win,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"rplay\0Rplay\0",
        )?;
        self.name(win, title)?;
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
        if let Some(p) = parent {
            c.change_property32(
                PropMode::REPLACE,
                win,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                &[p],
            )?;
        }
        hints.set_normal_hints(c, win)?;
        c.map_window(win)?;
        Ok(win)
    }

    pub fn screen_size(&self) -> Res<(u16, u16)> {
        let g = self.conn.get_geometry(self.root)?.reply()?;
        Ok((g.width, g.height))
    }

    /// A black window inside `parent` for the picture. Mouse and keys go to the parent.
    pub fn picture(&self, parent: Window, size: (u32, u32)) -> Res<Window> {
        let win = self.conn.generate_id()?;
        self.conn.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            win,
            parent,
            0,
            0,
            size.0 as u16,
            size.1 as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &CreateWindowAux::new()
                .background_pixel(self.pixel(0))
                .event_mask(EventMask::EXPOSURE),
        )?;
        self.conn.map_window(win)?;
        Ok(win)
    }

    /// Put the picture window in the middle of a window of `room`.
    pub fn centre(&self, win: Window, size: (u32, u32), room: (u32, u32)) -> Res<()> {
        let aux = ConfigureWindowAux::new()
            .x((room.0 as i32 - size.0 as i32) / 2)
            .y((room.1 as i32 - size.1 as i32) / 2)
            .width(size.0)
            .height(size.1);
        self.conn.configure_window(win, &aux)?;
        Ok(())
    }

    /// Ask the window manager to fill the screen with `win`, or to stop doing so.
    /// The pointer is hidden while it does.
    pub fn fullscreen(&self, win: Window, on: bool) -> Res<()> {
        let ev = ClientMessageEvent::new(
            32,
            win,
            self.a._NET_WM_STATE,
            [u32::from(on), self.a._NET_WM_STATE_FULLSCREEN, 0, 1, 0],
        );
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        self.conn.send_event(false, self.root, mask, ev)?;
        let cursor = if on {
            self.blank_cursor()?
        } else {
            x11rb::NONE
        };
        let aux = ChangeWindowAttributesAux::new().cursor(cursor);
        self.conn.change_window_attributes(win, &aux)?;
        if on {
            self.conn.free_cursor(cursor)?;
        }
        Ok(())
    }

    fn blank_cursor(&self) -> Res<Cursor> {
        let c = &self.conn;
        let (pixmap, gc, cursor) = (c.generate_id()?, c.generate_id()?, c.generate_id()?);
        c.create_pixmap(1, pixmap, self.root, 1, 1)?;
        c.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0))?;
        let dot = Rectangle {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        c.poly_fill_rectangle(pixmap, gc, &[dot])?;
        c.create_cursor(cursor, pixmap, pixmap, 0, 0, 0, 0, 0, 0, 0, 0)?;
        c.free_gc(gc)?;
        c.free_pixmap(pixmap)?;
        Ok(cursor)
    }

    /// Black behind a video.
    pub fn black(&self, win: Window) -> Res<()> {
        let aux = ChangeWindowAttributesAux::new().background_pixel(self.pixel(0));
        self.conn.change_window_attributes(win, &aux)?;
        self.conn.clear_area(false, win, 0, 0, 0, 0)?;
        Ok(())
    }

    /// Wait until the server has done everything asked so far.
    pub fn sync(&self) -> Res<()> {
        self.conn.get_input_focus()?.reply()?;
        Ok(())
    }

    pub fn set_title(&self, title: &str) -> Res<()> {
        self.name(self.win, title)
    }

    fn name(&self, win: Window, title: &str) -> Res<()> {
        let c = &self.conn;
        c.change_property8(
            PropMode::REPLACE,
            win,
            self.a._NET_WM_NAME,
            self.a.UTF8_STRING,
            title.as_bytes(),
        )?;
        c.change_property8(
            PropMode::REPLACE,
            win,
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

    /// Send part of a picture `width` pixels wide to a window.
    pub fn put(&self, win: Window, px: &[u32], width: i32, r: Rect) -> Res<()> {
        let stride = (r.w as usize * self.bytes).div_ceil(4) * 4;
        // Stay below the 256 KiB core request limit.
        let max_rows = (65536 / stride).max(1) as i32;
        let mut y = r.y;
        while y < r.y + r.h {
            let rows = max_rows.min(r.y + r.h - y);
            let mut buf = Vec::with_capacity(stride * rows as usize);
            for j in y..y + rows {
                let i = (j * width + r.x) as usize;
                for &p in &px[i..i + r.w as usize] {
                    let v = self.pixel(p).to_le_bytes();
                    buf.extend_from_slice(&v[..self.bytes]);
                }
                buf.resize(buf.len().div_ceil(4) * 4, 0);
            }
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                win,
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
