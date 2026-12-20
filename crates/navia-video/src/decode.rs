//! one motion clip decoded in a loop, hardware first. frames come out as NV12 in memory, or on Windows as slices of a
//! texture array on the renderer's own Direct3D 11 device, which it samples where they are.

use std::ffi::CStr;
use std::path::Path;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use ffmpeg_sys_next as ff;

use crate::Clip;
use crate::clip::Input;

/// a way to decode, in the order a platform tries them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwPath {
    Vulkan,
    Vaapi,
    Cuda,
    D3d11,
    D3d12,
    Software,
}

impl HwPath {
    pub fn name(self) -> &'static str {
        match self {
            HwPath::Vulkan => "vulkan",
            HwPath::Vaapi => "vaapi",
            HwPath::Cuda => "cuda",
            HwPath::D3d11 => "d3d11va",
            HwPath::D3d12 => "d3d12va",
            HwPath::Software => "software",
        }
    }

    pub fn parse(name: &str) -> Option<HwPath> {
        [HwPath::Vulkan, HwPath::Vaapi, HwPath::Cuda, HwPath::D3d11, HwPath::D3d12, HwPath::Software].into_iter().find(|p| p.name() == name)
    }

    /// this platform's hardware paths, best first. on Linux CUDA (NVIDIA only) holds a third less GPU memory than
    /// NVIDIA's VA-API driver, which runs on CUDA too, and FFmpeg 9.1's Vulkan decoder holds memory for the largest
    /// stream the driver takes (hundreds of MB a decoder), so it comes last.
    /// Windows puts D3D11VA first when it decodes on the renderer's device, since nothing is copied then.
    pub fn hardware() -> &'static [HwPath] {
        if !cfg!(windows) {
            &[HwPath::Cuda, HwPath::Vaapi, HwPath::Vulkan]
        } else if shared_d3d11().is_some() {
            &[HwPath::D3d11, HwPath::D3d12]
        } else {
            &[HwPath::D3d12, HwPath::D3d11]
        }
    }

    /// the hardware paths, then software.
    pub fn platform_order() -> Vec<HwPath> {
        let mut all = Self::hardware().to_vec();
        all.push(HwPath::Software);
        all
    }

    fn device_type(self) -> Option<ff::AVHWDeviceType> {
        match self {
            HwPath::Vulkan => Some(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VULKAN),
            HwPath::Vaapi => Some(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_VAAPI),
            HwPath::Cuda => Some(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_CUDA),
            HwPath::D3d11 => Some(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA),
            HwPath::D3d12 => Some(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D12VA),
            HwPath::Software => None,
        }
    }
}

/// the renderer's `ID3D11Device` when it lets decoders share it (video support, multithread protection), 0 otherwise.
static SHARED_D3D11: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// decodes D3D11VA on the renderer's own device from now on, so its pictures are drawn without a copy. `None` goes back
/// to a device of FFmpeg's and downloaded pictures.
pub fn set_d3d11_device(device: Option<*mut std::ffi::c_void>) {
    SHARED_D3D11.store(device.map_or(0, |d| d as usize), std::sync::atomic::Ordering::SeqCst);
}

fn shared_d3d11() -> Option<usize> {
    Some(SHARED_D3D11.load(std::sync::atomic::Ordering::SeqCst)).filter(|d| *d != 0)
}

/// one hardware device a path, shared by every decoder: each device costs hundreds of MB of GPU memory on some
/// drivers (a CUDA context under NVIDIA's VA-API, a second Vulkan device), the pictures only a few.
struct SharedDevice(*mut ff::AVBufferRef);

unsafe impl Send for SharedDevice {}

/// the shared devices, and how many decoders hold one: the last to close lets them go, so no GPU memory stays held
/// while nothing plays.
struct Devices {
    /// the path, the renderer's device it wraps (0 for FFmpeg's own), and the device.
    list: Vec<(HwPath, usize, SharedDevice)>,
    users: usize,
}

static DEVICES: std::sync::Mutex<Devices> = std::sync::Mutex::new(Devices { list: Vec::new(), users: 0 });

/// a new reference to the path's device, made on first use. the caller counts as a user until `unuse_device`.
fn device(path: HwPath, kind: ff::AVHWDeviceType, external: usize) -> Result<*mut ff::AVBufferRef, String> {
    let mut devices = DEVICES.lock().map_err(|_| "device list poisoned")?;
    let shared = match devices.list.iter().find(|(p, e, _)| *p == path && *e == external) {
        Some((_, _, d)) => d.0,
        None => {
            let made = if external != 0 {
                wrap_d3d11(external)?
            } else {
                let mut made = ptr::null_mut();
                check(unsafe { ff::av_hwdevice_ctx_create(&mut made, kind, ptr::null(), ptr::null_mut(), 0) }, "hardware device")?;
                if path == HwPath::Cuda {
                    unsafe { shrink_cuda_stack(made) };
                }
                made
            };
            devices.list.push((path, external, SharedDevice(made)));
            made
        }
    };
    let r = unsafe { ff::av_buffer_ref(shared) };
    if r.is_null() {
        return Err("device reference".into());
    }
    devices.users += 1;
    Ok(r)
}

