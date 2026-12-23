//! Safe Rust access to the Clipwright C media layer.
//!
//! `probe` reads metadata for a media file. `FrameDecoder` decodes the video
//! frame at a given time as RGBA pixels, ready for display.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

mod ffi {
    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    pub struct CwInfo {
        pub duration: f64,
        pub width: i32,
        pub height: i32,
        pub fps: f64,
        pub has_video: i32,
        pub has_audio: i32,
    }

    #[repr(C)]
    pub struct CwDecoder {
        _private: [u8; 0],
    }

    extern "C" {
        pub fn cw_probe(path: *const std::ffi::c_char, info: *mut CwInfo) -> i32;
        pub fn cw_decoder_open(path: *const std::ffi::c_char) -> *mut CwDecoder;
        pub fn cw_decoder_close(dec: *mut CwDecoder);
        pub fn cw_decoder_frame_at(
            dec: *mut CwDecoder,
            t: f64,
            rgba: *mut u8,
            out_w: i32,
            out_h: i32,
        ) -> i32;
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_video: bool,
    pub has_audio: bool,
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MediaError {
    #[error("path contains an interior NUL byte")]
    BadPath,
    #[error("could not open media file")]
    Open,
    #[error("file has no video stream")]
    NoVideo,
    #[error("could not decode a frame")]
    Decode,
}

fn c_path(path: &Path) -> Result<CString, MediaError> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| MediaError::BadPath)
}

/// Reads duration, frame size, frame rate and stream presence.
pub fn probe(path: &Path) -> Result<MediaInfo, MediaError> {
    let cpath = c_path(path)?;
    let mut raw = ffi::CwInfo::default();
    // SAFETY: `cpath` is a valid NUL-terminated string and `raw` is a valid out-pointer.
    let status = unsafe { ffi::cw_probe(cpath.as_ptr(), &mut raw) };
    if status != 0 {
        return Err(MediaError::Open);
    }
    Ok(MediaInfo {
        duration: raw.duration,
        width: raw.width.max(0) as u32,
        height: raw.height.max(0) as u32,
        fps: raw.fps,
        has_video: raw.has_video != 0,
        has_audio: raw.has_audio != 0,
    })
}

/// Decodes frames from one file. Keep one decoder per source while previewing,
/// because sequential frames decode much faster than repeated seeks.
pub struct FrameDecoder {
    ptr: NonNull<ffi::CwDecoder>,
}

// SAFETY: the C decoder holds no thread-local state. We only ever use it through
// `&mut self`, so it is never accessed from two threads at once.
unsafe impl Send for FrameDecoder {}

impl FrameDecoder {
    pub fn open(path: &Path) -> Result<Self, MediaError> {
        let cpath = c_path(path)?;
        // SAFETY: `cpath` is valid for the duration of the call.
        let raw = unsafe { ffi::cw_decoder_open(cpath.as_ptr()) };
        NonNull::new(raw)
            .map(|ptr| Self { ptr })
            .ok_or(MediaError::NoVideo)
    }

    /// Returns the frame at `t` seconds as RGBA bytes, scaled to `width` x `height`.
    pub fn frame_at(&mut self, t: f64, width: u32, height: u32) -> Result<Vec<u8>, MediaError> {
        let len = (width as usize) * (height as usize) * 4;
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` holds exactly width*height*4 bytes, the size the C side writes.
        let status = unsafe {
            ffi::cw_decoder_frame_at(
                self.ptr.as_ptr(),
                t,
                buf.as_mut_ptr(),
                width as i32,
                height as i32,
            )
        };
        if status == 0 {
            Ok(buf)
        } else {
            Err(MediaError::Decode)
        }
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        // SAFETY: `ptr` came from `cw_decoder_open` and is freed exactly once here.
        unsafe { ffi::cw_decoder_close(self.ptr.as_ptr()) };
    }
}
