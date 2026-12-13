//! Optional vgmstream decode backend.
//!
//! Compiled only with `--features vgmstream`, which builds the vendored release under
//! `third_party/vgmstream` into this crate. This is decode-only: it returns mono f32 samples and
//! never opens an output device. The C API expects a `libstreamfile_t`; the table below serves the
//! payload from memory, because the host hands decoders bytes rather than a path.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::Arc;

use super::media_decode::Decoded;

const SFMT_FLOAT: c_int = 4;

#[repr(C)]
struct StreamFile {
    user_data: *mut c_void,
    read: Option<unsafe extern "C" fn(*mut c_void, *mut u8, i64, c_int) -> c_int>,
    get_size: Option<unsafe extern "C" fn(*mut c_void) -> i64>,
    get_name: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    open: Option<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut StreamFile>,
    close: Option<unsafe extern "C" fn(*mut StreamFile)>,
}

struct MemoryFile {
    data: Arc<[u8]>,
    name: CString,
}

#[repr(C)]
struct Config {
    disable_config_override: u8,
    allow_play_forever: u8,
    play_forever: u8,
    ignore_loop: u8,
    force_loop: u8,
    really_force_loop: u8,
    ignore_fade: u8,
    loop_count: f64,
    fade_time: f64,
    fade_delay: f64,
    stereo_track: c_int,
    auto_downmix_channels: c_int,
    force_sfmt: c_int,
}

#[repr(C)]
struct Format {
    channels: c_int,
    sample_rate: c_int,
    sample_format: c_int,
    sample_size: c_int,
    channel_layout: u32,
    subsong_index: c_int,
    subsong_count: c_int,
    input_channels: c_int,
    stream_samples: i64,
    loop_start: i64,
    loop_end: i64,
    loop_flag: u8,
    play_forever: u8,
    play_samples: i64,
    stream_bitrate: c_int,
    codec_name: [c_char; 128],
    layout_name: [c_char; 128],
    meta_name: [c_char; 128],
    stream_name: [c_char; 256],
    format_id: c_int,
}

#[repr(C)]
struct Decoder {
    buf: *mut c_void,
    buf_samples: c_int,
    buf_bytes: c_int,
    done: u8,
}

#[repr(C)]
struct Lib {
    priv_data: *mut c_void,
    format: *mut Format,
    decoder: *mut Decoder,
}

unsafe extern "C" {
    fn libvgmstream_create(
        streamfile: *mut StreamFile,
        subsong: c_int,
        config: *mut Config,
    ) -> *mut Lib;
    fn libvgmstream_render(lib: *mut Lib) -> c_int;
    fn libvgmstream_free(lib: *mut Lib);
    fn libstreamfile_close(streamfile: *mut StreamFile);
}

unsafe extern "C" fn memory_read(
    user_data: *mut c_void,
    dst: *mut u8,
    offset: i64,
    length: c_int,
) -> c_int {
    let file = &*(user_data as *const MemoryFile);
    let Ok(offset) = usize::try_from(offset) else {
        return 0;
    };
    let Ok(length) = usize::try_from(length) else {
        return 0;
    };
    if offset >= file.data.len() || length == 0 {
        return 0;
    }
    let take = length.min(file.data.len() - offset);
    std::ptr::copy_nonoverlapping(file.data.as_ptr().add(offset), dst, take);
    take as c_int
}

unsafe extern "C" fn memory_size(user_data: *mut c_void) -> i64 {
    let file = &*(user_data as *const MemoryFile);
    file.data.len() as i64
}

unsafe extern "C" fn memory_name(user_data: *mut c_void) -> *const c_char {
    let file = &*(user_data as *const MemoryFile);
    file.name.as_ptr()
}

unsafe extern "C" fn memory_open(
    user_data: *mut c_void,
    filename: *const c_char,
) -> *mut StreamFile {
    let file = &*(user_data as *const MemoryFile);
    if filename.is_null() || CStr::from_ptr(filename) != file.name.as_c_str() {
        return std::ptr::null_mut();
    }
    make_streamfile(Arc::clone(&file.data), file.name.clone())
}

