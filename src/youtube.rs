//! Download one YouTube video with `yt-dlp`, in the background.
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
    Failed(String),
}

pub struct Download {
    child: Child,
    lines: Receiver<String>,
    file: Option<PathBuf>,
    error: String,
}

impl Download {
    pub fn start(url: &str, folder: &Path) -> Result<Self, String> {
        let mut child = Command::new("yt-dlp")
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
            .arg(url)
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
        Ok(Download {
            child,
            lines,
            file: None,
            error: String::new(),
        })
    }

    fn read(&mut self, line: &str) -> Option<Update> {
        if let Some(f) = line.strip_prefix(DONE) {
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
        Some(match self.file.take() {
            Some(f) if ok => Update::Done(f),
            _ if !self.error.is_empty() => Update::Failed(self.error.clone()),
            _ => Update::Failed(tr("unduhan gagal", "download failed").into()),
        })
    }
}

impl Drop for Download {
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
    fn progress_is_shortened() {
        assert_eq!(
            progress("[download]  42.0% of 7.60MiB at 117KiB/s"),
            Some("Mengunduh 42.0%".into())
        );
        assert_eq!(progress("[info] something"), None);
    }
}
