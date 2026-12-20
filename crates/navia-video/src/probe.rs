//! which codecs this machine decodes in hardware, read once by decoding a tiny clip of each.

use std::path::PathBuf;
use std::sync::OnceLock;

use crate::{Decoder, HwPath};

const HEVC: &[u8] = include_bytes!("probe/hevc-main10.mp4");
const H264: &[u8] = include_bytes!("probe/h264.mp4");

/// the first hardware path that decodes each codec, `None` where none does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// HEVC Main 10, the codec of every HEVC motion variant.
    pub hevc: Option<HwPath>,
    pub h264: Option<HwPath>,
}

static PROBED: OnceLock<Probe> = OnceLock::new();

/// the answer once `probe` has run, without waiting.
pub fn probed() -> Option<Probe> {
    PROBED.get().copied()
}

/// decodes both clips with each hardware path, once a run. takes a few hundred ms the first time (a hardware
/// device opens), so call it off the main thread.
pub fn probe() -> Probe {
    *PROBED.get_or_init(|| {
        Probe { hevc: first_path(HEVC, "hevc"), h264: first_path(H264, "h264") }
    })
}

fn first_path(clip: &[u8], name: &str) -> Option<HwPath> {
    let file: PathBuf = std::env::temp_dir().join(format!("navia-video-probe-{}-{name}.mp4", std::process::id()));
    std::fs::write(&file, clip).ok()?;
    let found = HwPath::hardware().iter().copied().find(|path| Decoder::open(&file, &[*path], 1).is_ok());
    let _ = std::fs::remove_file(&file);
    found
}