fn unuse_device() {
    let Ok(mut devices) = DEVICES.lock() else { return };
    devices.users = devices.users.saturating_sub(1);
    if devices.users == 0 {
        for (_, _, mut d) in devices.list.drain(..) {
            unsafe { ff::av_buffer_unref(&mut d.0) };
        }
    }
}

/// a CUDA context reserves a stack for every thread the GPU can run, about 100 MB on a large card, and decoding runs
/// no kernels that use it. the driver grows it again for a kernel that needs more.
#[cfg(target_os = "linux")]
unsafe fn shrink_cuda_stack(device: *mut ff::AVBufferRef) {
    const CU_LIMIT_STACK_SIZE: u32 = 0;
    type Context = *mut libc::c_void;
    unsafe {
        let lib = libc::dlopen(c"libcuda.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD);
        if lib.is_null() {
            return;
        }
        let push = libc::dlsym(lib, c"cuCtxPushCurrent_v2".as_ptr());
        let pop = libc::dlsym(lib, c"cuCtxPopCurrent_v2".as_ptr());
        let limit = libc::dlsym(lib, c"cuCtxSetLimit".as_ptr());
        if !push.is_null() && !pop.is_null() && !limit.is_null() {
            let push: unsafe extern "C" fn(Context) -> i32 = std::mem::transmute(push);
            let pop: unsafe extern "C" fn(*mut Context) -> i32 = std::mem::transmute(pop);
            let limit: unsafe extern "C" fn(u32, usize) -> i32 = std::mem::transmute(limit);
            let context = (*device).data as *mut ff::AVHWDeviceContext;
            let cuda = (*context).hwctx as *mut ff::AVCUDADeviceContext;
            if push((*cuda).cuda_ctx as Context) == 0 {
                limit(CU_LIMIT_STACK_SIZE, 0);
                let mut popped = ptr::null_mut();
                pop(&mut popped);
            }
        }
        libc::dlclose(lib);
    }
}

#[cfg(not(target_os = "linux"))]
unsafe fn shrink_cuda_stack(_device: *mut ff::AVBufferRef) {}

/// a D3D11VA device context on the renderer's device, its textures bound for sampling too.
#[cfg(windows)]
fn wrap_d3d11(device: usize) -> Result<*mut ff::AVBufferRef, String> {
    const D3D11_BIND_SHADER_RESOURCE: u32 = 0x8;
    const D3D11_BIND_DECODER: u32 = 0x200;
    unsafe {
        let mut made = ff::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA);
        if made.is_null() {
            return Err("hardware device".into());
        }
        let context = (*made).data as *mut ff::AVHWDeviceContext;
        let d3d11 = (*context).hwctx as *mut ff::AVD3D11VADeviceContext;
        // FFmpeg releases the device with the context
        let vtable = *(device as *const *const unsafe extern "system" fn(usize) -> u32);
        (*vtable.add(1))(device);
        (*d3d11).device = device as *mut ff::ID3D11Device;
        (*d3d11).BindFlags = D3D11_BIND_DECODER | D3D11_BIND_SHADER_RESOURCE;
        if let Err(e) = check(ff::av_hwdevice_ctx_init(made), "hardware device") {
            ff::av_buffer_unref(&mut made);
            return Err(e);
        }
        Ok(made)
    }
}

#[cfg(not(windows))]
fn wrap_d3d11(_device: usize) -> Result<*mut ff::AVBufferRef, String> {
    Err("no Direct3D here".into())
}

fn error_text(code: i32) -> String {
    let mut buf = [0 as libc::c_char; 128];
    unsafe {
        ff::av_strerror(code, buf.as_mut_ptr(), buf.len());
        CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned()
    }
}

pub(crate) fn check(code: i32, what: &str) -> Result<i32, String> {
    if code < 0 { Err(format!("{what}: {}", error_text(code))) } else { Ok(code) }
}

/// a decoded picture as NV12 or, for 10-bit video, 16-bit samples laid out the same way (P010): full-size luma,
/// then interleaved half-size chroma.
pub struct Frame {
    av: *mut ff::AVFrame,
    /// a hardware picture left on the renderer's device: its texture array and slice.
    d3d11: Option<(usize, u32)>,
    /// memory FFmpeg gave a CUDA download, which keeps the CUDA context (100+ MB of GPU memory) for as long as it
    /// lives.
    device_memory: bool,
    /// interleaved chroma for software frames, which come out as three planes.
    chroma: Option<Vec<u8>>,
    /// seconds from the clip's start, every loop counted.
    pub time: f64,
    /// the stream's own time.
    raw: f64,
    pub width: u32,
    pub height: u32,
    /// BT.709 or BT.601, from the stream's color tags.
    pub bt709: bool,
    pub full_range: bool,
    /// two bytes a sample.
    pub wide: bool,
    /// what a 16-bit sample read as 0..1 is multiplied by to give the 0..1 code value: 10 bits sit at the top of the
    /// sample in hardware frames and at the bottom in software ones.
    pub sample_scale: f32,
}

unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Frame {
    /// the picture's texture array (an `ID3D11Texture2D`) and slice, when it stays on the renderer's device.
    pub fn d3d11(&self) -> Option<(*mut std::ffi::c_void, u32)> {
        self.d3d11.map(|(texture, slice)| (texture as *mut std::ffi::c_void, slice))
    }

    fn on_gpu(&self) -> bool {
        self.d3d11.is_some()
    }

    /// the picture holds the decoder's device: kept after the decoder closes, it should be `download`ed.
    pub fn keeps_device(&self) -> bool {
        self.on_gpu() || self.device_memory
    }

    /// the picture in memory of its own, which lets the decoder's pictures and device go: itself, a copy of a
    /// picture on the GPU, or a copy out of a download's memory.
    pub fn download(&self) -> Result<Frame, String> {
        unsafe {
            let copy = if self.device_memory { own_copy(self.av)? } else { ff::av_frame_clone(self.av) };
            if copy.is_null() {
                return Err("frame copy".into());
            }
            let mut frame = Frame { av: copy, d3d11: None, device_memory: false, chroma: self.chroma.clone(), ..*self };
            if self.on_gpu() {
                frame.av = download(copy)?;
            }
            Ok(frame)
        }
    }

    /// empty for a picture on the GPU.
    pub fn luma(&self) -> (&[u8], u32) {
        if self.on_gpu() {
            return (&[], 0);
        }
        unsafe {
            let stride = (*self.av).linesize[0] as usize;
            (std::slice::from_raw_parts((*self.av).data[0], stride * self.height as usize), stride as u32)
        }
    }

    /// empty for a picture on the GPU.
    pub fn chroma(&self) -> (&[u8], u32) {
        if self.on_gpu() {
            return (&[], 0);
        }
        let rows = self.height.div_ceil(2) as usize;
        match &self.chroma {
            Some(own) => (own, self.width.div_ceil(2) * 2 * if self.wide { 2 } else { 1 }),
            None => unsafe {
                let stride = (*self.av).linesize[1] as usize;
                (std::slice::from_raw_parts((*self.av).data[1], stride * rows), stride as u32)
            },
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        unsafe { ff::av_frame_free(&mut self.av) };
    }
}

pub struct Decoder {
    clip: Clip,
    input: Input,
    codec: *mut ff::AVCodecContext,
    stream: i32,
    packet: *mut ff::AVPacket,
    path: HwPath,
    time_base: f64,
    /// the first loop's span, known once it has ended.
    loop_len: Option<f64>,
    loops: u32,
    first_raw: Option<f64>,
    last_raw: f64,
    /// the end of the stream as the container gives it, the clip's length until the first loop has ended.
    hint_len: f64,
    /// after a seek, pictures before this stream time are decoded but not given out.
    skip_before: Option<f64>,
    first: Option<Frame>,
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    pub frame_rate: f64,
    /// pictures decoded since open, across loops.
    pub decoded: u64,
    /// the file has ended and the decoder is giving up the pictures it holds.
    draining: bool,
    /// it holds a shared hardware device.
    device_user: bool,
    /// its pictures stay on the renderer's device.
    on_renderer: bool,
}

unsafe impl Send for Decoder {}

/// `opaque` carries the hardware format wanted (low 32 bits) and, when nonzero, how many pictures the decoder's pool
/// holds at most (high bits): a D3D11VA pool is allocated whole, sized for the largest stream otherwise.
unsafe extern "C" fn pick_format(ctx: *mut ff::AVCodecContext, offered: *const ff::AVPixelFormat) -> ff::AVPixelFormat {
    unsafe {
        let want = (*ctx).opaque as usize as u64;
        let (format, pool) = ((want & 0xffff_ffff) as i32, (want >> 32) as i32);
        let mut at = offered;
        while *at != ff::AVPixelFormat::AV_PIX_FMT_NONE {
            if *at as i32 == format {
                if pool > 0 {
                    size_pool(ctx, *at, pool);
                }
                return *at;
            }
            at = at.add(1);
        }
    }
    // refusing makes the open fail, so the next path is tried instead of a silent software decode.
    ff::AVPixelFormat::AV_PIX_FMT_NONE
}

/// gives the decoder a frames pool of at most `pool` pictures. left to FFmpeg's own if that can't be made.
unsafe fn size_pool(ctx: *mut ff::AVCodecContext, format: ff::AVPixelFormat, pool: i32) {
    unsafe {
        let mut frames = ptr::null_mut();
        if ff::avcodec_get_hw_frames_parameters(ctx, (*ctx).hw_device_ctx, format, &mut frames) < 0 {
            return;
        }
        let context = (*frames).data as *mut ff::AVHWFramesContext;
        (*context).initial_pool_size = (*context).initial_pool_size.min(pool);
        if ff::av_hwframe_ctx_init(frames) < 0 {
            ff::av_buffer_unref(&mut frames);
            return;
        }
        ff::av_buffer_unref(&mut (*ctx).hw_frames_ctx);
        (*ctx).hw_frames_ctx = frames;
    }
}

/// the most pictures an HEVC stream's decoder keeps for reference and reordering (`sps_max_dec_pic_buffering`), read
/// from the first SPS in its `hvcC` box.
fn hevc_dpb_size(extradata: &[u8]) -> Option<u32> {
    let mut at = 22usize;
    let arrays = *extradata.get(at)?;
    at += 1;
    for _ in 0..arrays {
        let kind = extradata.get(at)? & 0x3f;
        let count = u16::from_be_bytes([*extradata.get(at + 1)?, *extradata.get(at + 2)?]);
        at += 3;
        for _ in 0..count {
            let len = u16::from_be_bytes([*extradata.get(at)?, *extradata.get(at + 1)?]) as usize;
            let nal = extradata.get(at + 2..at + 2 + len)?;
            at += 2 + len;
            if kind == 33 {
                return sps_dpb_size(nal);
            }
        }
    }
    None
}

/// bits of an RBSP, emulation prevention bytes taken out.
struct Bits {
    bytes: Vec<u8>,
    at: usize,
}

impl Bits {
    fn new(nal: &[u8]) -> Bits {
        let mut bytes = Vec::with_capacity(nal.len());
        let mut zeros = 0;
        for &b in nal {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            bytes.push(b);
        }
        Bits { bytes, at: 0 }
    }

    fn bit(&mut self) -> Option<u32> {
        let b = (self.bytes.get(self.at / 8)? >> (7 - self.at % 8)) & 1;
        self.at += 1;
        Some(u32::from(b))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some((v << 1) | self.bit()?))
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }
}

