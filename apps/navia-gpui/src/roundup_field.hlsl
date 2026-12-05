
cbuffer FieldUniforms : register(b3) {
    float2 origin;
    float2 size;
    float t;
    float pitch;
    float scan;
    float px;
    float depth;
    float stars;
    float down;
    float zoom;
    float flash;
    float pad0;
    float pad1;
    float pad2;
    float4 base;
    float4 quiet;
    float4 c[4];
};

Texture2D<float4> low_tex : register(t5);
SamplerState low_sampler : register(s2);

float4 field_vertex(uint id : SV_VertexID) : SV_Position {
    float2 p = float2((id << 1) & 2, id & 2);
    return float4(p * 2.0 - 1.0, 0.0, 1.0);
}

// an integer hash of the point's bits: a sine hash depends on how precise the GPU's sine is, and some turn it blocky.
float hash(float2 p) {
    uint h = (asuint(p.x) * 0x27d4eb2du) ^ (asuint(p.y) * 0x165667b1u);
    h = (h ^ (h >> 15)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12)) * 0x297a2d39u;
    h = h ^ (h >> 15);
    return (float)(h >> 8) / 16777216.0;
}

float3 starfield(float2 p) {
    float k = size.x / 1400.0;
    float cell = 46.0 * k;
    float2 q = p + float2(t * 1.2, t * 0.35) * k;
    float3 sum = float3(0.0, 0.0, 0.0);
    [loop] for (int oy = -1; oy <= 1; oy++) {
        [loop] for (int ox = -1; ox <= 1; ox++) {
            float2 id = floor(q / cell) + float2(ox, oy);
            float h = hash(id);
            if (h > 0.42) continue;
            float2 at = (id + float2(hash(id + 3.1), hash(id + 7.7))) * cell;
            float2 d = q - at;
            float big = hash(id + 11.3);
            if (big <= 0.86 && dot(d, d) > 36.0 * k * k) continue;
            float tw = 0.65 + 0.35 * sin(t * (0.6 + 1.4 * hash(id + 5.0)) + 6.28 * h);
            float bright = (0.3 + 0.7 * big * big) * tw;
            float r = (0.9 + 1.8 * big * big) * k;
            float s = exp(-dot(d, d) / (r * r));
            if (big > 0.86) {
                s += 0.35 * exp(-dot(d, d) / (40.0 * k * k));
                float len = 28.0 * k * tw, w = 0.8 * k;
                s += 0.9 * (exp(-abs(d.x) / (len * 0.25)) * exp(-d.y * d.y / (w * w)) + exp(-abs(d.y) / (len * 0.25)) * exp(-d.x * d.x / (w * w)));
            }
            float3 tint = lerp(float3(1.0, 1.0, 1.0), lerp(c[0].rgb, c[1].rgb, hash(id + 2.0)), 0.35 * hash(id + 9.0));
            sum += tint * s * bright;
        }
    }
    float2 sh = p / size;
    float2 lo = smoothstep(quiet.xy - 0.06, quiet.xy, sh), hi = 1.0 - smoothstep(quiet.zw, quiet.zw + 0.06, sh);
    return sum * (1.0 - 0.8 * lo.x * lo.y * hi.x * hi.y);
}

float vnoise(float2 p) {
    float2 i = floor(p), f = frac(p);
    float2 w = f * f * (3.0 - 2.0 * f);
    float a = hash(i), b = hash(i + float2(1, 0)), cc = hash(i + float2(0, 1)), d = hash(i + float2(1, 1));
    return lerp(lerp(a, b, w.x), lerp(cc, d, w.x), w.y);
}

float fbm(float2 p) {
    float v = 0.0, a = 0.5;
    [unroll] for (int i = 0; i < 3; i++) { v += a * vnoise(p); p = float2(1.6 * p.x - 1.2 * p.y, 1.2 * p.x + 1.6 * p.y) + 3.7; a *= 0.5; }
    return v;
}

