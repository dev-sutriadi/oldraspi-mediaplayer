//! Video playback through GStreamer, loaded only when the first video is played, so that
//! music needs none of it. On the Pi the H.264 decoder and the colour conversion are done by
//! the video chip (`v4l2h264dec`, `v4l2convert`); elsewhere GStreamer picks a software decoder.

use crate::tr::tr;
use std::ffi::{CStr, CString};
use std::io::{Read, Seek, SeekFrom};
use std::os::raw::{c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;

type Ptr = *mut c_void;

const STATE_NULL: c_int = 1;
const STATE_PAUSED: c_int = 3;
const STATE_PLAYING: c_int = 4;
const FORMAT_TIME: c_int = 3;
/// Flush, and jump to a key frame: exact seeking is too slow on a Pi 1.
const SEEK_FLAGS: c_int = 1 | 4;
const MESSAGE_EOS: c_int = 1;
const MESSAGE_ERROR: c_int = 2;

#[repr(C)]
struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

/// The start of a GstMessage, as in `gstminiobject.h` and `gstmessage.h`.
#[repr(C)]
struct GstMessage {
    object_type: usize,
    refcount: c_int,
    lockstate: c_int,
    flags: u32,
    copy: Ptr,
    dispose: Ptr,
    free: Ptr,
    private_count: u32,
    private_data: Ptr,
    kind: c_int,
}

macro_rules! library {
    ($($name:ident: fn($($arg:ty),* $(; $more:tt)?) $(-> $ret:ty)?;)*) => {
        #[allow(non_snake_case)]
        struct Api { $($name: unsafe extern "C" fn($($arg),* $(, $more)?) $(-> $ret)?,)* }

        fn load(handles: &[Ptr]) -> Option<Api> {
            Some(Api { $($name: {
                let name = concat!(stringify!($name), "\0");
                // SAFETY: the handles are open libraries and the name ends in NUL.
                let p = handles.iter().map(|&h| unsafe { libc::dlsym(h, name.as_ptr().cast()) })
                    .find(|p| !p.is_null())?;
                // SAFETY: the symbol has the C signature written here.
                unsafe { std::mem::transmute::<Ptr, unsafe extern "C" fn($($arg),* $(, $more)?) $(-> $ret)?>(p) }
            },)* })
        }
    };
}

library! {
    gst_init_check: fn(Ptr, Ptr, *mut Ptr) -> c_int;
    gst_element_factory_find: fn(*const c_char) -> Ptr;
    gst_update_registry: fn() -> c_int;
    gst_parse_launch: fn(*const c_char, *mut *mut GError) -> Ptr;
    gst_bin_get_by_name: fn(Ptr, *const c_char) -> Ptr;
    gst_element_set_state: fn(Ptr, c_int) -> c_int;
    gst_element_query_position: fn(Ptr, c_int, *mut i64) -> c_int;
    gst_element_query_duration: fn(Ptr, c_int, *mut i64) -> c_int;
    gst_element_seek_simple: fn(Ptr, c_int, c_int, i64) -> c_int;
    gst_element_get_bus: fn(Ptr) -> Ptr;
    gst_bus_pop_filtered: fn(Ptr, c_int) -> Ptr;
    gst_message_parse_error: fn(Ptr, *mut *mut GError, *mut *mut c_char);
    gst_mini_object_unref: fn(Ptr);
    gst_object_unref: fn(Ptr);
    gst_video_overlay_set_window_handle: fn(Ptr, usize);
    gst_video_overlay_handle_events: fn(Ptr, c_int);
    gst_video_overlay_expose: fn(Ptr);
    g_object_set: fn(Ptr, *const c_char; ...);
    g_error_free: fn(*mut GError);
    g_free: fn(Ptr);
}

/// GStreamer, once it could be loaded; a failure is tried again, after an installation.
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Api> = OnceLock::new();
    if let Some(api) = API.get() {
        return Ok(api);
    }
    let missing = || tr("GStreamer belum terpasang", "GStreamer is not installed").to_string();
    let handles: Option<Vec<Ptr>> = [
        c"libgstreamer-1.0.so.0",
        c"libgstvideo-1.0.so.0",
        c"libgobject-2.0.so.0",
        c"libglib-2.0.so.0",
    ]
    .iter()
    .map(|name| {
        // SAFETY: a NUL-terminated library name.
        let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_GLOBAL) };
        (!h.is_null()).then_some(h)
    })
    .collect();
    let api = handles.and_then(|h| load(&h)).ok_or_else(missing)?;
    // SAFETY: GStreamer allows no command line.
    let ok = unsafe { (api.gst_init_check)(null_mut(), null_mut(), null_mut()) };
    if ok == 0 {
        return Err(missing());
    }
    Ok(API.get_or_init(|| api))
}

