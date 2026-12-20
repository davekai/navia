//! looping motion art decoded with FFmpeg for the GPUI app, hardware paths first.

mod clip;
mod decode;
mod player;
mod probe;

pub use clip::{Arriving, Clip};
pub use decode::{Decoder, Frame, HwPath, set_d3d11_device};
pub use player::{AHEAD, Player};
pub use probe::{Probe, probe, probed};
