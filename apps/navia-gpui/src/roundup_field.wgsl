
struct U {
    origin: vec2<f32>,
    size: vec2<f32>,
    t: f32,
    pitch: f32,
    scan: f32,
    px: f32,
    depth: f32,
    stars: f32,
    down: f32,
    zoom: f32,
    flash: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
    base: vec4<f32>,
    quiet: vec4<f32>,
    c: array<vec4<f32>, 4>,
}

@group(0) @binding(0) var<uniform> u: U;
@group(0) @binding(1) var low: texture_2d<f32>;
@group(0) @binding(2) var low_sampler: sampler;

@vertex
fn field_vertex(@builtin(vertex_index) id: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((id << 1u) & 2u), f32(id & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}

// an integer hash of the point's bits: a sine hash depends on how precise the GPU's sine is, and some turn it blocky.
fn hash(p: vec2<f32>) -> f32 {
    var h = (bitcast<u32>(p.x) * 0x27d4eb2du) ^ (bitcast<u32>(p.y) * 0x165667b1u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h >> 8u) / 16777216.0;
}

fn starfield(p: vec2<f32>) -> vec3<f32> {
    let k = u.size.x / 1400.0;
    let cell = 46.0 * k;
    let q = p + vec2<f32>(u.t * 1.2, u.t * 0.35) * k;
    var sum = vec3<f32>(0.0);
    for (var oy: i32 = -1; oy <= 1; oy = oy + 1) {
        for (var ox: i32 = -1; ox <= 1; ox = ox + 1) {
            let id = floor(q / cell) + vec2<f32>(f32(ox), f32(oy));
            let h = hash(id);
            if (h > 0.42) {
                continue;
            }
            let at = (id + vec2<f32>(hash(id + 3.1), hash(id + 7.7))) * cell;
            let d = q - at;
            let big = hash(id + 11.3);
            if (big <= 0.86 && dot(d, d) > 36.0 * k * k) {
                continue;
            }
            let tw = 0.65 + 0.35 * sin(u.t * (0.6 + 1.4 * hash(id + 5.0)) + 6.28 * h);
            let bright = (0.3 + 0.7 * big * big) * tw;
            let r = (0.9 + 1.8 * big * big) * k;
            var s = exp(-dot(d, d) / (r * r));
            if (big > 0.86) {
                s = s + 0.35 * exp(-dot(d, d) / (40.0 * k * k));
                let len = 28.0 * k * tw;
                let w = 0.8 * k;
                s = s + 0.9 * (exp(-abs(d.x) / (len * 0.25)) * exp(-d.y * d.y / (w * w)) + exp(-abs(d.y) / (len * 0.25)) * exp(-d.x * d.x / (w * w)));
            }
            let tint = mix(vec3<f32>(1.0), mix(u.c[0].rgb, u.c[1].rgb, hash(id + 2.0)), 0.35 * hash(id + 9.0));
            sum = sum + tint * s * bright;
        }
    }
    let sh = p / u.size;
    let lo = smoothstep(u.quiet.xy - 0.06, u.quiet.xy, sh);
    let hi = 1.0 - smoothstep(u.quiet.zw, u.quiet.zw + 0.06, sh);
    return sum * (1.0 - 0.8 * lo.x * lo.y * hi.x * hi.y);
}

fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let w = f * f * (3.0 - 2.0 * f);
    let a = hash(i);
    let b = hash(i + vec2<f32>(1.0, 0.0));
    let c = hash(i + vec2<f32>(0.0, 1.0));
    let d = hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, w.x), mix(c, d, w.x), w.y);
}

fn fbm(start: vec2<f32>) -> f32 {
    var p = start;
    var v = 0.0;
    var a = 0.5;
    for (var i: i32 = 0; i < 3; i = i + 1) {
        v = v + a * vnoise(p);
        p = vec2<f32>(1.6 * p.x - 1.2 * p.y, 1.2 * p.x + 1.6 * p.y) + 3.7;
        a = a * 0.5;
    }
    return v;
}

fn screen(a: vec3<f32>, b: vec3<f32>) -> vec3<f32> {
    return 1.0 - (1.0 - a) * (1.0 - saturate(b));
}

