//! the compressor and the reverb. they run first in the equalizer's chain: compressor, reverb, then
//! preamp, filters, mono, crossfeed, balance and the limiter. neither allocates while processing,
//! both follow the output rate, and both cost nothing once off and settled.

use std::f64::consts::{LN_10, TAU};

/// how fast an effect fades in, out, or to new settings.
const FADE_TAU_S: f64 = 0.03;
/// filter and detector state below this is flushed to zero, so it never turns subnormal.
const FLUSH: f64 = 1e-30;

fn approach(current: &mut f64, target: f64, k: f64, snap: f64) {
    *current += (target - *current) * k;
    if (*current - target).abs() <= snap {
        *current = target;
    }
}

/// one-pole coefficient for a time constant in seconds, per sample.
fn per_sample(tau_s: f64, rate: f64) -> f64 {
    1.0 - (-1.0 / (tau_s * rate)).exp()
}

fn flush(v: &mut f64) {
    if v.abs() < FLUSH || !v.is_finite() {
        *v = 0.0;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompressorPreset {
    /// gentle, keeps the music's swing.
    Light,
    Medium,
    /// evens out loud and quiet parts for listening at low volume.
    Night,
}

/// a preset's static curve and timing. levels are RMS in dBFS, so a full-scale sine is -3 dB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorCurve {
    pub threshold_db: f64,
    pub ratio: f64,
    pub knee_db: f64,
    pub makeup_db: f64,
    /// the fast path follows peaks and lets go quickly.
    pub attack_ms: f64,
    pub release_ms: f64,
    /// the slow path follows the program's average and sets a floor the fast path rides on,
    /// so a long loud passage recovers slowly instead of pumping.
    pub slow_attack_ms: f64,
    pub slow_release_ms: f64,
}

impl CompressorPreset {
    pub const ALL: [Self; 3] = [Self::Light, Self::Medium, Self::Night];

    pub fn curve(self) -> CompressorCurve {
        match self {
            Self::Light => CompressorCurve { threshold_db: -20.0, ratio: 2.0, knee_db: 12.0, makeup_db: 3.0, attack_ms: 15.0, release_ms: 150.0, slow_attack_ms: 400.0, slow_release_ms: 1500.0 },
            Self::Medium => CompressorCurve { threshold_db: -26.0, ratio: 3.0, knee_db: 12.0, makeup_db: 6.0, attack_ms: 12.0, release_ms: 150.0, slow_attack_ms: 400.0, slow_release_ms: 2000.0 },
            Self::Night => CompressorCurve { threshold_db: -32.0, ratio: 4.0, knee_db: 14.0, makeup_db: 9.0, attack_ms: 10.0, release_ms: 200.0, slow_attack_ms: 300.0, slow_release_ms: 2500.0 },
        }
    }
}

impl CompressorCurve {
    /// gain reduction in dB for a steady level, with a quadratic soft knee.
    pub fn reduction_db(&self, level_db: f64) -> f64 {
        reduction(level_db, self.threshold_db, 1.0 - 1.0 / self.ratio, self.knee_db)
    }

    /// the steady output level for a steady input level, makeup included.
    pub fn output_db(&self, level_db: f64) -> f64 {
        level_db - self.reduction_db(level_db) + self.makeup_db
    }
}

fn reduction(level_db: f64, threshold: f64, slope: f64, knee: f64) -> f64 {
    let over = level_db - threshold;
    if 2.0 * over <= -knee {
        0.0
    } else if 2.0 * over >= knee {
        slope * over
    } else {
        slope * (over + knee / 2.0).powi(2) / (2.0 * knee)
    }
}

/// sidechain high-pass, two Butterworth sections, so kick drums and bass don't drive the gain.
const DETECT_HP_HZ: f64 = 100.0;
const DETECT_HP_Q: f64 = std::f64::consts::FRAC_1_SQRT_2;
/// RMS window of the level detector.
const DETECT_TAU_S: f64 = 0.01;
/// below this the detector reads silence.
const DETECT_FLOOR: f64 = 1e-12;

#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl Biquad {
    fn highpass(freq: f64, q: f64, rate: f64) -> Self {
        let w0 = TAU * freq.min(rate * 0.45) / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self { b0: (1.0 + cos) / 2.0 / a0, b1: -(1.0 + cos) / a0, b2: (1.0 + cos) / 2.0 / a0, a1: -2.0 * cos / a0, a2: (1.0 - alpha) / a0 }
    }

    fn run(&self, z: &mut [f64; 2], x: f64) -> f64 {
        let y = self.b0 * x + z[0];
        z[0] = self.b1 * x - self.a1 * y + z[1];
        z[1] = self.b2 * x - self.a2 * y;
        y
    }
}

