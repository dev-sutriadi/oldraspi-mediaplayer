//! Turning video on: the player ships without it, and installs the `rplay-video` package
//! when asked. Only the fixed `apk` command below runs as root.

use crate::draw::{Canvas, Fonts, Rect, DARK, FACE};
use crate::tr::tr;
use crate::x::{Res, X};
use ruztpi_dialog::{sudo, PasswordDialog, PasswordOutcome, Secret};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use x11rb::protocol::xproto::Window;

pub const W: i32 = 440;
pub const H: i32 = 130;
const STARTED: &str = "@rplay";
/// Ignored signals are inherited by apk: closing the player must not stop it halfway.
const SCRIPT: &str = "trap '' PIPE HUP INT TERM; echo @rplay; exec apk add -U rplay-video 2>&1";
const OK: Rect = Rect {
    x: W - 190,
    y: H - 34,
    w: 100,
    h: 25,
};
const CANCEL: Rect = Rect {
    x: W - 80,
    y: H - 34,
    w: 70,
    h: 25,
};

/// What the user wanted when video turned out to be off.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Then {
    YouTube,
    Play(usize),
}

enum Stage {
    Ask,
    Password(Box<PasswordDialog>),
    Installing,
    Failed,
}

enum News {
    Line(String),
    /// `None`: sudo did not start the command.
    Done(Option<bool>, String),
}

pub enum Outcome {
    Stay,
    Close,
    /// Video is now installed.
    Enabled,
    /// The window needs another size.
    Resize,
}

pub struct Enable {
    pub win: Window,
    pub shown: Vec<u32>,
    pub then: Then,
    stage: Stage,
    status: String,
    news: Option<Receiver<News>>,
}

fn install(password: Secret) -> Receiver<News> {
    let (send, news) = channel();
    std::thread::spawn(move || {
        let fail = |e: String| send.send(News::Done(Some(false), e));
        let mut c: Command = sudo(Path::new("/bin/sh"));
        c.args(["-c", SCRIPT])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match c.spawn() {
            Ok(c) => c,
            Err(e) => return fail(format!("sudo: {e}")),
        };
        // Through standard input, so that the password shows up nowhere.
        if let Some(mut pipe) = child.stdin.take() {
            let _ = password.send(&mut pipe);
        }
        drop(password);
        let mut started = false;
        let mut last = String::new();
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().to_string();
                if line == STARTED {
                    started = true;
                } else if !line.is_empty() {
                    if line.starts_with("ERROR") {
                        last = line.clone();
                    }
                    let _ = send.send(News::Line(line));
                }
            }
        }
        let mut err = String::new();
        if let Some(e) = child.stderr.take() {
            let _ = e.take(2048).read_to_string(&mut err);
        }
        let ok = child.wait().is_ok_and(|s| s.success());
        let why = if started { last } else { err.trim().into() };
        send.send(News::Done(started.then_some(ok), why))
    });
    news
}

impl Enable {
    pub fn new(win: Window, then: Then) -> Self {
        Enable {
            win,
            shown: Vec::new(),
            then,
            stage: Stage::Ask,
            status: String::new(),
            news: None,
        }
    }

