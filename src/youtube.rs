//! Search YouTube and download one video with `yt-dlp`, in the background.
//!
//! The `visionos` client gives 360p H.264 addresses without running YouTube's JavaScript,
//! which takes over ten minutes on a Pi 1. YouTube may stop allowing this at any time.

use crate::tr::tr;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

/// Marks the line with the name of the finished file.
const DONE: &str = "RPLAY-FILE:";
/// Marks a line with one search result.
const HIT: &str = "RPLAY-HIT:";
/// How many videos a search lists.
pub const RESULTS: usize = 8;

/// One video found by a search.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: String,
    /// "4:42", or empty for a live stream.
    pub length: String,
    pub channel: String,
    pub title: String,
}

impl Hit {
    pub fn url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.id)
    }

    fn parse(line: &str) -> Option<Self> {
        let mut parts = line.splitn(4, '\t');
        let id = parts.next()?;
        let seconds = parts.next()?.parse::<f64>().ok().map(|s| s as u64);
        let channel = parts.next()?;
        let title = parts.next()?;
        // Channels and playlists show up too; a video id has 11 characters.
        (id.len() == 11).then(|| Hit {
            id: id.into(),
            length: seconds.map_or_else(String::new, clock),
            channel: if channel == "NA" { "" } else { channel }.into(),
            title: title.into(),
        })
    }
}

fn clock(s: u64) -> String {
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

/// The address to download, if `text` is a YouTube video.
pub fn address(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .unwrap_or(text);
    let host = rest.split('/').next().unwrap_or("");
    let ours = matches!(
        host,
        "youtu.be" | "youtube.com" | "www.youtube.com" | "m.youtube.com"
    );
    (ours && rest.len() > host.len() + 1 && !rest.contains(char::is_whitespace))
        .then(|| format!("https://{rest}"))
}

/// Whether the programs for YouTube are installed.
pub fn installed() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    ["yt-dlp", "ffmpeg"]
        .iter()
        .all(|p| std::env::split_paths(&path).any(|d| d.join(p).is_file()))
}

/// A short Indonesian or English line for what `yt-dlp` is doing.
fn progress(line: &str) -> Option<String> {
    if let Some(rest) = line.strip_prefix("[download]") {
        let percent = rest
            .split_whitespace()
            .next()
            .filter(|w| w.ends_with('%'))?;
        return Some(format!("{} {percent}", tr("Mengunduh", "Downloading")));
    }
    if line.starts_with("[youtube]") {
        return Some(tr("Mencari video...", "Looking up the video...").into());
    }
    line.starts_with("[Merger]")
        .then(|| tr("Menggabungkan...", "Merging...").into())
}

pub enum Update {
    Status(String),
    Done(PathBuf),
    Found(Vec<Hit>),
    Failed(String),
}

/// A running `yt-dlp`: a search or a download.
pub struct Job {
    search: bool,
    hits: Vec<Hit>,
    child: Child,
    lines: Receiver<String>,
    file: Option<PathBuf>,
    error: String,
}

impl Job {
    pub fn search(query: &str) -> Result<Self, String> {
        let mut command = Command::new("yt-dlp");
        command
            .args(["--flat-playlist", "--no-warnings", "--print"])
            .arg(format!(
                "{HIT}%(id)s\t%(duration)s\t%(channel,uploader)s\t%(title)s"
            ))
            .arg("--")
            .arg(format!("ytsearch{RESULTS}:{query}"));
        Self::run(command, true)
    }

    pub fn download(url: &str, folder: &Path) -> Result<Self, String> {
        let mut command = Command::new("yt-dlp");
        command
            .args(["--extractor-args", "youtube:player_client=visionos"])
            .args([
                "-f",
                "bv[height<=360][vcodec^=avc1][protocol=https]+ba[ext=m4a][protocol=https]\
                 /b[height<=360][vcodec^=avc1]",
            ])
            .args(["--merge-output-format", "mp4", "--remux-video", "mp4"])
            .args(["--no-playlist", "--newline", "--progress", "--no-quiet"])
            .arg("--print")
            .arg(format!("after_move:{DONE}%(filepath)s"))
            .arg("-P")
            .arg(folder)
            .args(["-o", "%(title).80B [%(id)s].%(ext)s", "--"])
            .arg(url);
        Self::run(command, false)
    }