/// Whether everything a video needs is installed.
pub fn ready() -> bool {
    let Ok(api) = api() else { return false };
    [
        c"qtdemux",
        c"h264parse",
        c"ximagesink",
        c"alsasink",
        c"avdec_aac",
    ]
    .iter()
    .all(|e| exists(api, e))
        && (exists(api, c"v4l2h264dec") || exists(api, c"avdec_h264"))
}

/// Look for plugins installed while the player was running.
pub fn refresh() {
    if let Ok(api) = api() {
        // SAFETY: GStreamer is initialised.
        unsafe { (api.gst_update_registry)() };
    }
}

fn exists(api: &Api, element: &CStr) -> bool {
    // SAFETY: a NUL-terminated name; the factory is released at once.
    unsafe {
        let f = (api.gst_element_factory_find)(element.as_ptr());
        if f.is_null() {
            return false;
        }
        (api.gst_object_unref)(f);
        true
    }
}

/// Whether the MP4 file has a sound track. A pipeline with a sound output that gets no
/// data never ends, so a silent video is played without one.
fn has_sound(file: impl Read + Seek) -> bool {
    find_sound(file).unwrap_or(true)
}

/// Look through the `moov` box, which may be at either end of the file.
fn find_sound(mut file: impl Read + Seek) -> Option<bool> {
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
            // A handler box: "hdlr", version and flags, a zero word, then the kind.
            return Some(
                moov.windows(16)
                    .any(|w| &w[..4] == b"hdlr" && &w[12..] == b"soun"),
            );
        }
        file.seek(SeekFrom::Current(i64::try_from(body).ok()?))
            .ok()?;
    }
}

/// The pipeline for one MP4 file; `hardware` uses the Pi's video chip.
fn description(hardware: bool, sound: bool) -> String {
    let video = if hardware {
        "h264parse ! v4l2h264dec ! v4l2convert"
    } else {
        "decodebin ! videoconvert ! videoscale"
    };
    let audio = if sound {
        " d. ! audio/mpeg ! queue ! decodebin ! audioconvert ! audioresample ! \
         volume name=vol ! alsasink"
    } else {
        ""
    };
    format!(
        "filesrc name=src ! qtdemux name=d \
         d. ! video/x-h264 ! queue ! {video} ! ximagesink name=sink force-aspect-ratio=true{audio}"
    )
}

/// Take the text out of a GError and free it.
fn message(api: &Api, error: *mut GError) -> String {
    if error.is_null() {
        return "GStreamer".into();
    }
    // SAFETY: a GError from GStreamer, freed once.
    unsafe {
        let text = CStr::from_ptr((*error).message)
            .to_string_lossy()
            .into_owned();
        (api.g_error_free)(error);
        text
    }
}

pub struct Video {
    api: &'static Api,
    pipeline: Ptr,
    sink: Ptr,
    volume: Ptr,
    bus: Ptr,
    paused: bool,
}

/// What the video did since the last call.
pub enum State {
    Running,
    Ended,
    Failed(String),
}

