//! The window that searches YouTube or takes a link, and shows the download.

use crate::draw::{Canvas, Fonts, Rect, DARK, FACE, HILITE, LIGHT, SHADOW};
use crate::tr::tr;
use crate::x::{Res, X};
use crate::youtube::{address, Hit, Job, Update, RESULTS};
use ruztpi_field::{clipboard, TextField};
use std::path::PathBuf;
use x11rb::protocol::xproto::Window;

pub const W: i32 = 520;
pub const H: i32 = 396;
/// Two lines per result: the title, then the channel and length.
const ROW: i32 = 34;
const LIST: Rect = Rect {
    x: 10,
    y: 80,
    w: W - 20,
    h: ROW * RESULTS as i32 + 4,
};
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
    Search(String),
    Download(String),
}

/// The last search, kept while the window is closed.
#[derive(Default)]
pub struct Found {
    pub query: String,
    pub hits: Vec<Hit>,
}

pub struct YtBox {
    pub win: Window,
    /// The picture on the screen, to send only changes.
    pub shown: Vec<u32>,
    text: TextField,
    pub found: Found,
    /// The chosen result; typing clears it, so that Enter searches again.
    sel: Option<usize>,
    job: Option<Job>,
    status: String,
    failed: bool,
}

impl YtBox {
    pub fn new(win: Window, found: Found) -> Self {
        let mut text = TextField::default();
        // A link that was just copied is what the user wants; else the last search.
        match address(&clipboard::paste()) {
            Some(url) => text.set(url),
            None => text.set(found.query.clone()),
        }
        let sel = (text.text() == found.query && !found.hits.is_empty()).then_some(0);
        YtBox {
            win,
            shown: Vec::new(),
            text,
            found,
            sel,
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
        if let Some(hit) = self.sel.and_then(|i| self.found.hits.get(i)) {
            return Action::Download(hit.url());
        }
        let text = self.text.text().trim();
        match address(text) {
            Some(url) => Action::Download(url),
            None if text.is_empty() => Action::Stay,
            None => Action::Search(text.into()),
        }
    }

    /// What the main button does now.
    fn label(&self) -> &'static str {
        if self.sel.is_some() || address(self.text.text()).is_some() {
            tr("Unduh & putar", "Download & play")
        } else {
            tr("Cari", "Search")
        }
    }

    pub fn started(&mut self, job: Result<Job, String>, status: &str) {
        match job {
            Ok(j) => {
                self.job = Some(j);
                self.failed = false;
                self.status = status.into();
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
            Update::Found(hits) => {
                self.job = None;
                self.status = if hits.is_empty() {
                    tr("Tidak ada video yang cocok", "No videos found").into()
                } else {
                    tr(
                        "Pilih video, lalu Enter atau klik sekali lagi",
                        "Choose a video, then press Enter or click it again",
                    )
                    .into()
                };
                self.sel = (!hits.is_empty()).then_some(0);
                self.found.hits = hits;
            }
            Update::Failed(why) => self.fail(why),
        }
        None
    }

    pub fn key(&mut self, symbol: u32, ctrl: bool, shift: bool) -> Action {
        match symbol {
            0xff1b => Action::Close,
            0xff0d | 0xff8d => self.submit(),
            0xff52 | 0xff54 => {
                let last = self.found.hits.len().checked_sub(1);
                if let (Some(last), None) = (last, &self.job) {
                    self.sel = Some(match (self.sel, symbol) {
                        (None, _) => 0,
                        (Some(i), 0xff52) => i.saturating_sub(1),
                        (Some(i), _) => (i + 1).min(last),
                    });
                }
                Action::Stay
            }
            _ => {
                if self.job.is_none() {
                    let before = self.text.text().to_string();
                    self.text.key(symbol, ctrl, shift);
                    if self.text.text() != before {
                        self.sel = None;
                    }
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
            self.sel = None;
        }
        if button == 1 && LIST.contains(x, y) && self.job.is_none() {
            let i = ((y - LIST.y - 2) / ROW).max(0) as usize;
            if i < self.found.hits.len() {
                if self.sel == Some(i) {
                    return self.submit();
                }
                self.sel = Some(i);
            }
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
                "Ketik kata kunci atau tempel tautan (Ctrl+V), lalu Enter:",
                "Type words or paste a link (Ctrl+V), then press Enter:",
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
        c.field(LIST, LIGHT);
        for (i, hit) in self.found.hits.iter().take(RESULTS).enumerate() {
            let y = LIST.y + 2 + i as i32 * ROW;
            let chosen = self.sel == Some(i);
            if chosen {
                c.fill(Rect::new(LIST.x + 2, y, LIST.w - 4, ROW), HILITE);
            }
            let (first, second) = if chosen {
                (LIGHT, LIGHT)
            } else {
                (DARK, SHADOW)
            };
            let title = f.fit(&hit.title, false, LIST.w - 16);
            f.text(&mut c, LIST.x + 8, y + 2, &title, false, first);
            let about = format!("{}   {}", hit.length, hit.channel);
            let about = f.fit(about.trim(), false, LIST.w - 16);
            f.text(&mut c, LIST.x + 8, y + 17, &about, false, second);
        }
        for (r, label, enabled) in [
            (OK, self.label(), self.job.is_none()),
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