fn sps_dpb_size(nal: &[u8]) -> Option<u32> {
    let mut b = Bits::new(nal.get(2..)?);
    b.bits(4)?;
    let sub_layers = b.bits(3)?;
    b.bits(1)?;
    // profile_tier_level: the general profile (88 bits) and level (8)
    b.bits(32)?;
    b.bits(32)?;
    b.bits(24)?;
    b.bits(8)?;
    let mut present = Vec::new();
    for _ in 0..sub_layers {
        present.push((b.bit()?, b.bit()?));
    }
    if sub_layers > 0 {
        for _ in sub_layers..8 {
            b.bits(2)?;
        }
    }
    for (profile, level) in present {
        if profile == 1 {
            b.bits(32)?;
            b.bits(32)?;
            b.bits(24)?;
        }
        if level == 1 {
            b.bits(8)?;
        }
    }
    b.ue()?;
    if b.ue()? == 3 {
        b.bit()?;
    }
    b.ue()?;
    b.ue()?;
    if b.bit()? == 1 {
        for _ in 0..4 {
            b.ue()?;
        }
    }
    b.ue()?;
    b.ue()?;
    b.ue()?;
    let all = b.bit()? == 1;
    let mut most = 0;
    for _ in if all { 0 } else { sub_layers }..=sub_layers {
        most = most.max(b.ue()? + 1);
        b.ue()?;
        b.ue()?;
    }
    (1..=16).contains(&most).then_some(most)
}

impl Decoder {
    /// opens `file` with the first path in `paths` that decodes its first picture. `threads` is for software
    /// decoding, 0 to let FFmpeg pick (one a core, each holding pictures).
    pub fn open(file: &Path, paths: &[HwPath], threads: u32) -> Result<Decoder, String> {
        Self::open_clip(&Clip::File(file.to_path_buf()), paths, threads, &Arc::default())
    }

    /// [`Self::open`] for a clip that may still be arriving. `stop` ends its waits for more, then and later.
    pub fn open_clip(clip: &Clip, paths: &[HwPath], threads: u32, stop: &Arc<AtomicBool>) -> Result<Decoder, String> {
        let mut errors = Vec::new();
        for &path in paths {
            match Self::open_with(clip, path, threads, stop) {
                Ok(d) => return Ok(d),
                Err(e) => errors.push(format!("{}: {e}", path.name())),
            }
        }
        Err(errors.join("; "))
    }

