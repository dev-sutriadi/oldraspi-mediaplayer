//! Ruztpi Player: MP3, Ogg Vorbis and MP4 video for Raspberry Pi 1.

mod audio;
mod dec;
mod draw;
mod enable;
mod gst;
mod ipc;
mod list;
mod mp4;
mod ruztpi;
mod tags;
mod tr;
mod x;
mod youtube;
mod ytbox;

use audio::Track;
use draw::{Canvas, Fonts, Rect, DARK, FACE, HILITE, LIGHT, SHADOW};
use enable::{Enable, Then};
use ruztpi_dialog::{FileDialog, Outcome};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tr::tr;
use x::{Res, X};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ButtonPressEvent, ConnectionExt, KeyPressEvent, ModMask, Window};
use x11rb::protocol::Event;
use ytbox::{Found, YtBox};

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
/// The room for a video that is not full screen: a 360p video fits it exactly.
const VIDEO_W: u32 = 640;
const VIDEO_H: u32 = 360;
/// A portrait video may be this tall, if the screen allows.
const VIDEO_TALL: u32 = 640;

#[derive(Clone, Copy, PartialEq)]
enum Button {
    Prev,
    Play,
    YouTube,
    Stop,
    Next,
    Open,
    Folder,
    Shuffle,
    Repeat,
    Remove,
    Clear,
}