unsafe extern "C" fn memory_close(streamfile: *mut StreamFile) {
    if streamfile.is_null() {
        return;
    }
    drop(Box::from_raw((*streamfile).user_data as *mut MemoryFile));
    drop(Box::from_raw(streamfile));
}

fn make_streamfile(data: Arc<[u8]>, name: CString) -> *mut StreamFile {
    let file = Box::new(MemoryFile { data, name });
    let streamfile = Box::new(StreamFile {
        user_data: Box::into_raw(file) as *mut c_void,
        read: Some(memory_read),
        get_size: Some(memory_size),
        get_name: Some(memory_name),
        open: Some(memory_open),
        close: Some(memory_close),
    });
    Box::into_raw(streamfile)
}

/// Decode one media payload to mono f32 samples at its source rate.
///
/// `name` is the source's own name when the caller has one. vgmstream reads the extension as a
/// format hint and reopens the same name while opening a stream, so the in-memory table serves
/// that reopen; companion files it asks for do not exist here and are refused.
pub fn decode(bytes: &[u8], name: &str) -> Result<Decoded, String> {
    if bytes.is_empty() {
        return Err("vgmstream was handed an empty payload".to_string());
    }
    let name = CString::new(name)
        .ok()
        .filter(|name| !name.is_empty())
        // An extensionless name is what a buffer source has; vgmstream's RIFF and several other
        // parsers accept one, while an invented `.bin` would be an extension they reject.
        .unwrap_or_else(|| CString::new("memory").expect("the fixed name has no interior NUL"));
    let data: Arc<[u8]> = Arc::from(bytes.to_vec());
    let streamfile = make_streamfile(Arc::clone(&data), name);
    let mut config = Config {
        disable_config_override: 0,
        allow_play_forever: 0,
        play_forever: 0,
        ignore_loop: 0,
        force_loop: 0,
        really_force_loop: 0,
        ignore_fade: 0,
        loop_count: 1.0,
        fade_time: 0.0,
        fade_delay: 0.0,
        stereo_track: 0,
        auto_downmix_channels: 0,
        force_sfmt: SFMT_FLOAT,
    };
    let lib = unsafe { libvgmstream_create(streamfile, 0, &mut config) };
    unsafe { libstreamfile_close(streamfile) };
    if lib.is_null() {
        return Err("vgmstream does not recognize this stream".to_string());
    }

    let result = unsafe { drain(lib) };
    unsafe { libvgmstream_free(lib) };
    result
}

unsafe fn drain(lib: *mut Lib) -> Result<Decoded, String> {
    let format = (*lib).format;
    let decoder = (*lib).decoder;
    if format.is_null() || decoder.is_null() {
        return Err("vgmstream opened the stream without a format".to_string());
    }
    let channels = (*format).channels;
    let rate = (*format).sample_rate;
    if channels <= 0 || rate <= 0 {
        return Err("vgmstream reported no channels or sample rate".to_string());
    }
    if (*format).sample_format != SFMT_FLOAT || (*format).sample_size != 4 {
        return Err("vgmstream did not produce float samples".to_string());
    }
    let channels = channels as usize;

    let mut samples = Vec::new();
    let mut silent_rounds = 0u32;
    loop {
        let render = libvgmstream_render(lib);
        if render < 0 {
            return Err("vgmstream could not decode this stream".to_string());
        }
        let decoder = (*lib).decoder;
        if decoder.is_null() {
            break;
        }
        let frames = (*decoder).buf_samples.max(0) as usize;
        let done = (*decoder).done != 0;
        if frames > 0 && !(*decoder).buf.is_null() {
            let interleaved =
                std::slice::from_raw_parts((*decoder).buf as *const f32, frames * channels);
            for frame in interleaved.chunks_exact(channels) {
                samples.push(frame.iter().sum::<f32>() / channels as f32);
            }
        }
        if done {
            break;
        }
        // `buf_samples` 0 is legal between blocks, but a decoder that never advances is not a
        // stream this host should wait on.
        silent_rounds = if frames == 0 { silent_rounds + 1 } else { 0 };
        if silent_rounds > 1_000 {
            return Err("vgmstream stopped producing samples before the stream ended".to_string());
        }
    }

    if samples.is_empty() {
        return Err("vgmstream produced no audio samples".to_string());
    }
    Ok(Decoded::whole(rate as u32, samples))
}
