//! one looping clip on its own decode thread, a few pictures ahead of the one shown. the thread waits when it's ahead,
//! so a paused player costs nothing but the pictures it holds. a released player lets its decoder go and keeps the
//! time it was at, to open the file again there.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::{Clip, Decoder, Frame, HwPath};

/// pictures decoded ahead of the one shown.
pub const AHEAD: usize = 2;

struct State {
    frames: VecDeque<Frame>,
    /// false once released: the decoder goes and only `resume_at` is kept.
    open: bool,
    /// seconds into the clip of the last picture taken, where a reopen carries on.
    resume_at: f64,
    /// seconds one pass of the clip lasts, 0 until it's open. picture times go on counting past it.
    len: f64,
    stop: bool,
    path: Option<HwPath>,
    failed: Option<String>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    /// ends a wait for more of an arriving clip, on a release or a stop.
    interrupt: Arc<AtomicBool>,
    /// called on the decode thread after each picture is ready.
    ready: Box<dyn Fn() + Send + Sync>,
}

pub struct Player {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    /// starts decoding `clip` from `at` seconds with the first of `paths` that works. `ready` runs on the decode thread
    /// whenever a picture is waiting.
    pub fn new(clip: Clip, at: f64, paths: Vec<HwPath>, threads: u32, ready: impl Fn() + Send + Sync + 'static) -> std::io::Result<Player> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { frames: VecDeque::new(), open: true, resume_at: at, len: 0.0, stop: false, path: None, failed: None }),
            wake: Condvar::new(),
            interrupt: Arc::default(),
            ready: Box::new(ready),
        });
        let inner = shared.clone();
        let thread = std::thread::Builder::new().name("motion video".into()).spawn(move || run(inner, clip, paths, threads))?;
        Ok(Player { shared, thread: Some(thread) })
    }

    /// the clip time of the next picture, once it's decoded.
    pub fn next_time(&self) -> Option<f64> {
        self.shared.state.lock().ok()?.frames.front().map(|f| f.time)
    }

    /// seconds one pass of the clip lasts, once open.
    pub fn loop_len(&self) -> Option<f64> {
        self.shared.state.lock().ok().map(|s| s.len).filter(|len| *len > 0.0)
    }

    /// takes the next picture, and the thread decodes another in its place.
    pub fn pop(&self) -> Option<Frame> {
        let mut state = self.shared.state.lock().ok()?;
        let frame = state.frames.pop_front()?;
        state.resume_at = frame.time;
        self.shared.wake.notify_all();
        Some(frame)
    }

    /// lets the decoder and its pictures go, keeping where it was.
    pub fn release(&self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.open = false;
            self.shared.interrupt.store(true, Ordering::Relaxed);
            self.shared.wake.notify_all();
        }
    }

    /// opens the file again after a release, at the time it was let go.
    pub fn reopen(&self) {
        if let Ok(mut state) = self.shared.state.lock()
            && !state.open
        {
            state.open = true;
            state.failed = None;
            self.shared.wake.notify_all();
        }
    }

    pub fn is_open(&self) -> bool {
        self.shared.state.lock().is_ok_and(|s| s.open)
    }

    /// the path decoding now, once open.
    pub fn path(&self) -> Option<HwPath> {
        self.shared.state.lock().ok()?.path
    }

    /// why the file couldn't be opened or decoded, until the next reopen.
    pub fn failed(&self) -> Option<String> {
        self.shared.state.lock().ok()?.failed.clone()
    }
}

impl Drop for Player {
    /// stops the thread and waits for it, so no decoder is still running when the process exits.
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.stop = true;
            self.shared.interrupt.store(true, Ordering::Relaxed);
            self.shared.wake.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(shared: Arc<Shared>, clip: Clip, paths: Vec<HwPath>, threads: u32) {
    let mut decoder: Option<Decoder> = None;
    loop {
        let (open, resume_at) = {
            let Ok(mut state) = shared.state.lock() else { return };
            loop {
                if state.stop {
                    break;
                }
                let busy = if state.open { state.failed.is_none() && (decoder.is_none() || state.frames.len() < AHEAD) } else { decoder.is_some() || !state.frames.is_empty() };
                if busy {
                    break;
                }
                state = match shared.wake.wait(state) {
                    Ok(s) => s,
                    Err(_) => return,
                };
            }
            if state.stop {
                break;
            }
            if !state.open {
                state.frames.clear();
                shared.interrupt.store(false, Ordering::Relaxed);
            }
            (state.open, state.resume_at)
        };
        if !open {
            decoder = None;
            continue;
        }
        if decoder.is_none() {
            let opened = Decoder::open_clip(&clip, &paths, threads, &shared.interrupt).and_then(|mut d| {
                if resume_at > 0.0 {
                    d.seek(resume_at)?;
                }
                Ok(d)
            });
            let Ok(mut state) = shared.state.lock() else { return };
            match opened {
                Ok(d) => {
                    state.path = Some(d.path());
                    decoder = Some(d);
                }
                // released or stopped on the way, not broken.
                Err(_) if shared.interrupt.swap(false, Ordering::Relaxed) => continue,
                Err(e) => {
                    state.failed = Some(e);
                    continue;
                }
            }
        }
        let Some(d) = decoder.as_mut() else { continue };
        let next = d.next();
        {
            let Ok(mut state) = shared.state.lock() else { return };
            state.len = d.loop_len();
            match next {
                // a release that came while decoding drops the picture with the rest.
                Ok(frame) if state.open => state.frames.push_back(frame),
                Ok(_) => {}
                Err(e) => {
                    if !shared.interrupt.swap(false, Ordering::Relaxed) {
                        state.failed = Some(e);
                    }
                    drop(state);
                    decoder = None;
                    continue;
                }
            }
        }
        (shared.ready)();
    }
    drop(decoder);
}
