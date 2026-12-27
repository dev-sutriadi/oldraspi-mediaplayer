//! The small window that asks for a YouTube link and shows the download.

use crate::draw::{Canvas, Fonts, Rect, DARK, FACE, HILITE, LIGHT, SHADOW};
use crate::tr::tr;
use crate::x::{Res, X};
use crate::youtube::{address, Download, Update};
use ruztpi_field::{clipboard, TextField};
use std::path::PathBuf;
use x11rb::protocol::xproto::Window;

pub const W: i32 = 420;
pub const H: i32 = 118;
const ERROR: u32 = 0xb8143c;
const FIELD: Rect = Rect {
    x: 10,
    y: 28,
    w: W - 20,
    h: 24,
};
const OK: Rect = Rect {
    x: W - 208,
    y: H - 34,
    w: 118,
    h: 25,
};
const CANCEL: Rect = Rect {
    x: W - 80,
    y: H - 34,
    w: 70,
    h: 25,
};

pub enum Action {
    Stay,
    Close,
    Download(String),
}

pub struct YtBox {
    pub win: Window,
    /// The picture on the screen, to send only changes.
    pub shown: Vec<u32>,
    text: TextField,
    job: Option<Download>,
    status: String,
    failed: bool,
}

impl YtBox {
    pub fn new(win: Window) -> Self {
        let mut text = TextField::default();
        // A link that was just copied is what the user wants.
        if let Some(url) = address(&clipboard::paste()) {
            text.set(url);
        }
        YtBox {
            win,
            shown: Vec::new(),
            text,
            job: None,
            status: String::new(),
            failed: false,
        }
    }

    fn fail(&mut self, why: String) {
        self.job = None;
        self.status = why;
        self.failed = true;
    }

    fn submit(&mut self) -> Action {
        if self.job.is_some() {
            return Action::Stay;
        }
        match address(self.text.text()) {
            Some(url) => Action::Download(url),
            None => {
                self.fail(tr("Ini bukan tautan YouTube", "This is not a YouTube link").into());
                Action::Stay
            }
        }
    }

    pub fn started(&mut self, job: Result<Download, String>) {
        match job {
            Ok(j) => {
                self.job = Some(j);
                self.failed = false;
                self.status = tr(
                    "Mencari video... (bisa sekitar 1 menit)",
                    "Looking up the video... (may take a minute)",
                )
                .into();
            }
            Err(e) => self.fail(e),
        }
    }

    /// The finished file, once.
    pub fn poll(&mut self) -> Option<PathBuf> {
        match self.job.as_mut()?.poll()? {
            Update::Status(s) => self.status = s,
            Update::Done(file) => {
                self.job = None;
                return Some(file);
            }
            Update::Failed(why) => self.fail(why),
        }
        None
    }

    pub fn key(&mut self, symbol: u32, ctrl: bool, shift: bool) -> Action {
        match symbol {
            0xff1b => Action::Close,
            0xff0d | 0xff8d => self.submit(),
            _ => {
                if self.job.is_none() {
                    self.text.key(symbol, ctrl, shift);
                }
                Action::Stay
            }
        }
    }

    pub fn click(&mut self, button: u8, x: i32, y: i32) -> Action {
        if button == 1 && CANCEL.contains(x, y) {
            return Action::Close;
        }
        if button == 1 && OK.contains(x, y) {
            return self.submit();
        }
        // The right or middle button on the box pastes over what is there.
        if (button == 2 || button == 3) && FIELD.contains(x, y) && self.job.is_none() {
            self.text.select_all();
            self.text.paste(&clipboard::paste());
        }
        Action::Stay
    }

    pub fn draw(&mut self, x: &X, f: &mut Fonts) -> Res<()> {
        let mut c = Canvas::new(W, H);
        c.fill(Rect::new(0, 0, W, H), FACE);
        f.text(
            &mut c,
            10,
            8,
            tr(
                "Tautan YouTube (Ctrl+V untuk menempel):",
                "YouTube link (Ctrl+V to paste):",
            ),
            false,
            DARK,
        );
        c.field(FIELD, LIGHT);
        // Keep the cursor in view: drop characters from the left until it fits.
        let (s, cursor) = (self.text.text(), self.text.cursor());
        let room = FIELD.w - 12;
        let mut start = 0;
        while start < cursor && f.width(&s[start..cursor], false) > room {
            start += s[start..].chars().next().map_or(1, char::len_utf8);
        }
        let shown = f.fit(&s[start..], false, room);
        let (a, b) = self.text.selection();
        if a != b {
            let at = |f: &mut Fonts, i: usize| f.width(&s[start..i.max(start)], false).min(room);
            let (left, right) = (at(f, a), at(f, b));
            c.fill(
                Rect::new(FIELD.x + 6 + left, FIELD.y + 3, right - left, FIELD.h - 6),
                HILITE,
            );
        }
        f.text(&mut c, FIELD.x + 6, FIELD.y + 5, &shown, false, DARK);
        if a != b {
            // The selected part again, light on the highlight.
            let before = &s[start..a.max(start)];
            let part = f.fit(&s[a.max(start)..b.max(start)], false, room);
            let px = FIELD.x + 6 + f.width(before, false);
            f.text(&mut c, px, FIELD.y + 5, &part, false, LIGHT);
        } else if self.job.is_none() {
            let px = FIELD.x + 6 + f.width(&s[start..cursor], false);
            c.fill(Rect::new(px, FIELD.y + 4, 1, FIELD.h - 8), DARK);
        }
        let color = if self.failed { ERROR } else { DARK };
        let status = f.fit(&self.status, false, W - 20);
        f.text(&mut c, 10, FIELD.y + FIELD.h + 8, &status, false, color);
        for (r, label, enabled) in [
            (
                OK,
                tr("Unduh & putar", "Download & play"),
                self.job.is_none(),
            ),
            (CANCEL, tr("Batal", "Cancel"), true),
        ] {
            c.raised(r);
            let w = f.width(label, false);
            let color = if enabled { DARK } else { SHADOW };
            f.text(&mut c, r.x + (r.w - w) / 2, r.y + 5, label, false, color);
        }
        if self.shown != c.px {
            x.put(self.win, &c.px, W, Rect::new(0, 0, W, H))?;
            self.shown = c.px;
        }
        Ok(())
    }
}