    fn open_with(clip: &Clip, path: HwPath, threads: u32, stop: &Arc<AtomicBool>) -> Result<Decoder, String> {
        let input = Input::open(clip, stop)?;
        let format = input.format;
        unsafe {
            let mut d = Decoder {
                clip: clip.clone(),
                input,
                codec: ptr::null_mut(),
                stream: -1,
                packet: ff::av_packet_alloc(),
                path,
                time_base: 0.0,
                loop_len: None,
                loops: 0,
                first_raw: None,
                last_raw: f64::NEG_INFINITY,
                hint_len: 0.0,
                skip_before: None,
                first: None,
                codec_name: String::new(),
                width: 0,
                height: 0,
                frame_rate: 0.0,
                decoded: 0,
                draining: false,
                device_user: false,
                on_renderer: false,
            };
            check(ff::avformat_find_stream_info(format, ptr::null_mut()), "stream info")?;
            let mut decoder: *const ff::AVCodec = ptr::null();
            d.stream = check(ff::av_find_best_stream(format, ff::AVMediaType::AVMEDIA_TYPE_VIDEO, -1, -1, &mut decoder, 0), "video stream")?;
            let stream = *(*format).streams.add(d.stream as usize);
            let tb = (*stream).time_base;
            d.time_base = f64::from(tb.num) / f64::from(tb.den);
            let rate = (*stream).avg_frame_rate;
            d.frame_rate = if rate.den > 0 { f64::from(rate.num) / f64::from(rate.den) } else { 0.0 };
            // fragmented clips can start well after zero (motion art at about 10 s), and the duration given is then
            // their end time, not their length.
            let start = if (*stream).start_time != ff::AV_NOPTS_VALUE { (*stream).start_time as f64 * d.time_base } else { 0.0 };
            let end = if (*stream).duration > 0 { (*stream).duration as f64 * d.time_base } else { (*format).duration as f64 / f64::from(ff::AV_TIME_BASE) };
            // the end is the last picture's start, so one picture more.
            let step = if d.frame_rate > 0.0 { 1.0 / d.frame_rate } else { 0.0 };
            d.hint_len = match d.input.arriving() {
                // the container only knows what has come so far.
                true => 0.0,
                false if end > start => end - start + step,
                false => end,
            };
            d.first_raw = Some(start);
            d.codec_name = CStr::from_ptr((*decoder).name).to_string_lossy().into_owned();

            d.codec = ff::avcodec_alloc_context3(decoder);
            check(ff::avcodec_parameters_to_context(d.codec, (*stream).codecpar), "codec parameters")?;
            if let Some(kind) = path.device_type() {
                let mut hw_format = None;
                for i in 0.. {
                    let config = ff::avcodec_get_hw_config(decoder, i);
                    if config.is_null() {
                        break;
                    }
                    if (*config).methods & ff::AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX as i32 != 0 && (*config).device_type == kind {
                        hw_format = Some((*config).pix_fmt);
                        break;
                    }
                }
                let hw_format = hw_format.ok_or("the decoder has no such hardware path")?;
                let external = if path == HwPath::D3d11 { shared_d3d11().unwrap_or(0) } else { 0 };
                (*d.codec).hw_device_ctx = device(path, kind, external)?;
                d.device_user = true;
                let mut pool = 0u64;
                if external != 0 {
                    d.on_renderer = true;
                    // the pictures queued ahead, the one shown and the one replacing it live outside the decoder
                    let outside = crate::AHEAD as u32 + 2;
                    (*d.codec).extra_hw_frames = outside as i32;
                    let par = (*stream).codecpar;
                    if (*par).codec_id == ff::AVCodecID::AV_CODEC_ID_HEVC && !(*par).extradata.is_null() {
                        let extradata = std::slice::from_raw_parts((*par).extradata, (*par).extradata_size.max(0) as usize);
                        if let Some(dpb) = hevc_dpb_size(extradata) {
                            pool = u64::from(dpb + 4 + outside);
                        }
                    }
                }
                (*d.codec).opaque = ((pool << 32) | u64::from(hw_format as i32 as u32)) as usize as *mut libc::c_void;
                (*d.codec).get_format = Some(pick_format);
                (*d.codec).thread_count = 1;
            } else {
                (*d.codec).thread_count = threads as i32;
            }
            check(ff::avcodec_open2(d.codec, decoder, ptr::null_mut()), "codec open")?;
            d.width = (*d.codec).width as u32;
            d.height = (*d.codec).height as u32;
            let first = d.decode_next()?;
            d.first = Some(first);
            Ok(d)
        }
    }

    pub fn path(&self) -> HwPath {
        self.path
    }

    /// seconds one pass of the clip lasts: measured once a loop has ended, the container's word until then.
    pub fn loop_len(&self) -> f64 {
        self.loop_len.unwrap_or(self.hint_len)
    }

