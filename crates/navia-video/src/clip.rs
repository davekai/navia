//! where a clip's bytes come from: a file, or one still being written, which FFmpeg reads in order as it grows.

use std::ffi::{CString, c_void};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ffmpeg_sys_next as ff;

use crate::decode::check;

/// a file still being written.
pub trait Arriving: Send + Sync {
    /// the file once all of it is there.
    fn whole(&self) -> Option<PathBuf>;
    /// reads it from its start, waiting for bytes still on their way until `stop`.
    fn reader(&self, stop: Arc<AtomicBool>) -> std::io::Result<Box<dyn Read + Send>>;
}

#[derive(Clone)]
pub enum Clip {
    File(PathBuf),
    Arriving(Arc<dyn Arriving>),
}

impl Clip {
    pub fn whole(&self) -> Option<PathBuf> {
        match self {
            Clip::File(file) => Some(file.clone()),
            Clip::Arriving(arriving) => arriving.whole(),
        }
    }
}

type Reader = Box<dyn Read + Send>;

/// a clip opened by FFmpeg.
pub(crate) struct Input {
    pub format: *mut ff::AVFormatContext,
    /// set while the file is read as it arrives.
    pipe: Option<(*mut ff::AVIOContext, *mut Reader)>,
}

const PIPE_BUFFER: usize = 64 * 1024;

impl Input {
    pub fn open(clip: &Clip, stop: &Arc<AtomicBool>) -> Result<Input, String> {
        match (clip.whole(), clip) {
            (Some(file), _) => Self::file(&file),
            (None, Clip::Arriving(arriving)) => Self::pipe(arriving.reader(stop.clone()).map_err(|e| e.to_string())?),
            (None, Clip::File(_)) => Err("no file".into()),
        }
    }

    pub fn file(file: &Path) -> Result<Input, String> {
        let path = CString::new(file.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut format = ptr::null_mut();
        check(unsafe { ff::avformat_open_input(&mut format, path.as_ptr(), ptr::null(), ptr::null_mut()) }, "open")?;
        Ok(Input { format, pipe: None })
    }

    /// not seekable: asked to, the demuxer would read every fragment before the first picture.
    fn pipe(reader: Reader) -> Result<Input, String> {
        unsafe {
            let reader = Box::into_raw(Box::new(reader));
            let buffer = ff::av_malloc(PIPE_BUFFER) as *mut u8;
            let io = ff::avio_alloc_context(buffer, PIPE_BUFFER as i32, 0, reader as *mut c_void, Some(read), None, None);
            let mut input = Input { format: ptr::null_mut(), pipe: Some((io, reader)) };
            if io.is_null() {
                ff::av_free(buffer as *mut c_void);
                return Err("no reader".into());
            }
            (*io).seekable = 0;
            let mut format = ff::avformat_alloc_context();
            (*format).pb = io;
            // a failed open frees the context, not the reader.
            check(ff::avformat_open_input(&mut format, ptr::null(), ptr::null(), ptr::null_mut()), "open")?;
            input.format = format;
            Ok(input)
        }
    }

    /// read as it arrives, so it can't go back.
    pub fn arriving(&self) -> bool {
        self.pipe.is_some()
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            ff::avformat_close_input(&mut self.format);
            if let Some((mut io, reader)) = self.pipe.take() {
                if !io.is_null() {
                    ff::av_freep(&mut (*io).buffer as *mut *mut u8 as *mut c_void);
                    ff::avio_context_free(&mut io);
                }
                drop(Box::from_raw(reader));
            }
        }
    }
}

unsafe extern "C" fn read(reader: *mut c_void, buf: *mut u8, len: i32) -> i32 {
    let (reader, buf) = unsafe { (&mut *(reader as *mut Reader), std::slice::from_raw_parts_mut(buf, len.max(0) as usize)) };
    match reader.read(buf) {
        Ok(0) => ff::AVERROR_EOF,
        Ok(got) => got as i32,
        Err(_) => ff::AVERROR_EXIT,
    }
}
