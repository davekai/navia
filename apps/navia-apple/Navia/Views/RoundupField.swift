import AppKit
import Metal
import MetalKit
import SwiftUI

nonisolated private let fieldSource = """
#include <metal_stdlib>
using namespace metal;

struct U { float2 size; float t; float pitch; float scan; float px; float depth; float stars; float down; float zoom; float flash; float4 base; float4 quiet; float4 c[4]; };

vertex float4 fieldVertex(uint id [[vertex_id]]) {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * 2.0 - 1.0, 0.0, 1.0);
}

static float hash(float2 p) { return fract(sin(dot(p, float2(12.9898, 78.233))) * 43758.5453); }

static float3 starfield(constant U &u, float2 p) {
    float k = u.size.x / 1400.0;
    float cell = 46.0 * k;
    float2 q = p + float2(u.t * 1.2, u.t * 0.35) * k;
    float3 sum = float3(0.0);
    for (int oy = -1; oy <= 1; oy++) for (int ox = -1; ox <= 1; ox++) {
        float2 id = floor(q / cell) + float2(ox, oy);
        float h = hash(id);
        if (h > 0.42) continue;
        float2 at = (id + float2(hash(id + 3.1), hash(id + 7.7))) * cell;
        float2 d = q - at;
        float big = hash(id + 11.3);
        if (big <= 0.86 && dot(d, d) > 36.0 * k * k) continue;
        float tw = 0.65 + 0.35 * sin(u.t * (0.6 + 1.4 * hash(id + 5.0)) + 6.28 * h);
        float bright = (0.3 + 0.7 * big * big) * tw;
        float r = (0.9 + 1.8 * big * big) * k;
        float s = exp(-dot(d, d) / (r * r));
        if (big > 0.86) {
            s += 0.35 * exp(-dot(d, d) / (40.0 * k * k));
            float len = 28.0 * k * tw, w = 0.8 * k;
            s += 0.9 * (exp(-abs(d.x) / (len * 0.25)) * exp(-d.y * d.y / (w * w)) + exp(-abs(d.y) / (len * 0.25)) * exp(-d.x * d.x / (w * w)));
        }
        float3 tint = mix(float3(1.0), mix(u.c[0].rgb, u.c[1].rgb, hash(id + 2.0)), 0.35 * hash(id + 9.0));
        sum += tint * s * bright;
    }
    float2 sh = p / u.size;
    float2 lo = smoothstep(u.quiet.xy - 0.06, u.quiet.xy, sh), hi = 1.0 - smoothstep(u.quiet.zw, u.quiet.zw + 0.06, sh);
    return sum * (1.0 - 0.8 * lo.x * lo.y * hi.x * hi.y);
}

static float vnoise(float2 p) {
    float2 i = floor(p), f = fract(p);
    float2 w = f * f * (3.0 - 2.0 * f);
    float a = hash(i), b = hash(i + float2(1, 0)), c = hash(i + float2(0, 1)), d = hash(i + float2(1, 1));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}
static float fbm(float2 p) {
    float v = 0.0, a = 0.5;
    for (int i = 0; i < 3; i++) { v += a * vnoise(p); p = float2(1.6 * p.x - 1.2 * p.y, 1.2 * p.x + 1.6 * p.y) + 3.7; a *= 0.5; }
    return v;
}
static float3 screen(float3 a, float3 b) { return 1.0 - (1.0 - a) * (1.0 - saturate(b)); }

static float3 nebula(constant U &u, float2 p, float2 ps, float seed) {
    float2 q = p / max(u.size.y, u.size.x * 0.625) * 2.4 + seed * float2(17.3, 9.1);
    float t = u.t;
    float2 c = ps / u.size - 0.5;
    float edge = 0.04 + 0.96 * smoothstep(0.3, 0.85, length(c * float2(1.0, 1.45)));
    float2 w = float2(fbm(q * 0.8 + t * 0.015), fbm(q * 0.8 + 4.4 - t * 0.01));
    float cloud = fbm(q + 2.2 * w);
    float ridge = 1.0 - abs(2.0 * fbm(q * 1.3 + 1.6 * w + 7.0) - 1.0);
    float fil = pow(ridge, 5.0);
    float dust = smoothstep(0.5, 0.8, fbm(q * 2.2 + 11.0 + w));
    float m = fbm(q * 0.5 + w + 3.0);
    float3 tint = mix(mix(u.c[2].rgb, u.c[1].rgb, smoothstep(0.3, 0.6, m)), u.c[3].rgb, smoothstep(0.6, 0.85, m));
    float dens = (0.65 * smoothstep(0.3, 0.9, cloud) + 0.7 * fil) * edge * (1.0 - 0.6 * dust);
    float3 col = screen(u.base.rgb, tint * dens);
    col = screen(col, u.c[0].rgb * fil * fil * edge * 0.35);
    return screen(col, tint * 0.04 * fbm(q * 3.5));
}

fragment float4 nebulaFragment(float4 pos [[position]], constant U &u [[buffer(0)]]) {
    float2 p = pos.xy * u.down;
    float n = floor(u.zoom), f = u.zoom - n;
    float2 c = u.size * 0.5;
    float3 a = nebula(u, c + (p - c) / exp2(f), p, n);
    if (f < 0.001) return float4(a, 1.0);
    float3 b = nebula(u, c + (p - c) / exp2(f - 1.0), p, n + 1.0);
    return float4(mix(a, b, smoothstep(0.0, 1.0, f)), 1.0);
}

static float3 nebulaAt(texture2d<float> tex, constant U &u, float2 p) {
    constexpr sampler smp(filter::linear, address::clamp_to_edge);
    return tex.sample(smp, p / u.size).rgb;
}

static float3 dots(constant U &u, texture2d<float> tex, float2 p) {
    float P = u.pitch;
    float2 ctr = (floor(p / P) + 0.5) * P;
    float3 f = nebulaAt(tex, u, ctr);
    float baseL = dot(u.base.rgb, float3(0.2126, 0.7152, 0.0722));
    float v = saturate((dot(f, float3(0.2126, 0.7152, 0.0722)) - baseL) / (1.0 - baseL));
    float r = P * 0.5 * (0.22 + 0.78 * sqrt(v));
    float m = 1.0 - smoothstep(r - u.px, r + u.px, length(p - ctr));
    float3 lit = mix(float3(0.13), f * 1.12, smoothstep(0.0, 0.3, v));
    float3 under = u.base.rgb * 0.8 + 0.28 * (nebulaAt(tex, u, p) - u.base.rgb);
    return mix(under, lit, m);
}

static float scanline(constant U &u, float y) {
    return 1.0 - u.depth * (1.0 - pow(abs(sin(3.14159265 * y / u.scan)), 0.7));
}

fragment float4 dotsFragment(float4 pos [[position]], constant U &u [[buffer(0)]], texture2d<float> tex [[texture(0)]]) {
    float2 uv = pos.xy / u.size * 2.0 - 1.0;
    float2 q = (uv * (1.0 + 0.035 * dot(uv, uv)) * 0.5 + 0.5) * u.size;
    float3 col = dots(u, tex, q);
    if (u.stars > 0.0) col = screen(col, starfield(u, q) * u.stars);
    col *= scanline(u, q.y);
    col *= 1.0 - 0.45 * smoothstep(0.55, 1.45, length(uv * float2(1.0, 0.85)));
    col = col + u.flash * 0.35;
    col += (hash(pos.xy + fract(u.t) * 97.0) - 0.5) * 0.035;
    return float4(col, 1.0);
}
"""