    /// carries on from `time` seconds into the clip (taken within one pass): from the keyframe before it, with the
    /// pictures up to it decoded and dropped.
    pub fn seek(&mut self, time: f64) -> Result<(), String> {
        let len = self.loop_len();
        let within = if len > 0.0 { time.rem_euclid(len) } else { time.max(0.0) };
        let target = self.first_raw.unwrap_or(0.0) + within;
        self.first = None;
        if self.input.arriving() {
            self.skip_before = Some(target);
            return Ok(());
        }
        self.draining = false;
        self.last_raw = f64::NEG_INFINITY;
        unsafe {
            ff::avcodec_flush_buffers(self.codec);
            check(ff::av_seek_frame(self.input.format, self.stream, (target / self.time_base) as i64, ff::AVSEEK_FLAG_BACKWARD as i32), "seek")?;
        }
        self.skip_before = Some(target);
        Ok(())
    }

    /// the next picture. the clip repeats without end: at its end the decoder gives up the pictures it holds, then
    /// starts over from the file's first. (feeding the start again without draining loses the last picture: the
    /// HEVC decoder drops what it holds at the next IDR.)
    pub fn next(&mut self) -> Result<Frame, String> {
        if let Some(first) = self.first.take() {
            return Ok(first);
        }
        self.decode_next()
    }

    fn decode_next(&mut self) -> Result<Frame, String> {
        loop {
            let frame = self.decode_one()?;
            let step = if self.frame_rate > 0.0 { 1.0 / self.frame_rate } else { 0.04 };
            match self.skip_before {
                Some(at) if frame.raw < at - step / 2.0 => continue,
                _ => {
                    self.skip_before = None;
                    return Ok(frame);
                }
            }
        }
    }

    fn decode_one(&mut self) -> Result<Frame, String> {
        unsafe {
            let raw = ff::av_frame_alloc();
            loop {
                let got = ff::avcodec_receive_frame(self.codec, raw);
                if got == 0 {
                    return self.finish(raw);
                }
                if got == ff::AVERROR_EOF && self.draining {
                    ff::avcodec_flush_buffers(self.codec);
                    if let Err(e) = self.start_over() {
                        ff::av_frame_free(&mut { raw });
                        return Err(e);
                    }
                    self.draining = false;
                    // a time past the last picture starts at the first one.
                    self.skip_before = None;
                    continue;
                }
                if got != ff::AVERROR(libc::EAGAIN) {
                    ff::av_frame_free(&mut { raw });
                    return Err(format!("decode: {}", error_text(got)));
                }
                self.feed()?;
            }
        }
    }

    /// back to the file's first picture. one read as it arrived is whole by its end, and opened again as a file.
    unsafe fn start_over(&mut self) -> Result<(), String> {
        if self.input.arriving() {
            self.input = Input::file(&self.clip.whole().ok_or("the file ended before it was whole")?)?;
            return Ok(());
        }
        check(unsafe { ff::av_seek_frame(self.input.format, self.stream, 0, ff::AVSEEK_FLAG_BACKWARD as i32) }, "loop seek").map(|_| ())
    }

    unsafe fn feed(&mut self) -> Result<(), String> {
        unsafe {
            loop {
                let read = ff::av_read_frame(self.input.format, self.packet);
                if read == ff::AVERROR_EOF {
                    self.draining = true;
                    return check(ff::avcodec_send_packet(self.codec, ptr::null()), "drain").map(|_| ());
                }
                check(read, "read")?;
                if (*self.packet).stream_index != self.stream {
                    ff::av_packet_unref(self.packet);
                    continue;
                }
                let sent = ff::avcodec_send_packet(self.codec, self.packet);
                ff::av_packet_unref(self.packet);
                return check(sent, "send").map(|_| ());
            }
        }
    }

