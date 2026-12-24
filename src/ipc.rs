//! One player per session: a second start hands its files to the running one.

use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

fn socket() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) => PathBuf::from(d).join("rplay.sock"),
        // SAFETY: plain libc call.
        None => PathBuf::from(format!("/tmp/rplay-{}.sock", unsafe { libc::getuid() })),
    }
}

/// Give `files` to a running player. True if one took them.
pub fn send(files: &[PathBuf]) -> bool {
    let Ok(mut s) = UnixStream::connect(socket()) else {
        return false;
    };
    let data: Vec<u8> = files
        .iter()
        .flat_map(|f| f.as_os_str().as_bytes().iter().copied().chain([0]))
        .collect();
    s.write_all(&data).is_ok()
}

pub fn listen() -> Option<UnixListener> {
    let path = socket();
    let _ = std::fs::remove_file(&path);
    let l = UnixListener::bind(path).ok()?;
    l.set_nonblocking(true).ok()?;
    Some(l)
}

/// Files sent by a second start, if one happened.
pub fn receive(l: &UnixListener) -> Option<Vec<PathBuf>> {
    let (s, _) = l.accept().ok()?;
    s.set_read_timeout(Some(std::time::Duration::from_millis(500)))
        .ok()?;
    let mut data = Vec::new();
    s.take(1 << 20).read_to_end(&mut data).ok()?;
    let files = data.split(|&b| b == 0).filter(|p| !p.is_empty());
    Some(
        files
            .map(|p| PathBuf::from(std::ffi::OsString::from_vec(p.to_vec())))
            .collect(),
    )
}

pub fn remove() {
    let _ = std::fs::remove_file(socket());
}
