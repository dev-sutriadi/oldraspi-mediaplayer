//! The playlist.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Largest number of songs in the list, to bound memory use.
pub const MAX_SONGS: usize = 5000;

fn extension(p: &Path) -> String {
    p.extension()
        .map_or(String::new(), |e| e.to_string_lossy().to_ascii_lowercase())
}

pub fn is_ogg(p: &Path) -> bool {
    matches!(extension(p).as_str(), "ogg" | "oga")
}

pub fn is_video(p: &Path) -> bool {
    matches!(extension(p).as_str(), "mp4" | "m4v" | "mov")
}

/// Whether the player can play it, music or video.
pub fn is_media(p: &Path) -> bool {
    extension(p) == "mp3" || is_ogg(p) || is_video(p)
}

pub fn name(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Order names so that "lagu 2" comes before "lagu 10".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut n = 0u64;
                    while let Some(d) = it.peek().and_then(|c| c.to_digit(10)) {
                        n = n.saturating_mul(10).saturating_add(d as u64);
                        it.next();
                    }
                    n
                };
                match number(&mut a).cmp(&number(&mut b)) {
                    Ordering::Equal => {}
                    o => return o,
                }
            }
            (x, y) => match x
                .map(|c| c.to_lowercase().next())
                .cmp(&y.map(|c| c.to_lowercase().next()))
            {
                Ordering::Equal => {
                    a.next();
                    b.next();
                }
                o => return o,
            },
        }
    }
}

/// Subfolders and songs of one folder, each sorted, without hidden entries.
pub fn entries(dir: &Path) -> std::io::Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut dirs, mut songs) = (Vec::new(), Vec::new());
    for e in std::fs::read_dir(dir)?.flatten() {
        let p = e.path();
        if name(&p).starts_with('.') {
            continue;
        }
        if p.is_dir() {
            dirs.push(p);
        } else if is_media(&p) {
            songs.push(p);
        }
    }
    for v in [&mut dirs, &mut songs] {
        v.sort_by(|a, b| natural(&name(a), &name(b)));
    }
    Ok((dirs, songs))
}

/// Add a song, or every song below a folder.
pub fn collect(path: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if out.len() >= MAX_SONGS {
        return;
    }
    if path.is_dir() {
        // The depth limit also stops symbolic link loops.
        if depth < 8 {
            if let Ok((dirs, songs)) = entries(path) {
                for p in songs.iter().chain(&dirs) {
                    collect(p, out, depth + 1);
                }
            }
        }
    } else if is_media(path) {
        out.push(path.to_path_buf());
    }
}

/// Add the songs that are not in the list yet, up to the limit.
pub fn append(songs: &mut Vec<PathBuf>, more: Vec<PathBuf>) {
    let mut seen: std::collections::HashSet<PathBuf> = songs.iter().cloned().collect();
    for p in more {
        if songs.len() >= MAX_SONGS {
            break;
        }
        if seen.insert(p.clone()) {
            songs.push(p);
        }
    }
}

/// Which song follows `current`. `forced` is a button press, which wraps around.
pub fn next(
    len: usize,
    current: usize,
    shuffle: bool,
    repeat: bool,
    forced: bool,
    random: u64,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if shuffle && len > 1 {
        let n = (random % (len as u64 - 1)) as usize;
        return Some(if n >= current { n + 1 } else { n });
    }
    if current + 1 < len {
        Some(current + 1)
    } else if repeat || forced {
        Some(0)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_sort_by_value() {
        assert_eq!(natural("Lagu 2.mp3", "lagu 10.mp3"), Ordering::Less);
        assert_eq!(natural("a", "a"), Ordering::Equal);
    }

    #[test]
    fn only_media_files() {
        assert!(is_media(Path::new("a.MP3")) && is_media(Path::new("a.ogg")));
        assert!(is_video(Path::new("a.MP4")) && !is_video(Path::new("a.mp3")));
        assert!(!is_media(Path::new("a.jpg")) && !is_media(Path::new("mp3")));
    }

    #[test]
    fn a_song_is_listed_once() {
        let mut songs = vec![PathBuf::from("a")];
        append(&mut songs, ["b", "a", "b"].map(PathBuf::from).to_vec());
        assert_eq!(songs, ["a", "b"].map(PathBuf::from));
    }

    #[test]
    fn what_plays_next() {
        assert_eq!(next(3, 0, false, false, false, 0), Some(1));
        assert_eq!(next(3, 2, false, false, false, 0), None);
        assert_eq!(next(3, 2, false, true, false, 0), Some(0));
        assert_eq!(next(3, 2, false, false, true, 0), Some(0));
        for r in 0..10 {
            assert_ne!(next(3, 1, true, false, false, r), Some(1));
        }
    }
}
