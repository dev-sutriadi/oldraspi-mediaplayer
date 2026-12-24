//! MP3 and Ogg Vorbis decoding through the system libraries (libmpg123, libvorbisfile).

use crate::tr::tr;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_long, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

#[link(name = "mpg123")]
extern "C" {
    fn mpg123_init() -> c_int;
    fn mpg123_new(decoder: *const c_char, error: *mut c_int) -> *mut c_void;
    fn mpg123_delete(h: *mut c_void);
    fn mpg123_param(h: *mut c_void, kind: c_int, value: c_long, fvalue: f64) -> c_int;
    fn mpg123_format_none(h: *mut c_void) -> c_int;
    fn mpg123_rates(list: *mut *const c_long, number: *mut usize);
    fn mpg123_format(h: *mut c_void, rate: c_long, channels: c_int, encodings: c_int) -> c_int;
    fn mpg123_open(h: *mut c_void, path: *const c_char) -> c_int;
    fn mpg123_getformat(
        h: *mut c_void,
        rate: *mut c_long,
        ch: *mut c_int,
        enc: *mut c_int,
    ) -> c_int;
    fn mpg123_read(h: *mut c_void, out: *mut c_void, size: usize, done: *mut usize) -> c_int;
    fn mpg123_seek64(h: *mut c_void, sample: i64, whence: c_int) -> i64;
    fn mpg123_length64(h: *mut c_void) -> i64;
}

#[repr(C)]
struct VorbisInfo {
    version: c_int,
    channels: c_int,
    rate: c_long,
}

#[repr(C)]
struct VorbisComment {
    user_comments: *const *const c_char,
    comment_lengths: *const c_int,
    comments: c_int,
    vendor: *const c_char,
}

#[link(name = "vorbisfile")]
extern "C" {
    fn ov_fopen(path: *const c_char, vf: *mut c_void) -> c_int;
    fn ov_clear(vf: *mut c_void) -> c_int;
    fn ov_info(vf: *mut c_void, link: c_int) -> *const VorbisInfo;
    fn ov_comment(vf: *mut c_void, link: c_int) -> *const VorbisComment;
    fn ov_pcm_total(vf: *mut c_void, link: c_int) -> i64;
    fn ov_pcm_seek(vf: *mut c_void, pos: i64) -> c_int;
    fn ov_read(
        vf: *mut c_void,
        buffer: *mut c_char,
        length: c_int,
        bigendian: c_int,
        word: c_int,
        signed: c_int,
        bitstream: *mut c_int,
    ) -> c_long;
}

/// Room for `OggVorbis_File`, which is under 1 KiB on every target.
#[repr(C, align(16))]
struct VorbisFile([u8; 4096]);

enum Source {
    Mpeg(*mut c_void),
    Vorbis(Box<VorbisFile>),
}

// SAFETY: a decoder is used by one thread at a time; neither library ties a handle to a thread.
unsafe impl Send for Decoder {}

pub struct Decoder {
    src: Source,
    pub rate: u32,
    pub channels: u32,
    /// Length in sample frames; 0 when unknown.
    pub frames: u64,
}

impl Decoder {
    pub fn open(path: &Path) -> Result<Self, String> {
        let name = CString::new(path.as_os_str().as_bytes()).map_err(|_| "bad file name")?;
        if crate::list::is_ogg(path) {
            Self::vorbis(&name)
        } else {
            Self::mpeg(&name)
        }
    }

    fn mpeg(path: &CStr) -> Result<Self, String> {
        const QUIET: c_long = 0x20;
        const ADD_FLAGS: c_int = 2;
        const SIGNED_16: c_int = 0xd0;
        let bad = || tr("berkas MP3 tidak bisa diputar", "not a playable MP3 file").to_string();
        static INIT: std::sync::Once = std::sync::Once::new();
        // SAFETY: plain library initialisation.
        INIT.call_once(|| unsafe {
            mpg123_init();
        });
        // SAFETY: the handle is checked, and owned by the decoder that deletes it.
        unsafe {
            let h = mpg123_new(std::ptr::null(), std::ptr::null_mut());
            if h.is_null() {
                return Err("libmpg123 failed to start".into());
            }
            let mut d = Decoder {
                src: Source::Mpeg(h),
                rate: 0,
                channels: 0,
                frames: 0,
            };
            mpg123_param(h, ADD_FLAGS, QUIET, 0.0);
            // Only signed 16-bit output, at the rate of the file.
            mpg123_format_none(h);
            let (mut rates, mut n) = (std::ptr::null(), 0);
            mpg123_rates(&mut rates, &mut n);
            for &r in std::slice::from_raw_parts(rates, n) {
                mpg123_format(h, r, 3, SIGNED_16);
            }
            let (mut rate, mut ch, mut enc) = (0, 0, 0);
            if mpg123_open(h, path.as_ptr()) != 0
                || mpg123_getformat(h, &mut rate, &mut ch, &mut enc) != 0
            {
                return Err(bad());
            }
            d.rate = rate as u32;
            d.channels = ch as u32;
            d.frames = mpg123_length64(h).max(0) as u64;
            Ok(d)
        }
    }