float3 screen(float3 a, float3 b) { return 1.0 - (1.0 - a) * (1.0 - saturate(b)); }

float3 nebula(float2 p, float2 ps, float seed) {
    float2 q = p / max(size.y, size.x * 0.625) * 2.4 + seed * float2(17.3, 9.1);
    float2 cc = ps / size - 0.5;
    float edge = 0.04 + 0.96 * smoothstep(0.3, 0.85, length(cc * float2(1.0, 1.45)));
    float2 w = float2(fbm(q * 0.8 + t * 0.015), fbm(q * 0.8 + 4.4 - t * 0.01));
    float cloud = fbm(q + 2.2 * w);
    float ridge = 1.0 - abs(2.0 * fbm(q * 1.3 + 1.6 * w + 7.0) - 1.0);
    float fil = ridge * ridge * ridge * ridge * ridge;
    float dust = smoothstep(0.5, 0.8, fbm(q * 2.2 + 11.0 + w));
    float m = fbm(q * 0.5 + w + 3.0);
    float3 tint = lerp(lerp(c[2].rgb, c[1].rgb, smoothstep(0.3, 0.6, m)), c[3].rgb, smoothstep(0.6, 0.85, m));
    float dens = (0.65 * smoothstep(0.3, 0.9, cloud) + 0.7 * fil) * edge * (1.0 - 0.6 * dust);
    float3 col = screen(base.rgb, tint * dens);
    col = screen(col, c[0].rgb * fil * fil * edge * 0.35);
    return screen(col, tint * 0.04 * fbm(q * 3.5));
}

float4 field_low(float4 pos : SV_Position) : SV_Target {
    float2 p = pos.xy * down;
    float n = floor(zoom), f = zoom - n;
    float2 ctr = size * 0.5;
    float3 a = nebula(ctr + (p - ctr) / exp2(f), p, n);
    if (f < 0.001) return float4(a, 1.0);
    float3 b = nebula(ctr + (p - ctr) / exp2(f - 1.0), p, n + 1.0);
    return float4(lerp(a, b, smoothstep(0.0, 1.0, f)), 1.0);
}

float3 nebula_at(float2 p) {
    float w, h;
    low_tex.GetDimensions(w, h);
    return low_tex.SampleLevel(low_sampler, p / (float2(w, h) * down), 0.0).rgb;
}

float3 dots(float2 p) {
    float2 ctr = (floor(p / pitch) + 0.5) * pitch;
    float3 f = nebula_at(ctr);
    float base_l = dot(base.rgb, float3(0.2126, 0.7152, 0.0722));
    float v = saturate((dot(f, float3(0.2126, 0.7152, 0.0722)) - base_l) / (1.0 - base_l));
    float r = pitch * 0.5 * (0.22 + 0.78 * sqrt(v));
    float m = 1.0 - smoothstep(r - px, r + px, length(p - ctr));
    float3 lit = lerp(float3(0.13, 0.13, 0.13), f * 1.12, smoothstep(0.0, 0.3, v));
    float3 under = base.rgb * 0.8 + 0.28 * (nebula_at(p) - base.rgb);
    return lerp(under, lit, m);
}

float scanline(float y) { return 1.0 - depth * (1.0 - pow(abs(sin(3.14159265 * y / scan)), 0.7)); }

float4 field_main(float4 frag : SV_Position) : SV_Target {
    float2 pos = frag.xy - origin;
    float2 uv = pos / size * 2.0 - 1.0;
    float2 q = (uv * (1.0 + 0.035 * dot(uv, uv)) * 0.5 + 0.5) * size;
    float3 col = dots(q);
    if (stars > 0.0) col = screen(col, starfield(q) * stars);
    col *= scanline(q.y);
    col *= 1.0 - 0.45 * smoothstep(0.55, 1.45, length(uv * float2(1.0, 0.85)));
    col = col + flash * 0.35;
    col += (hash(pos + frac(t) * 97.0) - 0.5) * 0.035;
    return float4(col, 1.0);
}