    unsafe fn finish(&mut self, raw: *mut ff::AVFrame) -> Result<Frame, String> {
        unsafe {
            let mut frame = raw;
            let mut d3d11 = None;
            let mut format = (*raw).format;
            if !(*raw).hw_frames_ctx.is_null() {
                let frames = (*(*raw).hw_frames_ctx).data as *const ff::AVHWFramesContext;
                format = (*frames).sw_format as i32;
                if self.on_renderer {
                    d3d11 = Some(((*raw).data[0] as usize, (*raw).data[1] as usize as u32));
                } else {
                    frame = download(raw)?;
                }
            } else if self.path != HwPath::Software {
                ff::av_frame_free(&mut { raw });
                return Err("the hardware path gave a software picture".into());
            }
            let width = (*frame).width as u32;
            let height = (*frame).height as u32;
            use ff::AVPixelFormat as P;
            let (chroma, wide, sample_scale) = if format == P::AV_PIX_FMT_NV12 as i32 {
                (None, false, 1.0)
            } else if format == P::AV_PIX_FMT_P010LE as i32 {
                (None, true, 65535.0 / 65472.0)
            } else if format == P::AV_PIX_FMT_YUV420P as i32 || format == P::AV_PIX_FMT_YUVJ420P as i32 {
                (Some(interleave(frame, width, height, 1)), false, 1.0)
            } else if format == P::AV_PIX_FMT_YUV420P10LE as i32 {
                (Some(interleave(frame, width, height, 2)), true, 65535.0 / 1023.0)
            } else {
                let name = CStr::from_ptr(ff::av_get_pix_fmt_name(std::mem::transmute::<i32, ff::AVPixelFormat>(format))).to_string_lossy().into_owned();
                ff::av_frame_free(&mut { frame });
                return Err(format!("pixel format {name} isn't handled"));
            };
            let pts = if (*frame).best_effort_timestamp != ff::AV_NOPTS_VALUE { (*frame).best_effort_timestamp } else { (*frame).pts };
            let raw_time = pts as f64 * self.time_base;
            let first = *self.first_raw.get_or_insert(raw_time);
            let step = if self.frame_rate > 0.0 { 1.0 / self.frame_rate } else { 0.04 };
            // pictures leave the decoder in display order, so going back in time is the clip starting over.
            if raw_time + step / 2.0 < self.last_raw {
                self.loops += 1;
                self.loop_len.get_or_insert(self.last_raw + step - first);
            }
            self.last_raw = raw_time;
            self.decoded += 1;
            let bt709 = !matches!((*frame).colorspace, ff::AVColorSpace::AVCOL_SPC_BT470BG | ff::AVColorSpace::AVCOL_SPC_SMPTE170M);
            let full_range = (*frame).color_range == ff::AVColorRange::AVCOL_RANGE_JPEG;
            let device_memory = self.path == HwPath::Cuda && d3d11.is_none();
            Ok(Frame { av: frame, d3d11, device_memory, chroma, raw: raw_time, time: raw_time - first + f64::from(self.loops) * self.loop_len.unwrap_or(0.0), width, height, bt709, full_range, wide, sample_scale })
        }
    }
}

/// a hardware picture copied into memory, in place of `raw`, which is freed.
unsafe fn download(raw: *mut ff::AVFrame) -> Result<*mut ff::AVFrame, String> {
    unsafe {
        let sw = ff::av_frame_alloc();
        let frames = (*(*raw).hw_frames_ctx).data as *const ff::AVHWFramesContext;
        (*sw).format = (*frames).sw_format as i32;
        let moved = ff::av_hwframe_transfer_data(sw, raw, 0);
        ff::av_frame_copy_props(sw, raw);
        ff::av_frame_free(&mut { raw });
        if moved < 0 {
            ff::av_frame_free(&mut { sw });
            return Err(format!("download: {}", error_text(moved)));
        }
        Ok(sw)
    }
}

/// a copy of a picture in memory into buffers of its own.
unsafe fn own_copy(src: *const ff::AVFrame) -> Result<*mut ff::AVFrame, String> {
    unsafe {
        let mut copy = ff::av_frame_alloc();
        (*copy).format = (*src).format;
        (*copy).width = (*src).width;
        (*copy).height = (*src).height;
        let made = ff::av_frame_get_buffer(copy, 0);
        let copied = if made < 0 { made } else { ff::av_frame_copy(copy, src) };
        if copied < 0 {
            ff::av_frame_free(&mut copy);
            return Err(format!("frame copy: {}", error_text(copied)));
        }
        ff::av_frame_copy_props(copy, src);
        Ok(copy)
    }
}