    fn vorbis(path: &CStr) -> Result<Self, String> {
        let mut vf = Box::new(VorbisFile([0; 4096]));
        let p = vf.0.as_mut_ptr().cast();
        // SAFETY: `vf` is large and aligned enough, and stays at this address inside its box.
        unsafe {
            if ov_fopen(path.as_ptr(), p) != 0 {
                return Err(tr(
                    "bukan Ogg Vorbis (Opus belum didukung)",
                    "not an Ogg Vorbis file (Opus is not supported)",
                )
                .into());
            }
            let info = ov_info(p, -1);
            let (rate, channels) = ((*info).rate as u32, (*info).channels as u32);
            let frames = ov_pcm_total(p, -1).max(0) as u64;
            Ok(Decoder {
                src: Source::Vorbis(vf),
                rate,
                channels,
                frames,
            })
        }
    }

    /// Title and artist of an Ogg file.
    pub fn comments(&mut self) -> Vec<String> {
        let Source::Vorbis(vf) = &mut self.src else {
            return Vec::new();
        };
        // SAFETY: the comment block is valid while the file is open.
        unsafe {
            let c = ov_comment(vf.0.as_mut_ptr().cast(), -1);
            if c.is_null() {
                return Vec::new();
            }
            (0..(*c).comments.max(0) as usize)
                .map(|i| {
                    CStr::from_ptr(*(*c).user_comments.add(i))
                        .to_string_lossy()
                        .into_owned()
                })
                .collect()
        }
    }

    /// Decode interleaved 16-bit little-endian samples; 0 bytes means the end.
    pub fn read(&mut self, out: &mut [u8]) -> usize {
        match &mut self.src {
            Source::Mpeg(h) => {
                const NEW_FORMAT: c_int = -11;
                let mut done = 0;
                // SAFETY: `out` is writable for its whole length.
                let mut r =
                    unsafe { mpg123_read(*h, out.as_mut_ptr().cast(), out.len(), &mut done) };
                if r == NEW_FORMAT && done == 0 {
                    // SAFETY: as above.
                    r = unsafe { mpg123_read(*h, out.as_mut_ptr().cast(), out.len(), &mut done) };
                }
                let _ = r;
                done
            }
            Source::Vorbis(vf) => {
                const HOLE: c_long = -3;
                let mut section = 0;
                loop {
                    // SAFETY: `out` is writable for its whole length.
                    let n = unsafe {
                        ov_read(
                            vf.0.as_mut_ptr().cast(),
                            out.as_mut_ptr().cast(),
                            out.len() as c_int,
                            0,
                            2,
                            1,
                            &mut section,
                        )
                    };
                    if n != HOLE {
                        return n.max(0) as usize;
                    }
                }
            }
        }
    }

    /// Jump to a sample frame; returns where decoding really continues.
    pub fn seek(&mut self, frame: u64) -> u64 {
        match &mut self.src {
            // SAFETY: open handle.
            Source::Mpeg(h) => unsafe { mpg123_seek64(*h, frame as i64, 0).max(0) as u64 },
            Source::Vorbis(vf) => {
                // SAFETY: open file.
                unsafe { ov_pcm_seek(vf.0.as_mut_ptr().cast(), frame as i64) };
                frame
            }
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        match &mut self.src {
            // SAFETY: each handle is released once.
            Source::Mpeg(h) => unsafe { mpg123_delete(*h) },
            Source::Vorbis(vf) => unsafe {
                ov_clear(vf.0.as_mut_ptr().cast());
            },
        }
    }
}