fn nebula(p: vec2<f32>, ps: vec2<f32>, seed: f32) -> vec3<f32> {
    let q = p / max(u.size.y, u.size.x * 0.625) * 2.4 + seed * vec2<f32>(17.3, 9.1);
    let t = u.t;
    let c = ps / u.size - 0.5;
    let edge = 0.04 + 0.96 * smoothstep(0.3, 0.85, length(c * vec2<f32>(1.0, 1.45)));
    let w = vec2<f32>(fbm(q * 0.8 + t * 0.015), fbm(q * 0.8 + 4.4 - t * 0.01));
    let cloud = fbm(q + 2.2 * w);
    let ridge = 1.0 - abs(2.0 * fbm(q * 1.3 + 1.6 * w + 7.0) - 1.0);
    let fil = ridge * ridge * ridge * ridge * ridge;
    let dust = smoothstep(0.5, 0.8, fbm(q * 2.2 + 11.0 + w));
    let m = fbm(q * 0.5 + w + 3.0);
    let tint = mix(mix(u.c[2].rgb, u.c[1].rgb, smoothstep(0.3, 0.6, m)), u.c[3].rgb, smoothstep(0.6, 0.85, m));
    let dens = (0.65 * smoothstep(0.3, 0.9, cloud) + 0.7 * fil) * edge * (1.0 - 0.6 * dust);
    var col = screen(u.base.rgb, tint * dens);
    col = screen(col, u.c[0].rgb * fil * fil * edge * 0.35);
    return screen(col, tint * 0.04 * fbm(q * 3.5));
}

@fragment
fn field_low(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let p = pos.xy * u.down;
    let n = floor(u.zoom);
    let f = u.zoom - n;
    let c = u.size * 0.5;
    let a = nebula(c + (p - c) / exp2(f), p, n);
    if (f < 0.001) {
        return vec4<f32>(a, 1.0);
    }
    let b = nebula(c + (p - c) / exp2(f - 1.0), p, n + 1.0);
    return vec4<f32>(mix(a, b, smoothstep(0.0, 1.0, f)), 1.0);
}

fn nebula_at(p: vec2<f32>) -> vec3<f32> {
    return textureSampleLevel(low, low_sampler, p / (vec2<f32>(textureDimensions(low)) * u.down), 0.0).rgb;
}

fn dots(p: vec2<f32>) -> vec3<f32> {
    let pitch = u.pitch;
    let ctr = (floor(p / pitch) + 0.5) * pitch;
    let f = nebula_at(ctr);
    let base_l = dot(u.base.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let v = saturate((dot(f, vec3<f32>(0.2126, 0.7152, 0.0722)) - base_l) / (1.0 - base_l));
    let r = pitch * 0.5 * (0.22 + 0.78 * sqrt(v));
    let m = 1.0 - smoothstep(r - u.px, r + u.px, length(p - ctr));
    let lit = mix(vec3<f32>(0.13), f * 1.12, smoothstep(0.0, 0.3, v));
    let under = u.base.rgb * 0.8 + 0.28 * (nebula_at(p) - u.base.rgb);
    return mix(under, lit, m);
}

fn scanline(y: f32) -> f32 {
    return 1.0 - u.depth * (1.0 - pow(abs(sin(3.14159265 * y / u.scan)), 0.7));
}

@fragment
fn field_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let pos = frag.xy - u.origin;
    let uv = pos / u.size * 2.0 - 1.0;
    let q = (uv * (1.0 + 0.035 * dot(uv, uv)) * 0.5 + 0.5) * u.size;
    var col = dots(q);
    if (u.stars > 0.0) {
        col = screen(col, starfield(q) * u.stars);
    }
    col = col * scanline(q.y);
    col = col * (1.0 - 0.45 * smoothstep(0.55, 1.45, length(uv * vec2<f32>(1.0, 0.85))));
    col = col + u.flash * 0.35;
    col = col + (hash(pos + fract(u.t) * 97.0) - 0.5) * 0.035;
    return vec4<f32>(col, 1.0);
}