    pub fn title() -> &'static str {
        tr("Aktifkan video", "Turn video on")
    }

    pub fn size(&self) -> (i32, i32) {
        match &self.stage {
            Stage::Password(ask) => ask.size(),
            _ => (W, H),
        }
    }

    pub fn installing(&self) -> bool {
        matches!(self.stage, Stage::Installing)
    }

    fn password(&mut self, outcome: PasswordOutcome) -> Outcome {
        match outcome {
            PasswordOutcome::Stay => Outcome::Stay,
            PasswordOutcome::Cancel => Outcome::Close,
            PasswordOutcome::Accept(p) => {
                self.stage = Stage::Installing;
                self.status = tr("Memasang...", "Installing...").into();
                self.news = Some(install(p));
                Outcome::Resize
            }
        }
    }

    fn confirm(&mut self) -> Outcome {
        match self.stage {
            Stage::Ask => {
                self.stage = Stage::Password(PasswordDialog::new().into());
                Outcome::Resize
            }
            Stage::Failed => Outcome::Close,
            _ => Outcome::Stay,
        }
    }

    pub fn key(&mut self, symbol: u32, ctrl: bool) -> Outcome {
        match &mut self.stage {
            Stage::Password(ask) => {
                let o = ask.key(symbol, ctrl);
                self.password(o)
            }
            Stage::Installing => Outcome::Stay,
            _ if symbol == 0xff1b => Outcome::Close,
            _ if symbol == 0xff0d || symbol == 0xff8d => self.confirm(),
            _ => Outcome::Stay,
        }
    }

    pub fn press(&mut self, x: i32, y: i32) -> Outcome {
        match &mut self.stage {
            Stage::Password(ask) => {
                ask.press(x, y);
                Outcome::Stay
            }
            Stage::Installing => Outcome::Stay,
            Stage::Ask if OK.contains(x, y) => self.confirm(),
            _ if CANCEL.contains(x, y) => Outcome::Close,
            _ => Outcome::Stay,
        }
    }

    pub fn release(&mut self, x: i32, y: i32) -> Outcome {
        match &mut self.stage {
            Stage::Password(ask) => {
                let o = ask.release(x, y);
                self.password(o)
            }
            _ => Outcome::Stay,
        }
    }

    /// Follow the installation.
    pub fn poll(&mut self) -> Outcome {
        loop {
            let Some(news) = &self.news else {
                return Outcome::Stay;
            };
            match news.try_recv() {
                Ok(News::Line(line)) => self.status = line,
                Ok(News::Done(Some(true), _)) => return Outcome::Enabled,
                Ok(News::Done(None, why))
                    if !why.contains("sudoers") && !why.contains("not allowed") =>
                {
                    self.news = None;
                    self.stage = Stage::Password(PasswordDialog::wrong().into());
                    return Outcome::Resize;
                }
                Ok(News::Done(_, why)) => return self.failed(why),
                Err(TryRecvError::Empty) => return Outcome::Stay,
                Err(TryRecvError::Disconnected) => return self.failed(String::new()),
            }
        }
    }

    fn failed(&mut self, why: String) -> Outcome {
        self.news = None;
        self.stage = Stage::Failed;
        self.status = if why.is_empty() {
            tr(
                "Gagal memasang. Periksa internet.",
                "Installation failed. Check the internet.",
            )
            .into()
        } else {
            why
        };
        Outcome::Stay
    }

    pub fn draw(&mut self, x: &X, f: &mut Fonts) -> Res<()> {
        let (w, h) = self.size();
        let px = if let Stage::Password(ask) = &mut self.stage {
            ask.render().to_vec()
        } else {
            let mut c = Canvas::new(W, H);
            c.fill(Rect::new(0, 0, W, H), FACE);
            let lines = if self.installing() {
                [
                    tr("Mengaktifkan video...", "Turning video on..."),
                    tr(
                        "Ini bisa beberapa menit. Jangan matikan Pi.",
                        "This can take a few minutes. Keep the Pi on.",
                    ),
                ]
            } else {
                [
                    tr(
                        "Video dan YouTube belum diaktifkan.",
                        "Video and YouTube are not turned on yet.",
                    ),
                    tr(
                        "Perlu paket tambahan (sekitar 170 MB), internet, dan kata sandi.",
                        "This needs more packages (about 170 MB), internet and your password.",
                    ),
                ]
            };
            for (i, line) in lines.iter().enumerate() {
                f.text(&mut c, 10, 12 + i as i32 * 20, line, false, DARK);
            }
            let status = f.fit(&self.status, false, W - 20);
            f.text(&mut c, 10, 64, &status, false, DARK);
            let mut buttons = Vec::new();
            match self.stage {
                Stage::Ask => {
                    buttons.push((OK, tr("Aktifkan", "Turn on")));
                    buttons.push((CANCEL, tr("Batal", "Cancel")));
                }
                Stage::Failed => buttons.push((CANCEL, tr("Tutup", "Close"))),
                _ => {}
            }
            for (r, label) in buttons {
                c.raised(r);
                let width = f.width(label, false);
                f.text(&mut c, r.x + (r.w - width) / 2, r.y + 5, label, false, DARK);
            }
            c.px
        };
        if self.shown != px {
            x.put(self.win, &px, w, Rect::new(0, 0, w, h))?;
            self.shown = px;
        }
        Ok(())
    }
}
