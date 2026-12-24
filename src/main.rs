//! Ruztpi Player: MP3 and Ogg Vorbis for Raspberry Pi 1.

mod audio;
mod dec;
mod draw;
mod ipc;
mod list;
mod ruztpi;
mod tags;
mod tr;
mod x;

use audio::Track;
use draw::{Canvas, Fonts, Rect, DARK, FACE, HILITE, LIGHT, SHADOW};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use tr::tr;
use x::{Res, X};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ButtonPressEvent, ConnectionExt, KeyPressEvent};
use x11rb::protocol::Event;

const W: i32 = 380;
const H: i32 = 362;
const BERRY: u32 = 0x5a1030;
const ERROR: u32 = 0xb8143c;

const INFO: Rect = Rect {
    x: 8,
    y: 8,
    w: W - 16,
    h: 54,
};
const SEEK: Rect = Rect {
    x: 8,
    y: 68,
    w: W - 16,
    h: 16,
};
const BUTTONS_Y: i32 = 90;
const VOLUME: Rect = Rect {
    x: 284,
    y: BUTTONS_Y + 5,
    w: 88,
    h: 16,
};
const LIST: Rect = Rect {
    x: 8,
    y: 124,
    w: W - 16,
    h: 200,
};
const BAR_Y: i32 = 330;
const ROW_H: i32 = 17;
const ROWS: usize = ((LIST.h - 4) / ROW_H) as usize;
const SCROLL_W: i32 = 14;

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Prev,
    Play,
    Stop,
    Next,
    Open,
    Shuffle,
    Repeat,
    Remove,
    Clear,
}