fn buttons() -> [(Button, Rect, &'static str); 11] {
    let transport = |i: i32| Rect::new(8 + i * 36, BUTTONS_Y, 34, 26);
    let bar = |x: i32, w: i32| Rect::new(x, BAR_Y, w, 25);
    [
        (Button::Prev, transport(0), ""),
        (Button::Play, transport(1), ""),
        (Button::Stop, transport(2), ""),
        (Button::Next, transport(3), ""),
        (
            Button::YouTube,
            Rect::new(156, BUTTONS_Y, 72, 26),
            "YouTube",
        ),
        (Button::Open, bar(8, 68), tr("Tambah...", "Add...")),
        (Button::Folder, bar(78, 68), tr("Folder...", "Folder...")),
        (Button::Shuffle, bar(154, 52), tr("Acak", "Shuffle")),
        (Button::Repeat, bar(208, 52), tr("Ulang", "Repeat")),
        (Button::Remove, bar(262, 56), tr("Hapus", "Remove")),
        (Button::Clear, bar(320, 52), tr("Kosong", "Clear")),
    ]
}

/// A playing video and its window.
struct Movie {
    // Dropped first: GStreamer draws into the window.
    player: Option<gst::Video>,
    win: Window,
    /// The window inside `win` with the shape of the video.
    picture: Window,
    size: (u32, u32),
    path: PathBuf,
    info: mp4::Info,
}

/// The shared Open dialog, in its own window.
struct Chooser {
    win: Window,
    files: Box<FileDialog>,
    /// Since when the mouse button is down, to repeat the scroll arrows.
    held: Option<Instant>,
    /// Time and place of the last click.
    click: (u32, i32, i32),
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
    dialog_shown: Vec<u32>,
    songs: Vec<PathBuf>,
    current: usize,
    sel: usize,
    top: usize,
    track: Option<Track>,
    movie: Option<Movie>,
    /// Videos fill the screen; kept from one video to the next.
    fullscreen: bool,
    /// The volume before muting.
    muted: Option<u32>,
    /// When the video was last clicked, to see a double click.
    movie_click: u32,
    youtube: Option<YtBox>,
    enable: Option<Enable>,
    /// The last YouTube search, for the next time the window opens.
    found: Found,
    tags: tags::Tags,
    status: String,
    volume: Arc<AtomicU32>,
    shuffle: bool,
    repeat: bool,
    chooser: Option<Chooser>,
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
        let music = ["Media", "Musik", "Music"]
            .iter()
            .map(|d| home.join(d))
            .find(|d| d.is_dir());
        let mut app = App {
            x,
            f,
            canvas: Canvas::new(W, H),
            shown: Vec::new(),
            dialog_shown: Vec::new(),
            songs: Vec::new(),
            current: 0,
            sel: 0,
            top: 0,
            track: None,
            movie: None,
            fullscreen: false,
            muted: None,
            movie_click: 0,
            youtube: None,
            enable: None,
            found: Found::default(),
            tags: Default::default(),
            status: String::new(),
            volume: Arc::new(AtomicU32::new(80)),
            shuffle: false,
            repeat: false,
            chooser: None,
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
            self.muted.unwrap_or_else(|| self.volume.load(Relaxed)),
            self.shuffle as u8,
            self.repeat as u8,
            self.dir.display()
        );
        // Settings are a convenience; a read-only home is not an error.
        let _ = std::fs::write(path, text);
    }

    /// Add files and folders that are not in the list yet. Returns where the first one is.
    fn add(&mut self, paths: &[PathBuf]) -> Option<usize> {
        let mut found = Vec::new();
        for p in paths {
            let p = std::path::absolute(p).unwrap_or_else(|_| p.clone());
            // Songs given by name are tried even with an unusual extension.
            if p.is_file() && !list::is_media(&p) {
                found.push(p);
            } else {
                list::collect(&p, &mut found, 0);
            }
        }
        let first = found.first().cloned()?;
        list::append(&mut self.songs, found);
        self.songs.iter().position(|s| *s == first)
    }

    /// Songs from the command line, or from a second start: add them and play the first.
    fn open_files(&mut self, paths: &[PathBuf]) -> Res<()> {
        if let Some(i) = self.add(paths) {
            self.failures = 0;
            self.play(i)?;
        }
        Ok(())
    }

    fn choose(&mut self, folder: bool) -> Res<()> {
        let files = if folder {
            FileDialog::folder(&self.dir)
        } else {
            FileDialog::open(&self.dir)
                .multiple()
                .extensions(&["mp3", "ogg", "oga", "mp4", "m4v", "mov"])
                .type_label("MP3, Ogg, MP4")
        };
        let (w, h) = (ruztpi_dialog::WIDTH, ruztpi_dialog::HEIGHT);
        let win = self.x.dialog(w, h, files.title(), &ruztpi::net_wm_icon())?;
        self.chooser = Some(Chooser {
            win,
            files: Box::new(files),
            held: None,
            click: (0, 0, 0),
        });
        Ok(())
    }

    fn close_chooser(&mut self) -> Res<()> {
        if let Some(c) = self.chooser.take() {
            self.x.conn.destroy_window(c.win)?;
        }
        Ok(())
    }

    /// Append the chosen songs or folder. Playing music is not interrupted.
    fn chosen(&mut self, paths: &[PathBuf]) -> Res<()> {
        // The dialog returns either files of one folder, or one folder.
        if let Some(p) = paths.first() {
            let dir = if p.is_dir() {
                Some(p.as_path())
            } else {
                p.parent()
            };
            if let Some(d) = dir {
                self.dir = d.to_path_buf();
            }
        }
        let Some(i) = self.add(paths) else {
            self.status = tr("tidak ada lagu di folder itu", "no songs in that folder").into();
            return Ok(());
        };
        self.sel = i;
        self.reveal();
        if self.track.is_none() {
            self.failures = 0;
            self.play(i)?;
        }
        Ok(())
    }

    fn chooser_event(&mut self, ev: Event) -> Res<()> {
        // The key symbol needs `self.x`, so read it before borrowing the dialog.
        let symbol = match &ev {
            Event::KeyPress(e) => self.symbol(e),
            _ => 0,
        };
        let Some(c) = &mut self.chooser else {
            return Ok(());
        };
        let mut outcome = Outcome::Stay;
        match ev {
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                outcome = Outcome::Cancel
            }
            Event::KeyPress(e) => {
                let ctrl = u16::from(e.state) & u16::from(ModMask::CONTROL | ModMask::M1) != 0;
                outcome = c.files.key(symbol, ctrl);
            }
            Event::ButtonPress(e) => match e.detail {
                1 => {
                    let (x, y) = (e.event_x as i32, e.event_y as i32);
                    let (time, px, py) = c.click;
                    let double =
                        e.time.wrapping_sub(time) < 500 && (x - px).abs() < 5 && (y - py).abs() < 5;
                    c.click = if double { (0, 0, 0) } else { (e.time, x, y) };
                    c.held = Some(Instant::now());
                    let has = |m: ModMask| u16::from(e.state) & u16::from(m) != 0;
                    outcome = c.files.press_with(
                        x,
                        y,
                        double,
                        has(ModMask::CONTROL),
                        has(ModMask::SHIFT),
                    );
                }
                4 | 5 => c.files.wheel(e.detail == 5),
                _ => {}
            },
            Event::ButtonRelease(e) if e.detail == 1 => {
                c.held = None;
                outcome = c.files.release(e.event_x.into(), e.event_y.into());
            }
            Event::MotionNotify(e) => c.files.motion(e.event_x.into(), e.event_y.into()),
            _ => {}
        }
        match outcome {
            Outcome::Stay => {}
            Outcome::Cancel => self.close_chooser()?,
            Outcome::Accept(_) => {
                let paths = c.files.chosen().to_vec();
                self.close_chooser()?;
                self.chosen(&paths)?;
            }
        }
        Ok(())
    }

    fn play(&mut self, i: usize) -> Res<()> {
        self.stop()?;
        let Some(path) = self.songs.get(i).cloned() else {
            return Ok(());
        };
        self.current = i;
        self.sel = i;
        self.reveal();
        if list::is_video(&path) {
            return self.play_video(&path);
        }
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

    fn play_video(&mut self, path: &Path) -> Res<()> {
        self.tags = tags::Tags {
            title: list::name(path),
            artist: "Video".into(),
        };
        self.status.clear();
        let title = format!("{} - Ruztpi Player", self.tags.title);
        self.x.set_title(&title)?;
        if !gst::ready() {
            self.status = tr("Video belum diaktifkan", "Video is not turned on").into();
            return self.ask_enable(Then::Play(self.current));
        }
        let Some(info) = std::fs::File::open(path).ok().and_then(mp4::read) else {
            self.status = tr("berkas video rusak", "damaged video file").into();
            return self.skip_broken();
        };
        if !info.h264 {
            self.status = tr(
                "hanya video H.264 yang didukung",
                "only H.264 video is supported",
            )
            .into();
            return self.skip_broken();
        }
        let (w, h) = info.upright();
        let tall = if h > w {
            let screen = u32::from(self.x.screen_size()?.1);
            // Leave room for the title bar and the taskbar.
            screen.saturating_sub(90).clamp(VIDEO_H, VIDEO_TALL)
        } else {
            VIDEO_H
        };
        let size = mp4::fit((w, h), (VIDEO_W, tall));
        let win = self
            .x
            .dialog(size.0 as i32, size.1 as i32, &title, &ruztpi::net_wm_icon())?;
        self.x.black(win)?;
        let picture = self.x.picture(win, size)?;
        // GStreamer uses its own connection, which must find the window.
        self.x.sync()?;
        let volume = self.volume.load(Relaxed);
        match gst::Video::start(path, &info, picture, size, volume, 0) {
            Ok(player) => {
                self.movie = Some(Movie {
                    player: Some(player),
                    win,
                    picture,
                    size,
                    path: path.to_path_buf(),
                    info,
                });
                if self.fullscreen {
                    self.x.fullscreen(win, true)?;
                }
            }
            Err(e) => {
                self.x.conn.destroy_window(win)?;
                self.status = e;
                self.skip_broken()?;
            }
        }
        Ok(())
    }

    /// The video window is now `room`: give the picture the best size in it. The pipeline
    /// is built again for that size, so that the video chip scales to it exactly.
    fn resize_video(&mut self, room: (u32, u32)) -> Res<()> {
        let volume = self.volume.load(Relaxed);
        let Some(m) = &mut self.movie else {
            return Ok(());
        };
        let size = mp4::fit(m.info.upright(), room);
        self.x.centre(m.picture, size, room)?;
        if size == m.size {
            return Ok(());
        }
        let Some(old) = m.player.take() else {
            return Ok(());
        };
        let (at, paused) = (old.times().0, old.paused());
        // Only one pipeline can use the video chip.
        drop(old);
        m.size = size;
        self.x.sync()?;
        match gst::Video::start(&m.path, &m.info, m.picture, size, volume, at) {
            Ok(mut player) => {
                if paused {
                    player.set_paused(true);
                }
                m.player = Some(player);
            }
            Err(e) => {
                self.stop()?;
                self.status = e;
            }
        }
        Ok(())
    }

    fn stop(&mut self) -> Res<()> {
        self.track = None;
        if let Some(Movie { player, win, .. }) = self.movie.take() {
            drop(player);
            self.x.conn.destroy_window(win)?;
        }
        Ok(())
    }

    fn idle(&self) -> bool {
        self.track.is_none() && self.movie.is_none()
    }

    fn paused(&self) -> bool {
        match (&self.track, &self.movie) {
            (Some(t), _) => t.paused(),
            (_, Some(m)) => m.player.as_ref().is_some_and(gst::Video::paused),
            _ => false,
        }
    }

    /// Position, length and units per second of what is playing.
    fn times(&self) -> (u64, u64, u64) {
        match (&self.track, &self.movie) {
            (Some(t), _) => (t.pos(), t.frames, t.rate as u64),
            (_, Some(m)) => {
                let (pos, len) = m.player.as_ref().map_or((0, 0), gst::Video::times);
                (pos, len, 1000)
            }
            _ => (0, 0, 1),
        }
    }

    fn seek_position(&self, to: u64) {
        if let Some(t) = &self.track {
            t.seek(to);
        }
        if let Some(p) = self.movie.as_ref().and_then(|m| m.player.as_ref()) {
            p.seek(to);
        }
    }

    fn set_volume(&self, v: u32) {
        self.volume.store(v, Relaxed);
        if let Some(p) = self.movie.as_ref().and_then(|m| m.player.as_ref()) {
            p.set_volume(v);
        }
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
            None => self.stop(),
        }
    }

    fn previous(&mut self) -> Res<()> {
        // Early in a song "previous" means the song before; later, the start of this one.
        let (pos, _, rate) = self.times();
        if !self.idle() && pos > 3 * rate {
            self.seek_position(0);
            return Ok(());
        }
        let n = self.songs.len();
        if n > 0 {
            self.play((self.current + n - 1) % n)?;
        }
        Ok(())
    }

    fn toggle(&mut self) -> Res<()> {
        if let Some(t) = &self.track {
            t.set_paused(!t.paused());
        } else if let Some(p) = self.movie.as_mut().and_then(|m| m.player.as_mut()) {
            p.set_paused(!p.paused());
        } else {
            self.failures = 0;
            self.play(self.sel)?;
        }
        Ok(())
    }

    fn skip_seconds(&mut self, s: i64) {
        if !self.idle() {
            let (pos, _, rate) = self.times();
            let to = pos as i64 + s * rate as i64;
            self.seek_position(to.max(0) as u64);
        }
    }

    fn toggle_mute(&mut self) {
        match self.muted.take() {
            Some(v) => self.set_volume(v),
            None => {
                self.muted = Some(self.volume.load(Relaxed));
                self.set_volume(0);
            }
        }
    }

    fn toggle_fullscreen(&mut self) -> Res<()> {
        if let Some(m) = &self.movie {
            self.fullscreen = !self.fullscreen;
            self.x.fullscreen(m.win, self.fullscreen)?;
        }
        Ok(())
    }

    /// Jump to so many tenths of the song or video.
    fn jump(&mut self, tenths: u64) {
        let len = self.times().1;
        if len > 0 {
            self.seek_position(len * tenths / 10);
        }
    }

    fn change_volume(&mut self, by: i32) {
        self.muted = None;
        let v = (self.volume.load(Relaxed) as i32 + by).clamp(0, 100);
        self.set_volume(v as u32);
    }

    /// Scroll so that the selected row is visible.
    fn reveal(&mut self) {
        let n = self.songs.len();
        self.sel = self.sel.min(n.saturating_sub(1));
        self.top = self
            .top
            .min(self.sel)
            .max((self.sel + 1).saturating_sub(ROWS))
            .min(n.saturating_sub(ROWS));
    }

    fn move_sel(&mut self, by: isize) {
        let last = self.songs.len().saturating_sub(1) as isize;
        self.sel = (self.sel as isize).saturating_add(by).clamp(0, last) as usize;
        self.reveal();
    }

    fn scroll(&mut self, by: isize) {
        let max = self.songs.len().saturating_sub(ROWS) as isize;
        self.top = (self.top as isize + by).clamp(0, max) as usize;
    }

    /// Play the selected song.
    fn activate(&mut self) -> Res<()> {
        self.failures = 0;
        self.play(self.sel)
    }

    fn press(&mut self, b: Button) -> Res<()> {
        self.failures = 0;
        match b {
            Button::Prev => self.previous()?,
            Button::Play => self.toggle()?,
            Button::Stop => {
                self.fullscreen = false;
                self.stop()?
            }
            Button::YouTube => self.open_youtube()?,
            Button::Next => self.advance(true)?,
            Button::Open => self.choose(false)?,
            Button::Folder => self.choose(true)?,
            Button::Shuffle => self.shuffle = !self.shuffle,
            Button::Repeat => self.repeat = !self.repeat,
            Button::Remove => {
                if self.sel < self.songs.len() {
                    self.songs.remove(self.sel);
                    if self.sel == self.current {
                        self.stop()?;
                    } else if self.sel < self.current {
                        self.current -= 1;
                    }
                    self.reveal();
                }
            }
            Button::Clear => {
                self.stop()?;
                self.songs.clear();
                (self.sel, self.top, self.current) = (0, 0, 0);
                self.status.clear();
                self.x.set_title("Ruztpi Player")?;
            }
        }
        Ok(())
    }

    /// The key symbol of a press, shifted as typed.
    fn symbol(&self, e: &KeyPressEvent) -> u32 {
        let (min, per, syms) = &self.keys;
        let has = |m: ModMask| u16::from(e.state) & u16::from(m) != 0;
        let at = (e.detail - min) as usize * *per as usize;
        let plain = syms.get(at).copied().unwrap_or(0);
        let shifted = if *per > 1 {
            syms.get(at + 1).copied().unwrap_or(0)
        } else {
            0
        };
        let keypad = (0xff80..=0xffbf).contains(&plain);
        let shift = has(ModMask::SHIFT) != (keypad && has(ModMask::M2));
        let caps = has(ModMask::LOCK) && (0x61..=0x7a).contains(&plain);
        match (shift != caps, shifted) {
            (true, s) if s != 0 => s,
            // Servers may list only the small letter of a key.
            (true, _) if (0x61..=0x7a).contains(&plain) => plain - 0x20,
            _ => plain,
        }
    }

    fn key(&mut self, e: KeyPressEvent) -> Res<()> {
        let sym = self.symbol(&e);
        let ctrl = u16::from(e.state) & u16::from(ModMask::CONTROL) != 0;
        match (sym, char::from_u32(sym).map(|c| c.to_ascii_lowercase())) {
            (0xff0d | 0xff8d, _) => self.activate()?,
            (0xff52, _) => self.move_sel(-1),
            (0xff54, _) => self.move_sel(1),
            (0xff55, _) => self.move_sel(-(ROWS as isize)),
            (0xff56, _) => self.move_sel(ROWS as isize),
            (0xff50, _) => self.move_sel(isize::MIN / 2),
            (0xff57, _) => self.move_sel(isize::MAX / 2),
            (0xff51, _) | (_, Some('j')) => self.skip_seconds(-10),
            (0xff53, _) | (_, Some('l')) => self.skip_seconds(10),
            // F11
            (0xffc8, _) | (_, Some('f')) => self.toggle_fullscreen()?,
            (_, Some('m')) => self.toggle_mute(),
            (_, Some(c @ '0'..='9')) => self.jump(u64::from(c as u8 - b'0')),
            (0xffff, _) => self.press(Button::Remove)?,
            (_, Some('q')) if ctrl => self.quit = true,
            (_, Some(' ' | 'k')) => self.press(Button::Play)?,
            (_, Some('n')) => self.press(Button::Next)?,
            (_, Some('p')) => self.press(Button::Prev)?,
            (_, Some('s')) => self.press(Button::Stop)?,
            (_, Some('y')) => self.press(Button::YouTube)?,
            (_, Some('o')) => self.press(Button::Open)?,
            (_, Some('d')) => self.press(Button::Folder)?,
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
                let (a, b) = along(SEEK);
                self.seek_to = self.times().1 * a / b;
            }
            Drag::Volume => {
                let (a, b) = along(VOLUME);
                self.muted = None;
                self.set_volume((a * 100 / b) as u32);
            }
            Drag::Scroll => {
                let max = self.songs.len().saturating_sub(ROWS) as i32;
                let y = (py - LIST.y - 2).clamp(0, LIST.h - 4);
                self.top = (y * (max + 1) / (LIST.h - 4)).min(max) as usize;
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
                if let Some(b) = buttons().iter().find(|b| b.1.contains(px, py)) {
                    self.pressed = Some(b.0);
                } else if SEEK.contains(px, py) && self.times().1 > 0 {
                    self.drag = Drag::Seek;
                } else if VOLUME.contains(px, py) {
                    self.drag = Drag::Volume;
                } else if LIST.contains(px, py) {
                    if px >= LIST.x + LIST.w - SCROLL_W - 2 && self.songs.len() > ROWS {
                        self.drag = Drag::Scroll;
                    } else {
                        let row = ((py - LIST.y - 2) / ROW_H).clamp(0, ROWS as i32 - 1) as usize;
                        let i = self.top + row;
                        if i < self.songs.len() {
                            self.sel = i;
                            let double = self.last_click.1 == i
                                && e.time.wrapping_sub(self.last_click.0) < 500;
                            self.last_click = (e.time, i);
                            if double {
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
            self.seek_position(self.seek_to);
        }
        self.drag = Drag::None;
        if let Some(p) = self.pressed.take() {
            let (px, py) = (e.event_x as i32, e.event_y as i32);
            if buttons().iter().any(|b| b.0 == p && b.1.contains(px, py)) {
                self.press(p)?;
            }
        }
        Ok(())
    }

    fn event(&mut self, ev: Event) -> Res<()> {
        let window = match &ev {
            Event::Expose(e) => e.window,
            Event::KeyPress(e) => e.event,
            Event::ButtonPress(e) | Event::ButtonRelease(e) => e.event,
            Event::MotionNotify(e) => e.event,
            Event::ClientMessage(e) => e.window,
            Event::ConfigureNotify(e) => e.window,
            _ => return Ok(()),
        };
        if matches!(ev, Event::Expose(_)) {
            // Both windows are drawn again.
            self.shown.clear();
            self.dialog_shown.clear();
            if let Some(y) = &mut self.youtube {
                y.shown.clear();
            }
            if let Some(e) = &mut self.enable {
                e.shown.clear();
            }
            if let Some(p) = self.movie.as_ref().and_then(|m| m.player.as_ref()) {
                p.expose();
            }
            return Ok(());
        }
        if self.chooser.as_ref().is_some_and(|c| c.win == window) {
            return self.chooser_event(ev);
        }
        if self.enable.as_ref().is_some_and(|e| e.win == window) {
            return self.enable_event(ev);
        }
        if self.youtube.as_ref().is_some_and(|y| y.win == window) {
            return self.youtube_event(ev);
        }
        if self.movie.as_ref().is_some_and(|m| m.win == window) {
            return self.movie_event(ev);
        }
        match ev {
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                self.quit = true
            }
            // The open dialog takes the input.
            _ if self.chooser.is_some()
                || self.youtube.is_some()
                || self.enable.is_some()
                || window != self.x.win => {}
            Event::KeyPress(e) => self.key(e)?,
            Event::ButtonPress(e) => self.button_press(e)?,
            Event::ButtonRelease(e) => self.button_release(e)?,
            Event::MotionNotify(e) => self.drag_to(e.event_x as i32, e.event_y as i32),
            _ => {}
        }
        Ok(())
    }

    /// The video window: the keys of the player, a click pauses, closing stops.
    fn movie_event(&mut self, ev: Event) -> Res<()> {
        match ev {
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                self.press(Button::Stop)?
            }
            // The picture follows the size of its window.
            Event::ConfigureNotify(e) => self.resize_video((e.width.into(), e.height.into()))?,
            Event::KeyPress(e) => match self.symbol(&e) {
                // Escape leaves the full screen first, then closes the video.
                0xff1b if self.fullscreen => self.toggle_fullscreen()?,
                0xff1b => self.press(Button::Stop)?,
                // There is no list here: up and down are the volume.
                0xff52 => self.change_volume(5),
                0xff54 => self.change_volume(-5),
                // Page Up and Page Down: a minute on, a minute back.
                0xff55 => self.skip_seconds(60),
                0xff56 => self.skip_seconds(-60),
                0xff50 => self.jump(0),
                _ => self.key(e)?,
            },
            Event::ButtonPress(e) => match e.detail {
                1 => {
                    // The first click of a double click paused, the second plays again.
                    let double = e.time.wrapping_sub(self.movie_click) < 400;
                    self.movie_click = if double { 0 } else { e.time };
                    self.toggle()?;
                    if double {
                        self.toggle_fullscreen()?;
                    }
                }
                4 => self.change_volume(5),
                5 => self.change_volume(-5),
                _ => {}
            },
            _ => {}
        }
        Ok(())
    }

    fn ask_enable(&mut self, then: Then) -> Res<()> {
        if let Some(e) = &mut self.enable {
            if !e.installing() {
                e.then = then;
            }
        } else if self.chooser.is_none() && self.youtube.is_none() {
            let win = self.x.dialog(
                enable::W,
                enable::H,
                Enable::title(),
                &ruztpi::net_wm_icon(),
            )?;
            self.enable = Some(Enable::new(win, then));
        }
        Ok(())
    }

    fn close_enable(&mut self) -> Res<()> {
        if let Some(e) = self.enable.take() {
            self.x.conn.destroy_window(e.win)?;
        }
        Ok(())
    }

    fn enabled(&mut self, outcome: enable::Outcome) -> Res<()> {
        match outcome {
            enable::Outcome::Stay => {}
            // apk cannot be stopped halfway, so its window stays.
            enable::Outcome::Close => self.close_enable()?,
            enable::Outcome::Resize => {
                if let Some(mut e) = self.enable.take() {
                    self.x.conn.destroy_window(e.win)?;
                    let (w, h) = e.size();
                    e.win = self
                        .x
                        .dialog(w, h, Enable::title(), &ruztpi::net_wm_icon())?;
                    e.shown.clear();
                    self.enable = Some(e);
                }
            }
            enable::Outcome::Enabled => {
                let then = self.enable.as_ref().map(|e| e.then);
                self.close_enable()?;
                gst::refresh();
                self.status.clear();
                match then {
                    Some(Then::YouTube) => self.open_youtube()?,
                    Some(Then::Play(i)) => self.play(i)?,
                    None => {}
                }
            }
        }
        Ok(())
    }

    fn enable_event(&mut self, ev: Event) -> Res<()> {
        let Some(mut e) = self.enable.take() else {
            return Ok(());
        };
        let outcome = match ev {
            Event::ClientMessage(m) if m.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                if e.installing() {
                    enable::Outcome::Stay
                } else {
                    enable::Outcome::Close
                }
            }
            Event::KeyPress(k) => {
                let ctrl = u16::from(k.state) & u16::from(ModMask::CONTROL) != 0;
                e.key(self.symbol(&k), ctrl)
            }
            Event::ButtonPress(b) if b.detail == 1 => e.press(b.event_x.into(), b.event_y.into()),
            Event::ButtonRelease(b) if b.detail == 1 => {
                e.release(b.event_x.into(), b.event_y.into())
            }
            _ => enable::Outcome::Stay,
        };
        self.enable = Some(e);
        self.enabled(outcome)
    }

    fn open_youtube(&mut self) -> Res<()> {
        if self.youtube.is_none() && self.chooser.is_none() && self.enable.is_none() {
            if !(youtube::installed() && gst::ready()) {
                return self.ask_enable(Then::YouTube);
            }
            let win = self.x.dialog(
                ytbox::W,
                ytbox::H,
                tr("Buka dari YouTube", "Open from YouTube"),
                &ruztpi::net_wm_icon(),
            )?;
            self.youtube = Some(YtBox::new(win, std::mem::take(&mut self.found)));
        }
        Ok(())
    }

    fn close_youtube(&mut self) -> Res<()> {
        if let Some(y) = self.youtube.take() {
            self.x.conn.destroy_window(y.win)?;
            self.found = y.found;
        }
        Ok(())
    }

    fn youtube_event(&mut self, ev: Event) -> Res<()> {
        let action = match ev {
            Event::ClientMessage(e) if e.data.as_data32()[0] == self.x.a.WM_DELETE_WINDOW => {
                ytbox::Action::Close
            }
            Event::KeyPress(e) => {
                let has = |m: ModMask| u16::from(e.state) & u16::from(m) != 0;
                let symbol = self.symbol(&e);
                match &mut self.youtube {
                    Some(y) => y.key(symbol, has(ModMask::CONTROL), has(ModMask::SHIFT)),
                    None => return Ok(()),
                }
            }
            Event::ButtonPress(e) => match &mut self.youtube {
                Some(y) => y.click(e.detail, e.event_x.into(), e.event_y.into()),
                None => return Ok(()),
            },
            _ => return Ok(()),
        };
        match action {
            ytbox::Action::Stay => {}
            ytbox::Action::Close => self.close_youtube()?,
            ytbox::Action::Search(query) => self.search(query),
            ytbox::Action::Download(url) => self.download(&url),
        }
        Ok(())
    }

    fn search(&mut self, query: String) {
        if let Some(y) = &mut self.youtube {
            let status = tr(
                "Mencari... (bisa sekitar 1 menit)",
                "Searching... (may take a minute)",
            );
            y.started(youtube::Job::search(&query), status);
            y.found = Found {
                query,
                hits: Vec::new(),
            };
        }
    }

    fn download(&mut self, url: &str) {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from);
        let folder = ["Video", "Media"]
            .iter()
            .map(|d| home.join(d))
            .find(|d| d.is_dir())
            .unwrap_or(home);
        if let Some(y) = &mut self.youtube {
            let status = tr(
                "Menyiapkan video... (bisa sekitar 1 menit)",
                "Preparing the video... (may take a minute)",
            );
            y.started(youtube::Job::download(url, &folder), status);
        }
    }

    /// Follow a download, and play the video when it is there.
    fn tick_youtube(&mut self) -> Res<()> {
        if let Some(file) = self.youtube.as_mut().and_then(YtBox::poll) {
            self.close_youtube()?;
            if let Some(i) = self.add(&[file]) {
                self.failures = 0;
                self.play(i)?;
            }
        }
        Ok(())
    }

    /// Follow the playback thread.
    fn tick(&mut self) -> Res<()> {
        self.tick_youtube()?;
        if let Some(outcome) = self.enable.as_mut().map(Enable::poll) {
            self.enabled(outcome)?;
        }
        if let Some(p) = self.movie.as_ref().and_then(|m| m.player.as_ref()) {
            match p.state() {
                gst::State::Running => {
                    if p.times().0 > 1000 {
                        self.failures = 0;
                    }
                }
                gst::State::Ended => self.advance(false)?,
                gst::State::Failed(e) => {
                    self.stop()?;
                    self.status = e;
                }
            }
            return Ok(());
        }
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
        let playing = !self.idle() && !self.paused();
        let idle = self.idle();
        let paused = self.paused();
        let (mut pos, len, rate) = self.times();
        if self.drag == Drag::Seek {
            pos = self.seek_to;
        }
        let c = &mut self.canvas;
        let f = &mut self.f;
        c.fill(Rect::new(0, 0, W, H), FACE);

        c.field(INFO, LIGHT);
        let room = INFO.w - 16;
        let (title, artist) = if self.songs.is_empty() {
            (
                "Ruztpi Player",
                tr(
                    "Klik Tambah untuk memilih musik",
                    "Click Add to choose music",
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
        let clock = format!("{} / {}", time(pos / rate), time(len / rate));
        f.text(c, INFO.x + 8, INFO.y + 37, &clock, false, DARK);
        let state = if idle {
            tr("Berhenti", "Stopped")
        } else if paused {
            tr("Jeda", "Paused")
        } else {
            tr("Memutar", "Playing")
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

        for (b, r, label) in buttons() {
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
                let w = f.width(label, false);
                f.text(
                    c,
                    inside.x + (r.w - w) / 2,
                    inside.y + 5,
                    label,
                    false,
                    DARK,
                );
            }
        }

        c.field(LIST, LIGHT);
        let (count, sel, top) = (self.songs.len(), self.sel, self.top);
        let bar = if count > ROWS { SCROLL_W } else { 0 };
        let width = LIST.w - 4 - bar;
        for (row, i) in (top..count.min(top + ROWS)).enumerate() {
            let y = LIST.y + 2 + row as i32 * ROW_H;
            let bold = !idle && i == self.current;
            let text = format!("{}. {}", i + 1, list::name(&self.songs[i]));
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

        // The dialog is small and changes only on input; send it when asked to redraw.
        if let Some(d) = &mut self.chooser {
            let size = (ruztpi_dialog::WIDTH, ruztpi_dialog::HEIGHT);
            let pixels = d.files.render();
            if self.dialog_shown != pixels {
                self.x
                    .put(d.win, pixels, size.0, Rect::new(0, 0, size.0, size.1))?;
                self.dialog_shown = pixels.to_vec();
            }
        } else {
            self.dialog_shown.clear();
        }
        if let Some(y) = &mut self.youtube {
            y.draw(&self.x, f)?;
        }
        if let Some(e) = &mut self.enable {
            e.draw(&self.x, f)?;
        }
        // Send only the rows that changed.
        let rows = |y: i32| (y * W) as usize..((y + 1) * W) as usize;
        let changed = |y: &i32| self.shown.get(rows(*y)) != Some(&c.px[rows(*y)]);
        if let Some(first) = (0..H).find(changed) {
            let last = (0..H).rev().find(changed).unwrap_or(first);
            self.x.put(
                self.x.win,
                &c.px,
                W,
                Rect::new(0, first, W, last - first + 1),
            )?;
            self.shown.clone_from(&c.px);
        }
        self.x.conn.flush()?;
        Ok(())
    }

    fn run(&mut self, files: Vec<PathBuf>) -> Res<()> {
        let socket = ipc::listen();
        self.open_files(&files)?;
        while !self.quit {
            while let Some(ev) = self.x.conn.poll_for_event()? {
                self.event(ev)?;
            }
            if let Some(files) = socket.as_ref().and_then(ipc::receive) {
                self.x.raise()?;
                self.close_chooser()?;
                self.close_youtube()?;
                self.open_files(&files)?;
            }
            self.tick()?;
            let mut held = false;
            if let Some(c) = &mut self.chooser {
                if let Some(since) = c.held {
                    held = true;
                    if since.elapsed() > Duration::from_millis(400) {
                        c.files.repeat();
                    }
                }
            }
            self.draw()?;
            // Drawing talks to the server and may have queued events already.
            if let Some(ev) = self.x.conn.poll_for_event()? {
                self.event(ev)?;
                continue;
            }
            // A download and a video are followed by looking, like the music.
            let playing =
                !self.idle() && !self.paused() || self.youtube.is_some() || self.enable.is_some();
            let poll = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut fds = vec![poll(self.x.conn.stream().as_raw_fd())];
            fds.extend(socket.as_ref().map(|s| poll(s.as_raw_fd())));
            // Sleep until something happens; while playing, wake to move the clock.
            // SAFETY: `fds` is valid for its length.
            let wait = if held {
                80
            } else if playing {
                250
            } else {
                -1
            };
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, wait) };
        }
        Ok(())
    }
}

fn main() {
    let files: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if let Some(a) = files.first().and_then(|f| f.to_str()) {
        match a {
            "--version" => return println!("rplay {}", env!("CARGO_PKG_VERSION")),
            "--help" => return println!("usage: rplay [MP3, Ogg, MP4 files or folders...]"),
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
