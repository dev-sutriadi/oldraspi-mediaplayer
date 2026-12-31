//! What the player needs to know about an MP4 file before building the pipeline: the size
//! and rotation of the picture, whether it is H.264, and whether there is sound.

use std::io::{Read, Seek, SeekFrom};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Turn {
    None,
    Right,
    Half,
    Left,
}

#[derive(Debug, PartialEq)]
pub struct Info {
    /// The picture as stored, before turning.
    pub width: u32,
    pub height: u32,
    /// How a phone says the picture has to be turned.
    pub turn: Turn,
    pub h264: bool,
    pub sound: bool,
}

impl Info {
    /// The size of the picture the right way up.
    pub fn upright(&self) -> (u32, u32) {
        match self.turn {
            Turn::Right | Turn::Left => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }
}

/// The largest even size with the shape of `picture` that fits in `room`.
pub fn fit(picture: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let (w, h) = (u64::from(picture.0.max(1)), u64::from(picture.1.max(1)));
    let (rw, rh) = (u64::from(room.0), u64::from(room.1));
    let (w, h) = if w * rh > h * rw {
        (rw, h * rw / w)
    } else {
        (w * rh / h, rh)
    };
    let even = |v: u64| (v as u32 & !1).max(2);
    (even(w), even(h))
}

/// The `moov` box, which may be at either end of the file.
fn moov(mut file: impl Read + Seek) -> Option<Vec<u8>> {
    loop {
        let mut head = [0; 8];
        file.read_exact(&mut head).ok()?;
        let mut size = u64::from(u32::from_be_bytes(head[..4].try_into().ok()?));
        let mut used = 8;
        if size == 1 {
            let mut long = [0; 8];
            file.read_exact(&mut long).ok()?;
            size = u64::from_be_bytes(long);
            used = 16;
        }
        let body = size.checked_sub(used)?;
        if &head[4..] == b"moov" {
            let mut moov = Vec::new();
            file.take(body.min(16 << 20)).read_to_end(&mut moov).ok()?;
            return Some(moov);
        }
        file.seek(SeekFrom::Current(i64::try_from(body).ok()?))
            .ok()?;
    }
}

/// The boxes directly inside `data`.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let size = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
        let body = data.get(8..size)?;
        let kind = &data[4..8];
        data = &data[size..];
        Some((kind, body))
    })
}

fn child<'a>(data: &'a [u8], kind: &[u8]) -> Option<&'a [u8]> {
    boxes(data).find(|b| b.0 == kind).map(|b| b.1)
}

/// Size and rotation from a track header.
fn header(tkhd: &[u8]) -> Option<(u32, u32, Turn)> {
    // Version 1 has 64-bit times, which moves everything behind them.
    let matrix = if *tkhd.first()? == 1 { 52 } else { 40 };
    let word = |at: usize| Some(i32::from_be_bytes(tkhd.get(at..at + 4)?.try_into().ok()?));
    let (a, b, c) = (word(matrix)?, word(matrix + 4)?, word(matrix + 12)?);
    let turn = if a == 0 && b > 0 && c < 0 {
        Turn::Right
    } else if a == 0 && b < 0 && c > 0 {
        Turn::Left
    } else if a < 0 {
        Turn::Half
    } else {
        Turn::None
    };
    let width = (word(matrix + 36)? as u32) >> 16;
    let height = (word(matrix + 40)? as u32) >> 16;
    Some((width, height, turn))
}

pub fn read(file: impl Read + Seek) -> Option<Info> {
    let moov = moov(file)?;
    let mut picture = None;
    let mut sound = false;
    for (kind, trak) in boxes(&moov) {
        if kind != b"trak" {
            continue;
        }
        let Some(mdia) = child(trak, b"mdia") else {
            continue;
        };
        match child(mdia, b"hdlr").and_then(|h| h.get(8..12)) {
            Some(b"soun") => sound = true,
            Some(b"vide") if picture.is_none() => {
                let (width, height, turn) = header(child(trak, b"tkhd")?)?;
                // The codec is named in the sample description, deeper inside.
                let h264 = mdia.windows(4).any(|w| w == b"avc1" || w == b"avc3");
                picture = Some(Info {
                    width,
                    height,
                    turn,
                    h264,
                    sound: false,
                });
            }
            _ => {}
        }
    }
    picture.map(|p| Info { sound, ..p })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut v = (body.len() as u32 + 8).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn track(handler: &[u8], matrix: [i32; 2], width: u32, height: u32) -> Vec<u8> {
        let mut tkhd = vec![0; 84];
        tkhd[44..48].copy_from_slice(&(matrix[0] << 16).to_be_bytes());
        tkhd[52..56].copy_from_slice(&(matrix[1] << 16).to_be_bytes());
        tkhd[76..80].copy_from_slice(&(width << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(height << 16).to_be_bytes());
        let mut hdlr = vec![0; 8];
        hdlr.extend_from_slice(handler);
        let mut mdia = atom(b"hdlr", &hdlr);
        mdia.extend(atom(b"stbl", b"....avc1"));
        let mut trak = atom(b"tkhd", &tkhd);
        trak.extend(atom(b"mdia", &mdia));
        atom(b"trak", &trak)
    }

    #[test]
    fn phone_video_is_upright_with_sound() {
        let mut moov = track(b"vide", [1, -1], 1280, 720);
        moov.extend(track(b"soun", [0, 0], 0, 0));
        let mut file = atom(b"mdat", &[1; 100]);
        file.extend(atom(b"moov", &moov));
        let info = read(std::io::Cursor::new(file)).unwrap();
        assert_eq!(info.turn, Turn::Right);
        assert_eq!(info.upright(), (720, 1280));
        assert!(info.sound && info.h264);
    }

    #[test]
    fn pictures_keep_their_shape() {
        assert_eq!(fit((640, 360), (640, 360)), (640, 360));
        assert_eq!(fit((720, 1280), (640, 600)), (336, 600));
        assert_eq!(fit((640, 480), (1920, 1080)), (1440, 1080));
        assert_eq!(fit((1920, 1080), (1024, 768)), (1024, 576));
    }
}