fn buttons(browsing: bool) -> [(Button, Rect, &'static str); 9] {
    let transport = |i: i32| Rect::new(8 + i * 36, BUTTONS_Y, 34, 26);
    let bar = |x: i32, w: i32| Rect::new(x, BAR_Y, w, 25);
    [
        (Button::Prev, transport(0), ""),
        (Button::Play, transport(1), ""),
        (Button::Stop, transport(2), ""),
        (Button::Next, transport(3), ""),
        (
            Button::Open,
            bar(8, 70),
            if browsing {
                tr("Selesai", "Done")
            } else {
                tr("Buka...", "Open...")
            },
        ),
        (Button::Shuffle, bar(154, 52), tr("Acak", "Shuffle")),
        (Button::Repeat, bar(208, 52), tr("Ulang", "Repeat")),
        (
            Button::Remove,
            bar(262, 56),
            if browsing {
                tr("Semua", "All")
            } else {
                tr("Hapus", "Remove")
            },
        ),
        (Button::Clear, bar(320, 52), tr("Kosong", "Clear")),
    ]
}

/// The folder browser shown in place of the list.
struct Browser {
    dir: PathBuf,
    /// Entries with a flag for folders; the first one leads up.
    items: Vec<(PathBuf, bool)>,
    sel: usize,
    top: usize,
}

impl Browser {
    fn open(dir: PathBuf) -> Self {
        let (dirs, songs) = list::entries(&dir).unwrap_or_default();
        let up = dir.parent().map(|p| (p.to_path_buf(), true));
        let items = up
            .into_iter()
            .chain(dirs.into_iter().map(|p| (p, true)))
            .chain(songs.into_iter().map(|p| (p, false)))
            .collect();
        Browser {
            dir,
            items,
            sel: 0,
            top: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Seek,
    Volume,
    Scroll,
}

struct App {
    x: X,
    f: Fonts,
    canvas: Canvas,
    shown: Vec<u32>,
    songs: Vec<PathBuf>,
    current: usize,
    sel: usize,
    top: usize,
    track: Option<Track>,
    tags: tags::Tags,
    status: String,
    volume: Arc<AtomicU32>,
    shuffle: bool,
    repeat: bool,
    browser: Option<Browser>,
    dir: PathBuf,
    drag: Drag,
    seek_to: u64,
    pressed: Option<Button>,
    last_click: (u32, usize),
    keys: (u8, u8, Vec<u32>),
    failures: usize,
    random: u64,
    quit: bool,
}

fn config_file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rplay.conf"))
}

fn time(seconds: u64) -> String {
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

impl App {
    fn new() -> Res<Self> {
        let f = Fonts::load()?;
        let x = X::open(W, H, "Ruztpi Player", &ruztpi::net_wm_icon())?;
        let s = x.conn.setup();
        let (min, max) = (s.min_keycode, s.max_keycode);
        let map = x.conn.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let keys = (min, map.keysyms_per_keycode, map.keysyms);
        let seed = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(1, |d| d.as_nanos() as u64);
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let music = ["Music", "Musik"]
            .iter()
            .map(|d| home.join(d))
            .find(|d| d.is_dir());
        let mut app = App {
            x,
            f,
            canvas: Canvas::new(W, H),
            shown: Vec::new(),
            songs: Vec::new(),
            current: 0,
            sel: 0,
            top: 0,
            track: None,
            tags: Default::default(),
            status: String::new(),
            volume: Arc::new(AtomicU32::new(80)),
            shuffle: false,
            repeat: false,
            browser: None,
            dir: music.unwrap_or(home),
            drag: Drag::None,
            seek_to: 0,
            pressed: None,
            last_click: (0, usize::MAX),
            keys,
            failures: 0,
            random: seed | 1,
            quit: false,
        };
        app.load_config();
        Ok(app)
    }

    fn load_config(&mut self) {
        let Some(text) = config_file().and_then(|p| std::fs::read_to_string(p).ok()) else {
            return;
        };
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            match k {
                "volume" => self.volume.store(v.parse().unwrap_or(80).min(100), Relaxed),
                "shuffle" => self.shuffle = v == "1",
                "repeat" => self.repeat = v == "1",
                "dir" if Path::new(v).is_dir() => self.dir = v.into(),
                _ => {}
            }
        }
    }

    fn save_config(&self) {
        let Some(path) = config_file() else { return };
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let text = format!(
            "volume={}\nshuffle={}\nrepeat={}\ndir={}\n",
            self.volume.load(Relaxed),
            self.shuffle as u8,
            self.repeat as u8,
            self.dir.display()
        );
        // Settings are a convenience; a read-only home is not an error.
        let _ = std::fs::write(path, text);
    }

    /// Add files and folders, and start the first new song.
    fn add(&mut self, paths: &[PathBuf]) -> Res<()> {
        let first = self.songs.len();
        for p in paths {
            let p = std::path::absolute(p).unwrap_or_else(|_| p.clone());
            // Songs given by name are tried even with an unusual extension.
            if p.is_file() && !list::is_audio(&p) {
                self.songs.push(p);
            } else {
                list::collect(&p, &mut self.songs, 0);
            }
        }
        if self.songs.len() > first {
            self.play(first)?;
        }
        Ok(())
    }

    fn play(&mut self, i: usize) -> Res<()> {
        self.track = None;
        let Some(path) = self.songs.get(i).cloned() else {
            return Ok(());
        };
        self.current = i;
        self.sel = i;
        self.reveal();
        match Track::start(path.clone(), self.volume.clone()) {
            Ok(t) => {
                self.tags = if list::is_ogg(&path) {
                    tags::from_comments(&t.comments)
                } else {
                    tags::id3(&path)
                };
                self.status.clear();
                self.track = Some(t);
            }
            Err(e) => {
                self.tags = Default::default();
                self.status = e;
            }
        }
        if self.tags.title.is_empty() {
            self.tags.title = list::name(&path);
        }
        self.x
            .set_title(&format!("{} - Ruztpi Player", self.tags.title))?;
        if self.track.is_none() {
            self.skip_broken()?;
        }
        Ok(())
    }

    /// Go past a file that cannot be played, but not around the list forever.
    fn skip_broken(&mut self) -> Res<()> {
        self.failures += 1;
        if self.failures < 5.min(self.songs.len()) && self.current + 1 < self.songs.len() {
            let status = format!("{}: {}", self.tags.title, self.status);
            self.play(self.current + 1)?;
            self.status = status;
        }
        Ok(())
    }

    fn random(&mut self) -> u64 {
        // xorshift: good enough to shuffle songs.
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random
    }

    fn advance(&mut self, forced: bool) -> Res<()> {
        let r = self.random();
        match list::next(
            self.songs.len(),
            self.current,
            self.shuffle,
            self.repeat,
            forced,
            r,
        ) {
            Some(i) => self.play(i),
            None => {
                self.track = None;
                Ok(())
            }
        }
    }

    fn previous(&mut self) -> Res<()> {
        // Early in a song "previous" means the song before; later, the start of this one.
        if let Some(t) = &self.track {
            if t.pos() > 3 * t.rate as u64 {
                t.seek(0);
                return Ok(());
            }
        }
        let n = self.songs.len();
        if n > 0 {
            self.play((self.current + n - 1) % n)?;
        }
        Ok(())
    }

    fn toggle(&mut self) -> Res<()> {
        match &self.track {
            Some(t) => t.set_paused(!t.paused()),
            None => {
                self.failures = 0;
                self.play(self.sel)?;
            }
        }
        Ok(())
    }

    fn skip_seconds(&mut self, s: i64) {
        if let Some(t) = &self.track {
            let to = t.pos() as i64 + s * t.rate as i64;
            t.seek(to.max(0) as u64);
        }
    }

    fn change_volume(&mut self, by: i32) {
        let v = (self.volume.load(Relaxed) as i32 + by).clamp(0, 100);
        self.volume.store(v as u32, Relaxed);
    }

    fn count(&self) -> usize {
        self.browser
            .as_ref()
            .map_or(self.songs.len(), |b| b.items.len())
    }

    fn cursor(&mut self) -> (&mut usize, &mut usize) {
        match &mut self.browser {
            Some(b) => (&mut b.sel, &mut b.top),
            None => (&mut self.sel, &mut self.top),
        }
    }

    /// Scroll so that the selected row is visible.
    fn reveal(&mut self) {
        let n = self.count();
        let (sel, top) = self.cursor();
        *sel = (*sel).min(n.saturating_sub(1));
        *top = (*top)
            .min(*sel)
            .max((*sel + 1).saturating_sub(ROWS))
            .min(n.saturating_sub(ROWS));
    }

    fn move_sel(&mut self, by: isize) {
        let n = self.count();
        let (sel, _) = self.cursor();
        *sel = (*sel as isize + by).clamp(0, n.saturating_sub(1) as isize) as usize;
        self.reveal();
    }

    fn scroll(&mut self, by: isize) {
        let max = self.count().saturating_sub(ROWS) as isize;
        let (_, top) = self.cursor();
        *top = (*top as isize + by).clamp(0, max) as usize;
    }

    /// Open the selected row: play a song, or enter a folder.
    fn activate(&mut self) -> Res<()> {
        let Some(b) = &self.browser else {
            self.failures = 0;
            return self.play(self.sel);
        };
        let Some((path, is_dir)) = b.items.get(b.sel).cloned() else {
            return Ok(());
        };
        if is_dir {
            let from = b.dir.clone();
            let mut next = Browser::open(path);
            next.sel = next.items.iter().position(|i| i.0 == from).unwrap_or(0);
            self.browser = Some(next);
            self.reveal();
            return Ok(());
        }
        // A song chosen here joins the list together with the rest of its folder.
        self.dir = b.dir.clone();
        let songs: Vec<PathBuf> = b
            .items
            .iter()
            .filter(|i| !i.1)
            .map(|i| i.0.clone())
            .collect();
        let i = songs.iter().position(|s| *s == path).unwrap_or(0);
        self.browser = None;
        self.songs = songs;
        self.failures = 0;
        self.play(i)
    }

    fn press(&mut self, b: Button) -> Res<()> {
        self.failures = 0;
        match b {
            Button::Prev => self.previous()?,
            Button::Play => self.toggle()?,
            Button::Stop => self.track = None,
            Button::Next => self.advance(true)?,
            Button::Open => {
                self.browser = match self.browser.take() {
                    Some(b) => {
                        self.dir = b.dir;
                        None
                    }
                    None => Some(Browser::open(self.dir.clone())),
                };
                self.reveal();
            }
            Button::Shuffle => self.shuffle = !self.shuffle,
            Button::Repeat => self.repeat = !self.repeat,
            // In the browser this adds the whole folder, with its subfolders.
            Button::Remove => match self.browser.take() {
                Some(b) => {
                    self.dir = b.dir.clone();
                    self.add(&[b.dir])?;
                }
                None if self.sel < self.songs.len() => {
                    self.songs.remove(self.sel);
                    if self.sel == self.current {
                        self.track = None;
                    } else if self.sel < self.current {
                        self.current -= 1;
                    }
                    self.reveal();
                }
                None => {}
            },
            Button::Clear => {
                if self.browser.is_none() {
                    self.track = None;
                    self.songs.clear();
                    (self.sel, self.top, self.current) = (0, 0, 0);
                    self.status.clear();
                    self.x.set_title("Ruztpi Player")?;
                }
            }
        }
        Ok(())
    }

    fn key(&mut self, e: KeyPressEvent) -> Res<()> {
        let (min, per, syms) = &self.keys;
        let sym = syms
            .get((e.detail - min) as usize * *per as usize)
            .copied()
            .unwrap_or(0);
        const CONTROL: u16 = 4;
        let ctrl = u16::from(e.state) & CONTROL != 0;
        match (sym, char::from_u32(sym)) {
            (0xff1b, _) if self.browser.is_some() => self.press(Button::Open)?,
            (0xff0d | 0xff8d, _) => self.activate()?,
            (0xff52, _) => self.move_sel(-1),
            (0xff54, _) => self.move_sel(1),
            (0xff55, _) => self.move_sel(-(ROWS as isize)),
            (0xff56, _) => self.move_sel(ROWS as isize),
            (0xff50, _) => self.move_sel(isize::MIN / 2),
            (0xff57, _) => self.move_sel(isize::MAX / 2),
            (0xff51, _) => self.skip_seconds(-10),
            (0xff53, _) => self.skip_seconds(10),
            (0xffff, _) if self.browser.is_none() => self.press(Button::Remove)?,
            // Backspace goes up in the browser.
            (0xff08, _) => {
                if let Some(b) = &mut self.browser {
                    if b.items
                        .first()
                        .is_some_and(|i| i.1 && b.dir.starts_with(&i.0))
                    {
                        b.sel = 0;
                        self.activate()?;
                    }
                }
            }
            (_, Some('q')) if ctrl => self.quit = true,
            (_, Some(' ')) => self.press(Button::Play)?,
            (_, Some('n')) => self.press(Button::Next)?,
            (_, Some('p')) => self.press(Button::Prev)?,
            (_, Some('s')) => self.press(Button::Stop)?,
            (_, Some('o')) => self.press(Button::Open)?,
            (_, Some('a')) => self.press(Button::Shuffle)?,
            (_, Some('r')) => self.press(Button::Repeat)?,
            (_, Some('=' | '+')) | (0xffab, _) => self.change_volume(5),
            (_, Some('-')) | (0xffad, _) => self.change_volume(-5),
            _ => {}
        }
        Ok(())
    }

    fn drag_to(&mut self, px: i32, py: i32) {
        let along = |r: Rect| ((px - r.x - 4).clamp(0, r.w - 8) as u64, (r.w - 8) as u64);
        match self.drag {
            Drag::Seek => {
                if let Some(t) = &self.track {
                    let (a, b) = along(SEEK);
                    self.seek_to = t.frames * a / b;
                }
            }
            Drag::Volume => {
                let (a, b) = along(VOLUME);
                self.volume.store((a * 100 / b) as u32, Relaxed);
            }
            Drag::Scroll => {
                let max = self.count().saturating_sub(ROWS) as i32;
                let y = (py - LIST.y - 2).clamp(0, LIST.h - 4);
                let top = (y * (max + 1) / (LIST.h - 4)).min(max) as usize;
                *self.cursor().1 = top;
            }
            Drag::None => {}
        }
    }

    fn button_press(&mut self, e: ButtonPressEvent) -> Res<()> {
        let (px, py) = (e.event_x as i32, e.event_y as i32);
        match e.detail {
            4 | 5 => {
                let up = e.detail == 4;
                if LIST.contains(px, py) {
                    self.scroll(if up { -3 } else { 3 });
                } else if SEEK.contains(px, py) {
                    self.skip_seconds(if up { 5 } else { -5 });
                } else {
                    self.change_volume(if up { 5 } else { -5 });
                }
            }
            1 => {
                if let Some(b) = buttons(self.browser.is_some())
                    .iter()
                    .find(|b| b.1.contains(px, py))
                {
                    self.pressed = Some(b.0);
                } else if SEEK.contains(px, py) && self.track.as_ref().is_some_and(|t| t.frames > 0)
                {
                    self.drag = Drag::Seek;
                } else if VOLUME.contains(px, py) {
                    self.drag = Drag::Volume;
                } else if LIST.contains(px, py) {
                    if px >= LIST.x + LIST.w - SCROLL_W - 2 && self.count() > ROWS {
                        self.drag = Drag::Scroll;
                    } else {
                        let row = ((py - LIST.y - 2) / ROW_H).clamp(0, ROWS as i32 - 1) as usize;
                        let n = self.count();
                        let (sel, top) = self.cursor();
                        let i = *top + row;
                        if i < n {
                            *sel = i;
                            let double = self.last_click.1 == i
                                && e.time.wrapping_sub(self.last_click.0) < 500;
                            self.last_click = (e.time, i);
                            // Folders open on the first click.
                            let folder = self.browser.as_ref().is_some_and(|b| b.items[i].1);
                            if double || folder {
                                self.last_click = (0, usize::MAX);
                                self.activate()?;
                            }
                        }
                    }
                }
                self.drag_to(px, py);
            }
            _ => {}
        }
        Ok(())
    }

    fn button_release(&mut self, e: ButtonPressEvent) -> Res<()> {
        if e.detail != 1 {
            return Ok(());
        }
        if self.drag == Drag::Seek {
            if let Some(t) = &self.track {
                t.seek(self.seek_to);
            }
        }
        self.drag = Drag::None;
        if let Some(p) = self.pressed.take() {
            let (px, py) = (e.event_x as i32, e.event_y as i32);
            if buttons(self.browser.is_some())
                .iter()
                .any(|b| b.0 == p && b.1.contains(px, py))
            {
                self.press(p)?;
            }
        }
        Ok(())
    }

    fn event(&mut self, ev: Event) -> Res<()> {
        match ev {
            Event::Expose(_) => self.shown.clear(),
            Event::KeyPress(e) => self.key(e)?,
            Event::ButtonPress(e) => self.button_press(e)?,
            Event::ButtonRelease(e) => self.button_release(e)?,
            Event::MotionNotify(e) => self.drag_to(e.event_x as i32, e.event_y as i32),
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                self.quit = true
            }
            _ => {}
        }
        Ok(())
    }

    /// Follow the playback thread.
    fn tick(&mut self) -> Res<()> {
        let Some(t) = &self.track else { return Ok(()) };
        if t.pos() > t.rate as u64 {
            self.failures = 0;
        }
        if !t.done() {
            return Ok(());
        }
        match t.error() {
            // The sound device failed; the next song would fail the same way.
            Some(e) => {
                self.status = e;
                self.track = None;
                Ok(())
            }
            None => self.advance(false),
        }
    }

    fn glyph(c: &mut Canvas, b: Button, r: Rect, playing: bool) {
        let (cx, cy) = (r.x + r.w / 2, r.y + r.h / 2);
        // A triangle 10 pixels high, pointing right (1) or left (-1).
        let triangle = |c: &mut Canvas, x: i32, dir: i32| {
            for i in 0..6 {
                c.fill(Rect::new(x + i * dir, cy - 5 + i, 1, 11 - 2 * i), DARK);
            }
        };
        match b {
            Button::Play if playing => {
                c.fill(Rect::new(cx - 4, cy - 5, 3, 11), DARK);
                c.fill(Rect::new(cx + 2, cy - 5, 3, 11), DARK);
            }
            Button::Play => triangle(c, cx - 2, 1),
            Button::Stop => c.fill(Rect::new(cx - 4, cy - 4, 9, 9), DARK),
            Button::Next => {
                triangle(c, cx - 5, 1);
                c.fill(Rect::new(cx + 3, cy - 5, 2, 11), DARK);
            }
            Button::Prev => {
                triangle(c, cx + 5, -1);
                c.fill(Rect::new(cx - 4, cy - 5, 2, 11), DARK);
            }
            _ => {}
        }
    }

    fn slider(c: &mut Canvas, r: Rect, value: u64, max: u64) {
        let groove = Rect::new(r.x, r.y + r.h / 2 - 2, r.w, 5);
        c.field(groove, LIGHT);
        if max == 0 {
            return;
        }
        let x = r.x + (value.min(max) * (r.w - 8) as u64 / max) as i32;
        c.fill(Rect::new(groove.x + 2, groove.y + 2, x - r.x, 1), HILITE);
        let knob = Rect::new(x, r.y, 8, r.h);
        c.fill(knob, FACE);
        c.raised(knob);
    }

    fn draw(&mut self) -> Res<()> {
        let playing = self.track.as_ref().is_some_and(|t| !t.paused());
        let c = &mut self.canvas;
        let f = &mut self.f;
        c.fill(Rect::new(0, 0, W, H), FACE);

        c.field(INFO, LIGHT);
        let room = INFO.w - 16;
        let (title, artist) = if self.songs.is_empty() {
            (
                "Ruztpi Player",
                tr(
                    "Klik Buka untuk memilih musik",
                    "Click Open to choose music",
                ),
            )
        } else {
            (self.tags.title.as_str(), self.tags.artist.as_str())
        };
        let title = f.fit(title, true, room);
        f.text(c, INFO.x + 8, INFO.y + 5, &title, true, BERRY);
        let (second, color) = if self.status.is_empty() {
            (artist, DARK)
        } else {
            (self.status.as_str(), ERROR)
        };
        let second = f.fit(second, false, room);
        f.text(c, INFO.x + 8, INFO.y + 21, &second, false, color);
        let (mut pos, mut len, mut rate) = (0, 0, 1);
        if let Some(t) = &self.track {
            (pos, len, rate) = (t.pos(), t.frames, t.rate as u64);
            if self.drag == Drag::Seek {
                pos = self.seek_to;
            }
        }
        let clock = format!("{} / {}", time(pos / rate), time(len / rate));
        f.text(c, INFO.x + 8, INFO.y + 37, &clock, false, DARK);
        let state = match &self.track {
            Some(t) if t.paused() => tr("Jeda", "Paused"),
            Some(_) => tr("Memutar", "Playing"),
            None => tr("Berhenti", "Stopped"),
        };
        let w = f.width(state, false);
        f.text(
            c,
            INFO.x + INFO.w - 8 - w,
            INFO.y + 37,
            state,
            false,
            SHADOW,
        );

        Self::slider(c, SEEK, pos, len);
        f.text(c, VOLUME.x - 50, BUTTONS_Y + 6, "Volume", false, DARK);
        Self::slider(c, VOLUME, self.volume.load(Relaxed) as u64, 100);

        for (b, r, label) in buttons(self.browser.is_some()) {
            let on = (b == Button::Shuffle && self.shuffle) || (b == Button::Repeat && self.repeat);
            let down = self.pressed == Some(b) || on;
            c.fill(r, if on { LIGHT } else { FACE });
            if down {
                c.pressed(r);
            } else {
                c.raised(r);
            }
            let d = down as i32;
            let inside = Rect::new(r.x + d, r.y + d, r.w, r.h);
            if label.is_empty() {
                Self::glyph(c, b, inside, playing);
            } else {
                let disabled = self.browser.is_some() && b == Button::Clear;
                let w = f.width(label, false);
                let color = if disabled { SHADOW } else { DARK };
                f.text(
                    c,
                    inside.x + (r.w - w) / 2,
                    inside.y + 5,
                    label,
                    false,
                    color,
                );
            }
        }

        c.field(LIST, LIGHT);
        let count = self
            .browser
            .as_ref()
            .map_or(self.songs.len(), |b| b.items.len());
        let (sel, top) = self
            .browser
            .as_ref()
            .map_or((self.sel, self.top), |b| (b.sel, b.top));
        let bar = if count > ROWS { SCROLL_W } else { 0 };
        let width = LIST.w - 4 - bar;
        for (row, i) in (top..count.min(top + ROWS)).enumerate() {
            let y = LIST.y + 2 + row as i32 * ROW_H;
            let (text, bold) = match &self.browser {
                Some(b) => {
                    let (p, is_dir) = &b.items[i];
                    let text = if i == 0 && *is_dir && b.dir.starts_with(p) {
                        tr("[..] folder di atasnya", "[..] parent folder").to_string()
                    } else if *is_dir {
                        format!("[{}]", list::name(p))
                    } else {
                        list::name(p)
                    };
                    (text, *is_dir)
                }
                None => {
                    let playing = self.track.is_some() && i == self.current;
                    (
                        format!("{}. {}", i + 1, list::name(&self.songs[i])),
                        playing,
                    )
                }
            };
            let color = if i == sel {
                c.fill(Rect::new(LIST.x + 2, y, width, ROW_H), HILITE);
                LIGHT
            } else {
                DARK
            };
            let text = f.fit(&text, bold, width - 8);
            f.text(c, LIST.x + 6, y + 1, &text, bold, color);
        }
        if bar > 0 {
            let track = Rect::new(LIST.x + LIST.w - 2 - bar, LIST.y + 2, bar, LIST.h - 4);
            c.fill(track, 0xe6ebe2);
            let h = (track.h * ROWS as i32 / count as i32).max(16);
            let y = track.y + (track.h - h) * top as i32 / (count - ROWS) as i32;
            let thumb = Rect::new(track.x, y, bar, h);
            c.fill(thumb, FACE);
            c.raised(thumb);
        }

        // Send only the rows that changed.
        let rows = |y: i32| (y * W) as usize..((y + 1) * W) as usize;
        let changed = |y: &i32| self.shown.get(rows(*y)) != Some(&c.px[rows(*y)]);
        if let Some(first) = (0..H).find(changed) {
            let last = (0..H).rev().find(changed).unwrap_or(first);
            self.x.put(c, Rect::new(0, first, W, last - first + 1))?;
            self.shown.clone_from(&c.px);
        }
        self.x.conn.flush()?;
        Ok(())
    }

    fn run(&mut self, files: Vec<PathBuf>) -> Res<()> {
        let socket = ipc::listen();
        self.add(&files)?;
        while !self.quit {
            while let Some(ev) = self.x.conn.poll_for_event()? {
                self.event(ev)?;
            }
            if let Some(files) = socket.as_ref().and_then(ipc::receive) {
                self.x.raise()?;
                self.browser = None;
                self.failures = 0;
                self.add(&files)?;
            }
            self.tick()?;
            self.draw()?;
            // Drawing talks to the server and may have queued events already.
            if let Some(ev) = self.x.conn.poll_for_event()? {
                self.event(ev)?;
                continue;
            }
            let playing = self.track.as_ref().is_some_and(|t| !t.paused());
            let poll = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut fds = vec![poll(self.x.conn.stream().as_raw_fd())];
            fds.extend(socket.as_ref().map(|s| poll(s.as_raw_fd())));
            // Sleep until something happens; while playing, wake to move the clock.
            // SAFETY: `fds` is valid for its length.
            unsafe {
                libc::poll(
                    fds.as_mut_ptr(),
                    fds.len() as libc::nfds_t,
                    if playing { 250 } else { -1 },
                )
            };
        }
        Ok(())
    }
}

fn main() {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if let Some(a) = files.first().and_then(|f| f.to_str()) {
        match a {
            "--version" => return println!("rplay {}", env!("CARGO_PKG_VERSION")),
            "--help" => return println!("usage: rplay [MP3, Ogg files or folders...]"),
            _ => {}
        }
    }
    let absolute: Vec<PathBuf> = files
        .iter()
        .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
        .collect();
    if ipc::send(&absolute) {
        return;
    }
    let result = App::new().and_then(|mut app| {
        let r = app.run(absolute);
        app.save_config();
        ipc::remove();
        r
    });
    if let Err(e) = result {
        eprintln!("rplay: {e}");
        std::process::exit(1);
    }
}
