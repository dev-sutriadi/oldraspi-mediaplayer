//! Playback: a thread decodes one track and writes the samples to `aplay`.

use crate::dec::Decoder;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// State shared between the window and the playback thread.
#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    done: AtomicBool,
    paused: AtomicBool,
    /// Current position in sample frames.
    pos: AtomicU64,
    /// Requested position plus one; 0 means no request.
    seek: AtomicU64,
    error: Mutex<Option<String>>,
}

pub struct Track {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    pub rate: u32,
    pub frames: u64,
    pub comments: Vec<String>,
}

impl Track {
    pub fn start(path: PathBuf, volume: Arc<AtomicU32>) -> Result<Self, String> {
        let mut dec = Decoder::open(&path)?;
        if dec.rate == 0 || !(1..=8).contains(&dec.channels) {
            return Err("unsupported audio format".into());
        }
        let (rate, frames, comments) = (dec.rate, dec.frames, dec.comments());
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let thread = std::thread::spawn(move || {
            if let Err(e) = play(&mut dec, &s, &volume) {
                if let Ok(mut m) = s.error.lock() {
                    *m = Some(e);
                }
            }
            s.done.store(true, Relaxed);
        });
        Ok(Track {
            shared,
            thread: Some(thread),
            rate,
            frames,
            comments,
        })
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Relaxed)
    }
    pub fn set_paused(&self, p: bool) {
        self.shared.paused.store(p, Relaxed);
    }
    pub fn done(&self) -> bool {
        self.shared.done.load(Relaxed)
    }
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().ok()?.clone()
    }
    pub fn pos(&self) -> u64 {
        match self.shared.seek.load(Relaxed) {
            0 => self.shared.pos.load(Relaxed),
            n => n - 1,
        }
    }
    pub fn seek(&self, frame: u64) {
        let end = self.frames.saturating_sub(1);
        self.shared.seek.store(frame.min(end) + 1, Relaxed);
    }
}

impl Drop for Track {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Output {
    child: Child,
    errors: Option<ChildStderr>,
}

impl Output {
    fn open(rate: u32, channels: u32) -> Result<Self, String> {
        let mut child = Command::new("aplay")
            .args(["-q", "-t", "raw", "-f", "S16_LE", "--buffer-time=400000"])
            .arg(format!("-r{rate}"))
            .arg(format!("-c{channels}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("aplay: {e}"))?;
        // A small pipe keeps volume changes and pause quick.
        if let Some(i) = &child.stdin {
            // SAFETY: fcntl on a descriptor we own.
            unsafe { libc::fcntl(i.as_raw_fd(), libc::F_SETPIPE_SZ, 16384) };
        }
        let errors = child.stderr.take();
        Ok(Output { child, errors })
    }

    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let Some(pipe) = &mut self.child.stdin else {
            return Err("aplay closed".into());
        };
        if pipe.write_all(data).is_ok() {
            return Ok(());
        }
        let _ = self.child.wait();
        let mut text = String::new();
        if let Some(e) = self.errors.take() {
            let _ = e.take(300).read_to_string(&mut text);
        }
        Err(format!(
            "aplay: {}",
            text.lines().last().unwrap_or("sound device failed")
        ))
    }

    /// Let the buffered sound play out.
    fn finish(mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

impl Drop for Output {
    /// Silence at once.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Scale 16-bit little-endian samples; `volume` is 0 to 100 with a squared curve, as ears expect.
pub fn apply_volume(data: &mut [u8], volume: u32) {
    if volume >= 100 {
        return;
    }
    let gain = (volume * volume * 256 / 10000) as i32;
    for s in data.chunks_exact_mut(2) {
        let v = (i16::from_le_bytes([s[0], s[1]]) as i32 * gain) >> 8;
        s.copy_from_slice(&(v as i16).to_le_bytes());
    }
}

fn play(dec: &mut Decoder, s: &Shared, volume: &AtomicU32) -> Result<(), String> {
    let width = 2 * dec.channels as u64;
    let mut buf = vec![0u8; 8192 - 8192 % width as usize];
    let mut out: Option<Output> = None;
    while !s.stop.load(Relaxed) {
        let seek = s.seek.load(Relaxed);
        if seek != 0 {
            out = None;
            s.pos.store(dec.seek(seek - 1), Relaxed);
            // Keep a newer request that arrived while seeking.
            let _ = s.seek.compare_exchange(seek, 0, Relaxed, Relaxed);
        }
        if s.paused.load(Relaxed) {
            // Closing aplay frees the sound card for other programs.
            out = None;
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        let n = dec.read(&mut buf);
        if n == 0 {
            if let Some(o) = out.take() {
                o.finish();
            }
            return Ok(());
        }
        apply_volume(&mut buf[..n], volume.load(Relaxed));
        let o = match &mut out {
            Some(o) => o,
            None => out.insert(Output::open(dec.rate, dec.channels)?),
        };
        o.write(&buf[..n])?;
        s.pos.fetch_add(n as u64 / width, Relaxed);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scales_samples() {
        let mut d = [10000i16.to_le_bytes(), (-10000i16).to_le_bytes()].concat();
        apply_volume(&mut d, 100);
        assert_eq!(i16::from_le_bytes([d[0], d[1]]), 10000);
        apply_volume(&mut d, 50);
        assert_eq!(i16::from_le_bytes([d[0], d[1]]), 2500);
        assert_eq!(i16::from_le_bytes([d[2], d[3]]), -2500);
        apply_volume(&mut d, 0);
        assert!(d.iter().all(|&b| b == 0));
    }
}
