//! Title and artist from ID3 tags (MP3) and Vorbis comments.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Default, Debug, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
}

pub fn from_comments(comments: &[String]) -> Tags {
    let get = |key: &str| {
        comments
            .iter()
            .filter_map(|c| c.split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map_or(String::new(), |(_, v)| v.trim().to_string())
    };
    Tags {
        title: get("title"),
        artist: get("artist"),
    }
}

/// Read ID3v2 at the start of the file, or else ID3v1 at its end.
pub fn id3(path: &Path) -> Tags {
    let read = || -> std::io::Result<Tags> {
        let mut f = File::open(path)?;
        let mut head = [0; 10];
        f.read_exact(&mut head)?;
        if &head[..3] == b"ID3" {
            // Tags may carry large pictures; the text frames come well before that.
            let size = syncsafe(&head[6..10]).min(256 * 1024);
            let mut body = Vec::new();
            (&mut f).take(size as u64).read_to_end(&mut body)?;
            let t = id3v2(head[3], &body);
            if t != Tags::default() {
                return Ok(t);
            }
        }
        f.seek(SeekFrom::End(-128))?;
        let mut tail = [0; 128];
        f.read_exact(&mut tail)?;
        Ok(id3v1(&tail))
    };
    read().unwrap_or_default()
}

fn syncsafe(b: &[u8]) -> usize {
    b.iter().fold(0, |n, &x| n << 7 | (x & 0x7f) as usize)
}

fn id3v2(version: u8, mut body: &[u8]) -> Tags {
    let mut t = Tags::default();
    let (id_len, head_len) = if version == 2 { (3, 6) } else { (4, 10) };
    while body.len() > head_len && body[0] != 0 {
        let id = &body[..id_len];
        let size = match version {
            2 => body[3..6].iter().fold(0, |n, &x| n << 8 | x as usize),
            4 => syncsafe(&body[4..8]),
            _ => body[4..8].iter().fold(0, |n, &x| n << 8 | x as usize),
        };
        let Some(data) = body.get(head_len..head_len.saturating_add(size)) else {
            break;
        };
        match id {
            b"TIT2" | b"TT2" => t.title = text(data),
            b"TPE1" | b"TP1" => t.artist = text(data),
            _ => {}
        }
        body = &body[head_len + size..];
    }
    t
}

/// A text frame: one encoding byte and the string.
fn text(data: &[u8]) -> String {
    let Some((&encoding, s)) = data.split_first() else {
        return String::new();
    };
    let utf16 = |s: &[u8], big: bool| {
        let units = s.chunks_exact(2).map(|c| {
            let c = [c[0], c[1]];
            if big {
                u16::from_be_bytes(c)
            } else {
                u16::from_le_bytes(c)
            }
        });
        let units: Vec<u16> = units.take_while(|&u| u != 0).collect();
        String::from_utf16_lossy(&units)
    };
    let s = match encoding {
        1 if s.starts_with(&[0xfe, 0xff]) => utf16(&s[2..], true),
        1 => utf16(s.strip_prefix(&[0xff, 0xfe]).unwrap_or(s), false),
        2 => utf16(s, true),
        3 => String::from_utf8_lossy(s.split(|&b| b == 0).next().unwrap_or(s)).into_owned(),
        _ => latin1(s),
    };
    s.trim().to_string()
}

fn latin1(s: &[u8]) -> String {
    s.iter()
        .take_while(|&&b| b != 0)
        .map(|&b| b as char)
        .collect::<String>()
        .trim()
        .to_string()
}

fn id3v1(tail: &[u8; 128]) -> Tags {
    if &tail[..3] != b"TAG" {
        return Tags::default();
    }
    Tags {
        title: latin1(&tail[3..33]),
        artist: latin1(&tail[33..63]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_v23_frames() {
        let mut b = b"TIT2\0\0\0\x05\0\0\x03Lagu".to_vec();
        b.extend_from_slice(b"TPE1\0\0\0\x07\0\0\x01\xff\xfeA\0B\0\0\0\0\0");
        let t = id3v2(3, &b);
        assert_eq!((t.title.as_str(), t.artist.as_str()), ("Lagu", "AB"));
    }

    #[test]
    fn a_broken_size_is_ignored() {
        assert_eq!(id3v2(3, b"TIT2\xff\xff\xff\xff\0\0\x03x"), Tags::default());
    }

    #[test]
    fn comment_keys_ignore_case() {
        let t = from_comments(&["TITLE=A".into(), "Artist=B".into()]);
        assert_eq!((t.title.as_str(), t.artist.as_str()), ("A", "B"));
    }
}