    fn run(mut command: Command, search: bool) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so that cancelling also stops ffmpeg.
            .process_group(0)
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    tr("yt-dlp belum terpasang", "yt-dlp is not installed").to_string()
                }
                _ => format!("yt-dlp: {e}"),
            })?;
        let (send, lines) = channel();
        let pipes: [Option<Box<dyn std::io::Read + Send>>; 2] = [
            child.stdout.take().map(|p| Box::new(p) as _),
            child.stderr.take().map(|p| Box::new(p) as _),
        ];
        for pipe in pipes.into_iter().flatten() {
            let send = send.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).split(b'\n').map_while(Result::ok) {
                    if send.send(String::from_utf8_lossy(&line).into()).is_err() {
                        break;
                    }
                }
            });
        }
        Ok(Job {
            search,
            hits: Vec::new(),
            child,
            lines,
            file: None,
            error: String::new(),
        })
    }

    fn read(&mut self, line: &str) -> Option<Update> {
        if let Some(h) = line.strip_prefix(HIT) {
            self.hits.extend(Hit::parse(h));
        } else if let Some(f) = line.strip_prefix(DONE) {
            self.file = Some(f.into());
        } else if let Some(e) = line.strip_prefix("ERROR:") {
            self.error = e.trim().into();
        } else {
            return progress(line).map(Update::Status);
        }
        None
    }

    /// The newest news, if any.
    pub fn poll(&mut self) -> Option<Update> {
        use std::sync::mpsc::TryRecvError;
        let mut news = None;
        loop {
            match self.lines.try_recv() {
                Ok(line) => news = self.read(&line).or(news),
                Err(TryRecvError::Empty) => return news,
                // Both pipes are closed: the program has ended.
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let ok = self.child.wait().is_ok_and(|s| s.success());
        if self.search && ok {
            return Some(Update::Found(std::mem::take(&mut self.hits)));
        }
        Some(match self.file.take() {
            Some(f) if ok => Update::Done(f),
            _ if !self.error.is_empty() => Update::Failed(self.error.clone()),
            _ => Update::Failed(tr("yt-dlp gagal", "yt-dlp failed").into()),
        })
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // SAFETY: the group of a child that is still ours.
            unsafe { libc::kill(-(self.child.id() as libc::pid_t), libc::SIGTERM) };
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_addresses() {
        assert_eq!(
            address(" youtu.be/-c0F3AYijyA "),
            Some("https://youtu.be/-c0F3AYijyA".into())
        );
        assert!(address("https://www.youtube.com/watch?v=abc").is_some());
        assert!(address("--exec=rm").is_none());
        assert!(address("https://example.com/youtu.be/x").is_none());
        assert!(address("https://youtu.be/").is_none());
    }

    #[test]
    fn search_results_are_read() {
        let hit = Hit::parse("-c0F3AYijyA\t282.0\tSutriadi\tRevive\tyour Pi").unwrap();
        assert_eq!(hit.length, "4:42");
        assert_eq!(hit.title, "Revive\tyour Pi");
        assert_eq!(hit.url(), "https://www.youtube.com/watch?v=-c0F3AYijyA");
        assert_eq!(Hit::parse("abcdefghijk\tNA\tNA\tLive").unwrap().length, "");
        assert!(Hit::parse("UCxxxxxxxxxxxxxxxxxxxxxx\tNA\tA\tchannel").is_none());
        assert_eq!(clock(3723), "1:02:03");
    }

    #[test]
    fn progress_is_shortened() {
        assert_eq!(
            progress("[download]  42.0% of 7.60MiB at 117KiB/s"),
            Some("Mengunduh 42.0%".into())
        );
        assert_eq!(progress("[info] something"), None);
    }
}