private struct FieldUniforms {
    var size: SIMD2<Float>
    var t, pitch, scan, px, depth, stars, down, zoom, flash: Float
    var base, quiet: SIMD4<Float>
    var c0, c1, c2, c3: SIMD4<Float>
}

final class RoundupFieldPipeline {
    let device: any MTLDevice
    fileprivate let queue: any MTLCommandQueue
    fileprivate let nebula: any MTLRenderPipelineState
    fileprivate let dots: any MTLRenderPipelineState
    nonisolated fileprivate static let nebulaFormat = MTLPixelFormat.rgba16Float
    nonisolated fileprivate static let format = MTLPixelFormat.bgra8Unorm

    private nonisolated init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue(),
              let library = try? device.makeLibrary(source: fieldSource, options: nil) else { return nil }
        let pass = { (fragment: String, format: MTLPixelFormat) -> (any MTLRenderPipelineState)? in
            let desc = MTLRenderPipelineDescriptor()
            desc.vertexFunction = library.makeFunction(name: "fieldVertex")
            desc.fragmentFunction = library.makeFunction(name: fragment)
            desc.colorAttachments[0].pixelFormat = format
            return try? device.makeRenderPipelineState(descriptor: desc)
        }
        guard let nebula = pass("nebulaFragment", Self.nebulaFormat), let dots = pass("dotsFragment", Self.format) else { return nil }
        self.device = device
        self.queue = queue
        self.nebula = nebula
        self.dots = dots
    }

    @MainActor private static var made: RoundupFieldPipeline?

    /// compiled once a run and shared by the banner and the story.
    @MainActor static func make() async -> RoundupFieldPipeline? {
        if let made { return made }
        let pipeline = await Task.detached(priority: .userInitiated) { RoundupFieldPipeline() }.value
        made = made ?? pipeline
        return made
    }

    struct Frame: Equatable {
        var colors: [RGBA]
        var quiet = T.roundupQuiet
        var zoom: Float = 0
        var flash: Float = 0
        var t: Float = 0
        var depth = T.roundupScanDepth
    }

    fileprivate func nebulaTexture(_ w: Int, _ h: Int, reuse: (any MTLTexture)?) -> (any MTLTexture)? {
        let w = max(1, Int((Float(w) / T.roundupFieldDown).rounded(.up))), h = max(1, Int((Float(h) / T.roundupFieldDown).rounded(.up)))
        if let reuse, reuse.width == w, reuse.height == h { return reuse }
        let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: Self.nebulaFormat, width: w, height: h, mipmapped: false)
        desc.usage = [.renderTarget, .shaderRead]
        desc.storageMode = .private
        return device.makeTexture(descriptor: desc)
    }

    fileprivate func encode(_ frame: Frame, into target: MTLRenderPassDescriptor, size: CGSize, scale: CGFloat, low: any MTLTexture, buffer: any MTLCommandBuffer) {
        guard frame.colors.count == 4 else { return }
        func v(_ c: RGBA) -> SIMD4<Float> { SIMD4(Float(c.r), Float(c.g), Float(c.b), 1) }
        let k = Float(scale)
        let pitch = T.roundupDotPitch * k
        var u = FieldUniforms(size: SIMD2(Float(size.width), Float(size.height)), t: frame.t, pitch: pitch, scan: pitch / 2, px: max(1, k / 2),
                              depth: frame.depth, stars: T.roundupStars, down: T.roundupFieldDown, zoom: frame.zoom, flash: frame.flash,
                              base: v(T.roundupFieldBase), quiet: frame.quiet,
                              c0: v(frame.colors[0]), c1: v(frame.colors[1]), c2: v(frame.colors[2]), c3: v(frame.colors[3]))
        let first = MTLRenderPassDescriptor()
        first.colorAttachments[0].texture = low
        first.colorAttachments[0].loadAction = .dontCare
        first.colorAttachments[0].storeAction = .store
        guard let a = buffer.makeRenderCommandEncoder(descriptor: first) else { return }
        a.setRenderPipelineState(nebula)
        a.setFragmentBytes(&u, length: MemoryLayout<FieldUniforms>.stride, index: 0)
        a.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        a.endEncoding()
        guard let b = buffer.makeRenderCommandEncoder(descriptor: target) else { return }
        b.setRenderPipelineState(dots)
        b.setFragmentBytes(&u, length: MemoryLayout<FieldUniforms>.stride, index: 0)
        b.setFragmentTexture(low, index: 0)
        b.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        b.endEncoding()
    }

    func still(_ frame: Frame, size: CGSize, scale: CGFloat) -> CGImage? {
        let w = Int(size.width * scale), h = Int(size.height * scale)
        let desc = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: Self.format, width: w, height: h, mipmapped: false)
        desc.usage = [.renderTarget, .shaderRead]
        desc.storageMode = .shared
        guard let target = device.makeTexture(descriptor: desc), let low = nebulaTexture(w, h, reuse: nil), let buffer = queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = target
        pass.colorAttachments[0].loadAction = .dontCare
        pass.colorAttachments[0].storeAction = .store
        encode(frame, into: pass, size: CGSize(width: w, height: h), scale: scale, low: low, buffer: buffer)
        buffer.commit()
        buffer.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: w * h * 4)
        target.getBytes(&bytes, bytesPerRow: w * 4, from: MTLRegionMake2D(0, 0, w, h), mipmapLevel: 0)
        let info = CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB), let data = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: space, bitmapInfo: info,
                       provider: data, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
    }
}