impl Video {
    /// Start `path`, drawing into the X window `window`.
    pub fn start(path: &Path, window: u32, volume: u32) -> Result<Self, String> {
        let api = api()?;
        let hardware = exists(api, c"v4l2h264dec") && exists(api, c"v4l2convert");
        let sound = std::fs::File::open(path).map_or(true, has_sound);
        let text = CString::new(description(hardware, sound)).map_err(|_| "pipeline")?;
        let file = CString::new(path.as_os_str().as_bytes()).map_err(|_| "bad file name")?;
        // SAFETY: valid strings; every object that comes back is checked and released in drop.
        unsafe {
            let mut error = null_mut();
            let pipeline = (api.gst_parse_launch)(text.as_ptr(), &mut error);
            if pipeline.is_null() || !error.is_null() {
                if !pipeline.is_null() {
                    (api.gst_object_unref)(pipeline);
                }
                return Err(message(api, error));
            }
            let get = |name: &CStr| (api.gst_bin_get_by_name)(pipeline, name.as_ptr());
            let (src, sink, vol) = (get(c"src"), get(c"sink"), get(c"vol"));
            (api.g_object_set)(
                src,
                c"location".as_ptr(),
                file.as_ptr(),
                null_mut::<c_char>(),
            );
            (api.gst_object_unref)(src);
            (api.gst_video_overlay_set_window_handle)(sink, window as usize);
            // The window's mouse and keys stay with rplay.
            (api.gst_video_overlay_handle_events)(sink, 0);
            let video = Video {
                api,
                pipeline,
                sink,
                volume: vol,
                bus: (api.gst_element_get_bus)(pipeline),
                paused: false,
            };
            video.set_volume(volume);
            if (api.gst_element_set_state)(pipeline, STATE_PLAYING) == 0 {
                return Err(match video.state() {
                    State::Failed(e) => e,
                    _ => tr("video tidak dapat diputar", "cannot play this video").into(),
                });
            }
            Ok(video)
        }
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        let state = if paused { STATE_PAUSED } else { STATE_PLAYING };
        // SAFETY: our own pipeline.
        unsafe { (self.api.gst_element_set_state)(self.pipeline, state) };
    }

    /// Position and length in milliseconds; 0 while unknown.
    pub fn times(&self) -> (u64, u64) {
        let (mut pos, mut len) = (0i64, 0i64);
        // SAFETY: our own pipeline and two valid pointers.
        unsafe {
            (self.api.gst_element_query_position)(self.pipeline, FORMAT_TIME, &mut pos);
            (self.api.gst_element_query_duration)(self.pipeline, FORMAT_TIME, &mut len);
        }
        (pos.max(0) as u64 / 1_000_000, len.max(0) as u64 / 1_000_000)
    }

    pub fn seek(&self, ms: u64) {
        let end = self.times().1.saturating_sub(500);
        let to = if end > 0 { ms.min(end) } else { ms };
        // SAFETY: our own pipeline.
        unsafe {
            (self.api.gst_element_seek_simple)(
                self.pipeline,
                FORMAT_TIME,
                SEEK_FLAGS,
                to as i64 * 1_000_000,
            )
        };
    }

    /// 0 to 100, with the same curve as the music.
    pub fn set_volume(&self, volume: u32) {
        if self.volume.is_null() {
            return;
        }
        let gain = f64::from(volume.min(100)).powi(2) / 10000.0;
        // SAFETY: the `volume` property of the volume element is a double.
        unsafe {
            (self.api.g_object_set)(self.volume, c"volume".as_ptr(), gain, null_mut::<c_char>())
        };
    }

    /// Draw the last frame again, after the window was covered.
    pub fn expose(&self) {
        // SAFETY: our own sink.
        unsafe { (self.api.gst_video_overlay_expose)(self.sink) };
    }

    pub fn state(&self) -> State {
        let api = self.api;
        // SAFETY: our own bus; each message is released once. Both kinds are asked for at
        // once, because the bus throws away what was not asked for.
        unsafe {
            let msg = (api.gst_bus_pop_filtered)(self.bus, MESSAGE_EOS | MESSAGE_ERROR);
            if msg.is_null() {
                return State::Running;
            }
            let state = if (*msg.cast::<GstMessage>()).kind == MESSAGE_ERROR {
                let (mut error, mut debug) = (null_mut(), null_mut());
                (api.gst_message_parse_error)(msg, &mut error, &mut debug);
                (api.g_free)(debug.cast());
                State::Failed(message(api, error))
            } else {
                State::Ended
            };
            (api.gst_mini_object_unref)(msg);
            state
        }
    }
}

impl Drop for Video {
    fn drop(&mut self) {
        // SAFETY: stopped first, then every reference we hold is released once.
        unsafe {
            (self.api.gst_element_set_state)(self.pipeline, STATE_NULL);
            for object in [self.sink, self.volume, self.bus, self.pipeline] {
                if !object.is_null() {
                    (self.api.gst_object_unref)(object);
                }
            }
        }
    }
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

    #[test]
    fn sound_track_is_found() {
        let file = |kind: &[u8]| {
            let mut hdlr = vec![0; 8];
            hdlr.extend_from_slice(kind);
            let mut f = atom(b"mdat", &[1; 100]);
            f.extend(atom(b"moov", &atom(b"hdlr", &hdlr)));
            std::io::Cursor::new(f)
        };
        assert!(has_sound(file(b"soun")));
        assert!(!has_sound(file(b"vide")));
    }
}