/// a feed-forward RMS compressor, stereo-linked, with a soft knee and two-speed release.
pub(crate) struct Compressor {
    rate: f64,
    target: Option<CompressorPreset>,
    /// the preset whose timing runs, kept while fading out.
    running: CompressorPreset,
    threshold: f64,
    slope: f64,
    knee: f64,
    makeup: f64,
    /// 0 is off, 1 is fully on. the gain in dB scales with it.
    depth: f64,
    hp: Biquad,
    /// per channel, per section.
    hp_z: [[[f64; 2]; 2]; 2],
    mean_square: f64,
    slow: f64,
    fast: f64,
    detect: f64,
    attack: f64,
    release: f64,
    slow_attack: f64,
    slow_release: f64,
}

impl Compressor {
    pub(crate) fn new() -> Self {
        let c = CompressorPreset::Light.curve();
        Self {
            rate: 0.0,
            target: None,
            running: CompressorPreset::Light,
            threshold: c.threshold_db,
            slope: 1.0 - 1.0 / c.ratio,
            knee: c.knee_db,
            makeup: c.makeup_db,
            depth: 0.0,
            hp: Biquad::default(),
            hp_z: [[[0.0; 2]; 2]; 2],
            mean_square: 0.0,
            slow: 0.0,
            fast: 0.0,
            detect: 0.0,
            attack: 0.0,
            release: 0.0,
            slow_attack: 0.0,
            slow_release: 0.0,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.target.is_none() && self.depth == 0.0
    }

    pub(crate) fn set_target(&mut self, target: Option<CompressorPreset>) {
        self.target = target;
        if let Some(p) = target {
            if self.depth == 0.0 {
                self.snap_curve(p);
            }
            self.running = p;
            self.set_timing();
        }
    }

    /// rate change: rebuild everything and jump to the target, since the stream restarts anyway.
    pub(crate) fn configure(&mut self, rate: f64) {
        self.rate = rate;
        self.hp = Biquad::highpass(DETECT_HP_HZ, DETECT_HP_Q, rate);
        self.detect = per_sample(DETECT_TAU_S, rate);
        if let Some(p) = self.target {
            self.running = p;
            self.snap_curve(p);
        }
        self.depth = if self.target.is_some() { 1.0 } else { 0.0 };
        self.set_timing();
        self.reset();
    }

    fn set_timing(&mut self) {
        if self.rate == 0.0 {
            return;
        }
        let c = self.running.curve();
        self.attack = per_sample(c.attack_ms / 1000.0, self.rate);
        self.release = per_sample(c.release_ms / 1000.0, self.rate);
        self.slow_attack = per_sample(c.slow_attack_ms / 1000.0, self.rate);
        self.slow_release = per_sample(c.slow_release_ms / 1000.0, self.rate);
    }

    fn snap_curve(&mut self, p: CompressorPreset) {
        let c = p.curve();
        self.threshold = c.threshold_db;
        self.slope = 1.0 - 1.0 / c.ratio;
        self.knee = c.knee_db;
        self.makeup = c.makeup_db;
    }

    pub(crate) fn reset(&mut self) {
        self.hp_z = [[[0.0; 2]; 2]; 2];
        self.mean_square = 0.0;
        self.slow = 0.0;
        self.fast = 0.0;
    }

    /// interleaved stereo, `frames` long.
    pub(crate) fn process(&mut self, block: &mut [f64], frames: usize) {
        if self.is_idle() || self.rate == 0.0 || frames == 0 {
            return;
        }
        let k = 1.0 - (-(frames as f64) / (self.rate * FADE_TAU_S)).exp();
        let curve = self.running.curve();
        let (depth_a, makeup_a) = (self.depth, self.makeup);
        approach(&mut self.depth, if self.target.is_some() { 1.0 } else { 0.0 }, k, 1e-4);
        approach(&mut self.threshold, curve.threshold_db, k, 1e-3);
        approach(&mut self.slope, 1.0 - 1.0 / curve.ratio, k, 1e-5);
        approach(&mut self.knee, curve.knee_db, k, 1e-3);
        approach(&mut self.makeup, curve.makeup_db, k, 1e-3);
        let n = frames as f64;
        let (depth_step, makeup_step) = ((self.depth - depth_a) / n, (self.makeup - makeup_a) / n);
        let (threshold, slope, knee) = (self.threshold, self.slope, self.knee);
        let (hp, detect) = (self.hp, self.detect);
        let (attack, release, slow_attack, slow_release) = (self.attack, self.release, self.slow_attack, self.slow_release);
        let (mut ms, mut slow, mut fast, mut z) = (self.mean_square, self.slow, self.fast, self.hp_z);

        for f in 0..frames {
            let (l, r) = (block[f * 2], block[f * 2 + 1]);
            let hl = hp.run(&mut z[0][0], l);
            let hl = hp.run(&mut z[0][1], hl);
            let hr = hp.run(&mut z[1][0], r);
            let hr = hp.run(&mut z[1][1], hr);
            ms += (0.5 * (hl * hl + hr * hr) - ms) * detect;
            let level = 10.0 * (ms + DETECT_FLOOR).log10();
            let want = reduction(level, threshold, slope, knee);
            slow += (want - slow) * if want > slow { slow_attack } else { slow_release };
            fast += (want - fast) * if want > fast { attack } else { release };
            let progress = (f + 1) as f64;
            let depth = depth_a + depth_step * progress;
            let makeup = makeup_a + makeup_step * progress;
            let gain = (depth * (makeup - slow.max(fast)) * (LN_10 / 20.0)).exp();
            block[f * 2] = l * gain;
            block[f * 2 + 1] = r * gain;
        }

        for v in z.iter_mut().flatten().flatten() {
            flush(v);
        }
        for v in [&mut ms, &mut slow, &mut fast] {
            flush(v);
        }
        self.hp_z = z;
        self.mean_square = ms;
        self.slow = slow;
        self.fast = fast;
        if self.target.is_none() && self.depth == 0.0 {
            self.reset();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReverbPreset {
    Room,
    Hall,
    Plate,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReverbSettings {
    pub preset: ReverbPreset,
    /// 0 to 1. 1 is as much reverb as direct sound, at equal power.
    pub mix: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReverbSpace {
    /// scales every delay. 1.0 is the largest the memory holds.
    pub size: f64,
    /// time for low and mid frequencies to fall 60 dB.
    pub decay_s: f64,
    /// the same above [`DAMP_HZ`], shorter than `decay_s` for a darker tail.
    pub high_decay_s: f64,
    pub predelay_ms: f64,
    /// early reflections against the tail, 0 for none.
    pub early: f64,
    /// the send is high-passed here, so bass stays dry and the tail stays clear.
    pub low_cut_hz: f64,
    /// allpass gain of the input diffusers.
    pub diffusion: f64,
}

impl ReverbPreset {
    pub const ALL: [Self; 3] = [Self::Room, Self::Hall, Self::Plate];

    pub fn space(self) -> ReverbSpace {
        match self {
            Self::Room => ReverbSpace { size: 0.32, decay_s: 0.6, high_decay_s: 0.35, predelay_ms: 4.0, early: 0.8, low_cut_hz: 150.0, diffusion: 0.6 },
            Self::Hall => ReverbSpace { size: 1.0, decay_s: 1.9, high_decay_s: 0.9, predelay_ms: 22.0, early: 0.5, low_cut_hz: 180.0, diffusion: 0.65 },
            Self::Plate => ReverbSpace { size: 0.5, decay_s: 1.5, high_decay_s: 1.1, predelay_ms: 8.0, early: 0.0, low_cut_hz: 220.0, diffusion: 0.72 },
        }
    }
}

/// highest output rate the reverb's memory is sized for. above it the delays get shorter.
const REVERB_MAX_RATE: f64 = 384_000.0;
const LINES: usize = 16;
/// the feedback delays at size 1.0. spread and irregular, so no two share a pattern.
const LINE_MS: [f64; LINES] = [29.7, 31.9, 35.3, 37.1, 41.3, 43.7, 47.9, 51.1, 55.3, 59.9, 63.1, 67.7, 71.9, 75.1, 81.7, 87.3];
/// signs of each line in the left and right outputs, two orthogonal Hadamard rows.
const OUT_L: [f32; LINES] = [1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0, 1.0, -1.0];
const OUT_R: [f32; LINES] = [1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0, 1.0, 1.0, -1.0, -1.0];
/// signs of each line's input. even lines take the left channel, odd lines the right.
const IN_SIGN: [f32; LINES] = [1.0, 1.0, -1.0, 1.0, 1.0, -1.0, -1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0, -1.0, -1.0];
/// input diffuser allpasses at size 1.0, four per channel.
const DIFFUSER_MS: [[f64; 4]; 2] = [[4.77, 3.59, 2.73, 1.81], [4.53, 3.71, 2.59, 1.93]];
/// smallest scale for the diffusers, so small rooms stay smooth.
const DIFFUSER_MIN_SCALE: f64 = 0.5;
/// early reflections at size 1.0, in ms and gain, per channel.
const EARLY: [[(f64, f32); 7]; 2] = [
    [(4.3, 0.84), (8.9, -0.62), (13.7, 0.53), (19.3, -0.41), (26.1, 0.33), (33.7, -0.26), (41.9, 0.20)],
    [(5.1, 0.81), (9.7, -0.64), (14.9, 0.50), (21.1, -0.43), (27.7, 0.31), (35.3, -0.27), (43.1, 0.19)],
];
const MAX_PREDELAY_MS: f64 = 30.0;
const MAX_EARLY_MS: f64 = 45.0;
/// where the decay turns from `decay_s` to `high_decay_s`, the same in Hz at every rate.
const DAMP_HZ: f64 = 4000.0;
/// a tiny constant fed into the network keeps its state from decaying into subnormal numbers,
/// which some processors handle a hundred times slower. far below anything audible.
const DENORMAL_GUARD: f32 = 1e-20;
/// the tail counts as gone below this.
const QUIET: f32 = 1e-5;

fn cap(ms: f64) -> usize {
    (ms / 1000.0 * REVERB_MAX_RATE).ceil() as usize + 2
}

fn len_at(ms: f64, rate: f64, capacity: usize) -> usize {
    ((ms / 1000.0 * rate).round() as usize).clamp(1, capacity)
}

/// a feedback delay network reverb: pre-delay with early reflections, input diffusion, then sixteen
/// delay lines mixed by a Hadamard matrix, each with a decay filter set from the space's decay times.
pub(crate) struct Reverb {
    rate: f64,
    target: Option<ReverbSettings>,
    /// the space loaded into the lines, or None when idle.
    loaded: Option<ReverbPreset>,
    send: f64,
    wet: f64,
    dry: f64,
    /// frames the tail has been silent since the send closed.
    quiet_frames: usize,
    pool: Box<[f32]>,
    line_off: [usize; LINES],
    line_cap: [usize; LINES],
    line_len: [usize; LINES],
    line_pos: [usize; LINES],
    /// each line's decay shelf, first order: b0, b1, a1.
    damp: [[f32; 3]; LINES],
    damp_z: [f32; LINES],
    diff_off: [[usize; 4]; 2],
    diff_cap: [[usize; 4]; 2],
    diff_len: [[usize; 4]; 2],
    diff_pos: [[usize; 4]; 2],
    diffusion: f32,
    tap_off: [usize; 2],
    tap_cap: usize,
    tap_write: usize,
    predelay: usize,
    early_at: [[usize; 7]; 2],
    early_gain: [[f32; 7]; 2],
    early_mix: f32,
    tail_norm: f32,
    wet_norm: f32,
    low_cut: f64,
    low_cut_z: [(f64, f64); 2],
    /// frames the network needs to empty once the send closes.
    span: usize,
}

impl Reverb {
    /// allocates the delay memory for the highest rate, zeroed. untouched pages cost no memory
    /// until the reverb first runs.
    pub(crate) fn new() -> Self {
        let mut next = 0;
        let mut take = |n: usize| {
            let at = next;
            next += n;
            at
        };
        let line_cap: [usize; LINES] = std::array::from_fn(|i| cap(LINE_MS[i]));
        let line_off: [usize; LINES] = std::array::from_fn(|i| take(line_cap[i]));
        let diff_cap: [[usize; 4]; 2] = std::array::from_fn(|c| std::array::from_fn(|i| cap(DIFFUSER_MS[c][i])));
        let diff_off: [[usize; 4]; 2] = std::array::from_fn(|c| std::array::from_fn(|i| take(diff_cap[c][i])));
        let tap_cap = cap(MAX_PREDELAY_MS + MAX_EARLY_MS);
        let tap_off = [take(tap_cap), take(tap_cap)];
        Self {
            rate: 0.0,
            target: None,
            loaded: None,
            send: 0.0,
            wet: 0.0,
            dry: 1.0,
            quiet_frames: 0,
            pool: vec![0.0f32; next].into_boxed_slice(),
            line_off,
            line_cap,
            line_len: [1; LINES],
            line_pos: [0; LINES],
            damp: [[0.0; 3]; LINES],
            damp_z: [0.0; LINES],
            diff_off,
            diff_cap,
            diff_len: [[1; 4]; 2],
            diff_pos: [[0; 4]; 2],
            diffusion: 0.0,
            tap_off,
            tap_cap,
            tap_write: 0,
            predelay: 1,
            early_at: [[1; 7]; 2],
            early_gain: [[0.0; 7]; 2],
            early_mix: 0.0,
            tail_norm: 0.0,
            wet_norm: 0.0,
            low_cut: 0.0,
            low_cut_z: [(0.0, 0.0); 2],
            span: 0,
        }
    }

    pub(crate) fn is_idle(&self) -> bool {
        self.target.is_none() && self.loaded.is_none()
    }

    pub(crate) fn set_target(&mut self, target: Option<ReverbSettings>) {
        self.target = target.filter(|t| t.mix > 0.0);
    }

    /// rate change: rebuild the space for the new rate and jump to the target.
    pub(crate) fn configure(&mut self, rate: f64) {
        self.clear();
        self.loaded = None;
        self.rate = rate;
        match self.target {
            Some(t) => {
                self.load(t.preset);
                let (dry, wet) = mix_gains(t.mix);
                (self.send, self.wet, self.dry) = (1.0, wet, dry);
            }
            None => (self.send, self.wet, self.dry) = (0.0, 0.0, 1.0),
        }
    }

    /// empties the tail, keeping the settings.
    pub(crate) fn clear(&mut self) {
        if self.loaded.is_some() {
            for i in 0..LINES {
                self.pool[self.line_off[i]..self.line_off[i] + self.line_len[i]].fill(0.0);
            }
            for c in 0..2 {
                for i in 0..4 {
                    self.pool[self.diff_off[c][i]..self.diff_off[c][i] + self.diff_len[c][i]].fill(0.0);
                }
                self.pool[self.tap_off[c]..self.tap_off[c] + self.tap_cap].fill(0.0);
            }
        }
        self.line_pos = [0; LINES];
        self.diff_pos = [[0; 4]; 2];
        self.damp_z = [0.0; LINES];
        self.tap_write = 0;
        self.low_cut_z = [(0.0, 0.0); 2];
        self.quiet_frames = 0;
    }

    fn load(&mut self, preset: ReverbPreset) {
        let rate = self.rate.min(REVERB_MAX_RATE);
        let space = preset.space();
        let size = space.size.min(1.0);
        let warp = (std::f64::consts::PI * DAMP_HZ.min(rate * 0.45) / rate).tan();
        let mut total = 0.0;
        for i in 0..LINES {
            let len = len_at(LINE_MS[i] * size, rate, self.line_cap[i]);
            self.line_len[i] = len;
            total += len as f64;
            let secs = len as f64 / rate;
            let g_low = 10f64.powf(-3.0 * secs / space.decay_s);
            let g_high = 10f64.powf(-3.0 * secs / space.high_decay_s.min(space.decay_s));
            self.damp[i] = decay_shelf(g_low, g_high, warp);
        }
        let scale = size.max(DIFFUSER_MIN_SCALE);
        for c in 0..2 {
            for i in 0..4 {
                self.diff_len[c][i] = len_at(DIFFUSER_MS[c][i] * scale, rate, self.diff_cap[c][i]);
            }
        }
        self.diffusion = space.diffusion as f32;
        self.predelay = len_at(space.predelay_ms.min(MAX_PREDELAY_MS), rate, self.tap_cap - 1);
        let mut energy = [0f32; 2];
        for c in 0..2 {
            for (j, (ms, gain)) in EARLY[c].iter().enumerate() {
                self.early_at[c][j] = (self.predelay + len_at(ms * size, rate, self.tap_cap)).min(self.tap_cap - 1);
                self.early_gain[c][j] = *gain;
                energy[c] += gain * gain;
            }
        }
        for c in 0..2 {
            let norm = energy[c].sqrt().recip();
            for g in &mut self.early_gain[c] {
                *g *= norm;
            }
        }
        // a lossless round trip keeps the energy, so with loop gain g the tail sums 1/(1 - g²)
        // times what went in. scaling by sqrt(1 - g²) keeps the tail near the input's level.
        let g = 10f64.powf(-3.0 * (total / LINES as f64) / rate / space.decay_s);
        self.tail_norm = (1.0 - g * g).sqrt() as f32;
        self.early_mix = space.early as f32;
        self.wet_norm = (1.0 + space.early * space.early).sqrt().recip() as f32;
        self.low_cut = (-TAU * space.low_cut_hz / rate).exp();
        let longest = self.line_len.iter().max().copied().unwrap_or(1);
        let diffusers: usize = self.diff_len.iter().flatten().sum();
        self.span = longest + diffusers + self.early_at.iter().flatten().max().copied().unwrap_or(0);
        self.loaded = Some(preset);
    }

    /// interleaved stereo, `frames` long.
    pub(crate) fn process(&mut self, block: &mut [f64], frames: usize) {
        if self.is_idle() || self.rate == 0.0 || frames == 0 {
            return;
        }
        if self.loaded.is_none()
            && let Some(t) = self.target
        {
            self.clear();
            self.load(t.preset);
        }
        let k = 1.0 - (-(frames as f64) / (self.rate * FADE_TAU_S)).exp();
        let (send_a, wet_a, dry_a) = (self.send, self.wet, self.dry);
        match self.target {
            Some(t) if self.loaded == Some(t.preset) => {
                let (dry, wet) = mix_gains(t.mix);
                approach(&mut self.send, 1.0, k, 1e-4);
                approach(&mut self.wet, wet, k, 1e-4);
                approach(&mut self.dry, dry, k, 1e-5);
            }
            Some(t) => {
                // another space: fade the tail out, then load it.
                let (dry, _) = mix_gains(t.mix);
                approach(&mut self.send, 0.0, k, 1e-4);
                approach(&mut self.wet, 0.0, k, 1e-4);
                approach(&mut self.dry, dry, k, 1e-5);
            }
            None => {
                // off: close the send and let the tail ring out.
                approach(&mut self.send, 0.0, k, 1e-4);
                approach(&mut self.dry, 1.0, k, 1e-5);
            }
        }
        let n = frames as f64;
        let step = |a: f64, b: f64| ((a as f32), ((b - a) / n) as f32);
        let (send0, send_step) = step(send_a, self.send);
        let (wet0, wet_step) = step(wet_a, self.wet);
        let (dry0, dry_step) = step(dry_a, self.dry);
        let energy = self.run(block, frames, [send0, send_step], [wet0, wet_step], [dry0, dry_step]);

        if !energy.is_finite() {
            self.clear();
            return;
        }
        if self.send == 0.0 && energy < QUIET * QUIET {
            self.quiet_frames += frames;
        } else {
            self.quiet_frames = 0;
        }
        let gone = self.quiet_frames > self.span;
        match self.target {
            None if gone && self.dry == 1.0 => {
                self.clear();
                self.loaded = None;
                self.wet = 0.0;
            }
            Some(t) if self.loaded != Some(t.preset) && self.wet == 0.0 => {
                self.clear();
                self.load(t.preset);
            }
            _ => {}
        }
    }

    /// the sample loop. returns the tail's summed energy in this block, which a bad sample turns
    /// into NaN or infinity.
    fn run(&mut self, block: &mut [f64], frames: usize, send: [f32; 2], wet: [f32; 2], dry: [f32; 2]) -> f32 {
        let pool = &mut self.pool[..];
        let in_gain = (1.0 / LINES as f32).sqrt();
        let (tail_norm, wet_norm, early_mix, diffusion) = (self.tail_norm, self.wet_norm, self.early_mix, self.diffusion);
        let low_cut = self.low_cut;
        let mut energy = 0f32;
        for f in 0..frames {
            let progress = (f + 1) as f32;
            let send_gain = send[0] + send[1] * progress;
            let (x_l, x_r) = (block[f * 2], block[f * 2 + 1]);

            // send: one-pole high-pass, then the pre-delay line.
            let w = self.tap_write;
            let mut diffused = [0f32; 2];
            let mut early = [0f32; 2];
            for c in 0..2 {
                let x = if c == 0 { x_l } else { x_r };
                let (prev_x, prev_y) = self.low_cut_z[c];
                let y = low_cut * (prev_y + x - prev_x);
                self.low_cut_z[c] = (x, y);
                let tap = self.tap_off[c];
                pool[tap + w] = y as f32 * send_gain + DENORMAL_GUARD;
                let at = |d: usize| pool[tap + if w >= d { w - d } else { w + self.tap_cap - d }];
                let mut e = 0f32;
                for j in 0..7 {
                    e += at(self.early_at[c][j]) * self.early_gain[c][j];
                }
                early[c] = e;
                let mut v = at(self.predelay);
                for i in 0..4 {
                    let base = self.diff_off[c][i];
                    let pos = self.diff_pos[c][i];
                    let delayed = pool[base + pos];
                    let inner = v + diffusion * delayed;
                    v = delayed - diffusion * inner;
                    pool[base + pos] = inner;
                    self.diff_pos[c][i] = if pos + 1 == self.diff_len[c][i] { 0 } else { pos + 1 };
                }
                diffused[c] = v;
            }
            self.tap_write = if w + 1 == self.tap_cap { 0 } else { w + 1 };

            // the network: read, damp, mix, write back with the new input.
            let mut out = [0f32; LINES];
            let (mut tail_l, mut tail_r) = (0f32, 0f32);
            for i in 0..LINES {
                let o = pool[self.line_off[i] + self.line_pos[i]];
                tail_l += OUT_L[i] * o;
                tail_r += OUT_R[i] * o;
                let [b0, b1, a1] = self.damp[i];
                let z = &mut self.damp_z[i];
                let y = b0 * o + *z;
                *z = b1 * o - a1 * y;
                out[i] = y;
            }
            hadamard(&mut out);
            for i in 0..LINES {
                let pos = self.line_pos[i];
                pool[self.line_off[i] + pos] = out[i] + IN_SIGN[i] * in_gain * diffused[i & 1];
                self.line_pos[i] = if pos + 1 == self.line_len[i] { 0 } else { pos + 1 };
            }

            tail_l *= tail_norm;
            tail_r *= tail_norm;
            energy += tail_l * tail_l + tail_r * tail_r;
            let wet_gain = (wet[0] + wet[1] * progress) * wet_norm;
            let dry_gain = dry[0] + dry[1] * progress;
            block[f * 2] = x_l * f64::from(dry_gain) + f64::from((tail_l + early_mix * early[0]) * wet_gain);
            block[f * 2 + 1] = x_r * f64::from(dry_gain) + f64::from((tail_r + early_mix * early[1]) * wet_gain);
        }
        for (x, y) in &mut self.low_cut_z {
            flush(x);
            flush(y);
        }
        energy
    }

    #[cfg(test)]
    fn has_subnormal_state(&self) -> bool {
        let sub = |v: f32| v != 0.0 && v.abs() < f32::MIN_POSITIVE;
        self.pool.iter().any(|v| sub(*v)) || self.damp_z.iter().any(|v| sub(*v))
    }
}

/// dry and wet gains at equal power, so the loudness holds as the mix moves.
fn mix_gains(mix: f32) -> (f64, f64) {
    let angle = f64::from(mix.clamp(0.0, 1.0)) * std::f64::consts::FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// a first-order shelf from `low` gain at DC to `high` above the turn, made with the bilinear
/// transform prewarped by `warp`, so the turn sits at the same frequency at every rate.
fn decay_shelf(low: f64, high: f64, warp: f64) -> [f32; 3] {
    let norm = 1.0 + warp;
    [((high + low * warp) / norm) as f32, ((low * warp - high) / norm) as f32, ((warp - 1.0) / norm) as f32]
}

/// the 16-point Hadamard transform, scaled to keep energy.
fn hadamard(v: &mut [f32; LINES]) {
    let mut h = 1;
    while h < LINES {
        let mut i = 0;
        while i < LINES {
            for j in i..i + h {
                let (a, b) = (v[j], v[j + h]);
                v[j] = a + b;
                v[j + h] = a - b;
            }
            i += h * 2;
        }
        h *= 2;
    }
    for x in v.iter_mut() {
        *x *= 0.25;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_silence_after_sound_leaves_no_subnormal_state() {
        let rate = 48_000.0;
        let mut reverb = Reverb::new();
        reverb.set_target(Some(ReverbSettings { preset: ReverbPreset::Hall, mix: 1.0 }));
        reverb.configure(rate);
        let mut comp = Compressor::new();
        comp.set_target(Some(CompressorPreset::Night));
        comp.configure(rate);
        let mut block = [0f64; 128];
        for n in 0..(rate as usize * 40 / 64) {
            for f in 0..64 {
                let v = if n < 300 { 0.5 * (f as f64 * 0.3 + n as f64).sin() } else { 0.0 };
                block[f * 2] = v;
                block[f * 2 + 1] = -v;
            }
            comp.process(&mut block, 64);
            reverb.process(&mut block, 64);
            assert!(block.iter().all(|v| v.is_finite()));
        }
        assert!(!reverb.has_subnormal_state(), "the reverb's state went subnormal");
        for v in [comp.mean_square, comp.slow, comp.fast] {
            assert!(v == 0.0 || v.abs() >= f64::MIN_POSITIVE, "compressor state {v} is subnormal");
        }
    }
}