final class RoundupFieldView: MTKView {
    private let pipeline: RoundupFieldPipeline
    private var low: (any MTLTexture)?
    private var drawnFrame: RoundupFieldPipeline.Frame?
    private var drawnSize: CGSize = .zero
    var shown = RoundupFieldPipeline.Frame(colors: [])
    var clock: () -> Float = { 0 }
    var running = false {
        didSet {
            guard running != oldValue else { return }
            isPaused = !running
            enableSetNeedsDisplay = !running
            if !running { needsDisplay = true }
        }
    }

    init(pipeline: RoundupFieldPipeline) {
        self.pipeline = pipeline
        super.init(frame: .zero, device: pipeline.device)
        colorPixelFormat = RoundupFieldPipeline.format
        colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        preferredFramesPerSecond = T.roundupFieldRate
        isPaused = true
        enableSetNeedsDisplay = true
        layer?.isOpaque = true
    }

    required init(coder: NSCoder) { fatalError("not used") }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        needsDisplay = true
    }

    func refresh() {
        guard !running, shown != drawnFrame || drawableSize != drawnSize else { return }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        var f = shown
        if running { f.t = clock() }
        let size = drawableSize
        guard let pass = currentRenderPassDescriptor, let drawable = currentDrawable, let buffer = pipeline.queue.makeCommandBuffer(),
              let low = pipeline.nebulaTexture(Int(size.width), Int(size.height), reuse: low) else { return }
        self.low = low
        pipeline.encode(f, into: pass, size: size, scale: window?.backingScaleFactor ?? 2, low: low, buffer: buffer)
        #if DEBUG
        RoundupPerf.field(buffer)
        #endif
        buffer.present(drawable)
        buffer.commit()
        drawnFrame = shown
        drawnSize = size
    }
}