/// three-plane 4:2:0 chroma as one interleaved plane, `bytes` a sample.
unsafe fn interleave(frame: *const ff::AVFrame, width: u32, height: u32, bytes: usize) -> Vec<u8> {
    let (cw, ch) = (width.div_ceil(2) as usize * bytes, height.div_ceil(2) as usize);
    let mut out = vec![0u8; cw * 2 * ch];
    unsafe {
        let (u, v) = ((*frame).data[1], (*frame).data[2]);
        let (us, vs) = ((*frame).linesize[1] as usize, (*frame).linesize[2] as usize);
        for row in 0..ch {
            let (ur, vr) = (std::slice::from_raw_parts(u.add(row * us), cw), std::slice::from_raw_parts(v.add(row * vs), cw));
            let line = &mut out[row * cw * 2..(row + 1) * cw * 2];
            for (pair, (a, b)) in line.chunks_exact_mut(bytes * 2).zip(ur.chunks_exact(bytes).zip(vr.chunks_exact(bytes))) {
                pair[..bytes].copy_from_slice(a);
                pair[bytes..].copy_from_slice(b);
            }
        }
    }
    out
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.first = None;
        unsafe {
            ff::av_packet_free(&mut self.packet);
            ff::avcodec_free_context(&mut self.codec);
        }
        if self.device_user {
            unuse_device();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    /// a file that comes a few bytes at a time and is whole once it has been read to its end.
    struct Trickle {
        file: std::path::PathBuf,
        ended: Arc<AtomicBool>,
    }

    impl crate::Arriving for Trickle {
        fn whole(&self) -> Option<std::path::PathBuf> {
            self.ended.load(std::sync::atomic::Ordering::Relaxed).then(|| self.file.clone())
        }
        fn reader(&self, _stop: Arc<AtomicBool>) -> std::io::Result<Box<dyn std::io::Read + Send>> {
            struct Slow(std::fs::File, Arc<AtomicBool>);
            impl std::io::Read for Slow {
                fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                    let most = buf.len().min(37);
                    let got = self.0.read(&mut buf[..most])?;
                    self.1.store(got == 0, std::sync::atomic::Ordering::Relaxed);
                    Ok(got)
                }
            }
            Ok(Box::new(Slow(std::fs::File::open(&self.file)?, self.ended.clone())))
        }
    }

    /// read as it arrives, a clip gives the pictures the whole file gives, and goes on from the file at its first loop.
    #[test]
    fn a_clip_plays_the_same_while_it_arrives() {
        let file = clip("arriving", include_bytes!("probe/fragmented.mp4"));
        let times = |d: &mut Decoder| -> Vec<f64> { (0..20).map(|_| d.next().unwrap().time).collect() };
        let whole = times(&mut Decoder::open(&file, &[HwPath::Software], 1).unwrap());
        let trickle = Clip::Arriving(Arc::new(Trickle { file: file.clone(), ended: Arc::default() }));
        let mut d = Decoder::open_clip(&trickle, &[HwPath::Software], 1, &Arc::default()).unwrap();
        assert!(d.input.arriving());
        let arriving = times(&mut d);
        assert!(!d.input.arriving(), "the file took over at the loop");
        d = Decoder::open_clip(&Clip::Arriving(Arc::new(Trickle { file: file.clone(), ended: Arc::default() })), &[HwPath::Software], 1, &Arc::default()).unwrap();
        d.seek(whole[3]).unwrap();
        let resumed = d.next().unwrap().time;
        d = Decoder::open_clip(&Clip::Arriving(Arc::new(Trickle { file: file.clone(), ended: Arc::default() })), &[HwPath::Software], 1, &Arc::default()).unwrap();
        d.seek(3600.0).unwrap();
        let past = (d.next().unwrap().time - whole[0]).rem_euclid(d.loop_len());
        let _ = std::fs::remove_file(&file);
        assert!(past.min(d.loop_len() - past) < 1e-6, "a time past its end starts {past} into it");
        assert!(whole.iter().zip(&arriving).all(|(a, b)| (a - b).abs() < 1e-6), "{whole:?} against {arriving:?}");
        assert!((resumed - whole[3]).abs() < 1e-6, "carries on at {resumed}");
    }

    fn clip(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let file = std::env::temp_dir().join(format!("navia-video-test-{}-{name}.mp4", std::process::id()));
        std::fs::write(&file, bytes).unwrap();
        file
    }

    #[test]
    fn every_pass_of_a_loop_gives_all_its_pictures_in_order() {
        let file = clip("loop", include_bytes!("probe/h264.mp4"));
        let mut d = Decoder::open(&file, &[HwPath::Software], 1).unwrap();
        let times: Vec<f64> = (0..8).map(|_| d.next().unwrap().time).collect();
        let _ = std::fs::remove_file(&file);
        let step = times[1] - times[0];
        assert!(step > 0.0);
        for pair in times.windows(2) {
            assert!((pair[1] - pair[0] - step).abs() < 1e-6, "pictures {times:?}");
        }
        assert!((d.loop_len() - 2.0 * step).abs() < 1e-6, "loop {} for 2 pictures of {step}", d.loop_len());
    }

    #[test]
    fn an_hevc_streams_reference_pictures_are_read_from_its_sps() {
        let file = clip("dpb", include_bytes!("probe/hevc-main10.mp4"));
        let c_path = CString::new(file.to_string_lossy().as_bytes()).unwrap();
        let dpb = unsafe {
            let mut format = ptr::null_mut();
            assert!(ff::avformat_open_input(&mut format, c_path.as_ptr(), ptr::null(), ptr::null_mut()) >= 0);
            let par = (**(*format).streams).codecpar;
            let dpb = hevc_dpb_size(std::slice::from_raw_parts((*par).extradata, (*par).extradata_size as usize));
            ff::avformat_close_input(&mut format);
            dpb
        };
        let _ = std::fs::remove_file(&file);
        assert!(dpb.is_some_and(|n| (1..=16).contains(&n)), "{dpb:?}");
    }

    #[test]
    fn a_seek_carries_on_from_the_picture_at_that_time() {
        let file = clip("seek", include_bytes!("probe/h264.mp4"));
        let mut d = Decoder::open(&file, &[HwPath::Software], 1).unwrap();
        let first = d.next().unwrap().time;
        let second = d.next().unwrap().time;
        d.seek(second).unwrap();
        let after = d.next().unwrap().time;
        let _ = std::fs::remove_file(&file);
        assert!((after - second).abs() < 1e-6 && after > first, "seek to {second} gave {after}");
    }
}