struct RoundupField: NSViewRepresentable {
    let pipeline: RoundupFieldPipeline
    let shown: RoundupFieldPipeline.Frame
    let still: Bool
    let clock: () -> Float
    @Environment(\.motionLive) private var live

    func makeNSView(context: Context) -> RoundupFieldView { RoundupFieldView(pipeline: pipeline) }
    func updateNSView(_ view: RoundupFieldView, context: Context) {
        view.shown = shown
        view.clock = clock
        view.running = live && !still
        view.refresh()
    }
}

#if DEBUG
@MainActor enum RoundupPerf {
    static let on = UserDefaults.standard.bool(forKey: "roundupPerf")
    private static var ui = 0, fields = 0, gpu: [Double] = [], since = CACurrentMediaTime()

    static func slide() {
        guard on else { return }
        ui += 1
        report()
    }

    static func field(_ buffer: any MTLCommandBuffer) {
        guard on else { return }
        fields += 1
        buffer.addCompletedHandler { b in
            let ms = (b.gpuEndTime - b.gpuStartTime) * 1000
            Task { @MainActor in gpu.append(ms) }
        }
        report()
    }

    private static func report() {
        let now = CACurrentMediaTime()
        guard now - since >= 1 else { return }
        let g = gpu.sorted()
        print(String(format: "roundup perf ui=%d field=%d gpu median %.2f max %.2f ms", ui, fields, g.isEmpty ? 0 : g[g.count / 2], g.last ?? 0))
        fflush(stdout)
        ui = 0; fields = 0; gpu = []; since = now
    }
}
#endif
