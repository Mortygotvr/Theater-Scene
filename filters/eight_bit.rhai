// eight_bit.rhai — Theater 8-Bit: the source as an old game console would
// show it: big pixels, few colours. An OBS filter hosted by Theater Scene.
//
// eight_bit_hit.lua is the same look as an Impact Reaction (for a moment, when
// a redeem hits the target): a change to the colours here goes there too.

const ID = "theater_eight_bit_filter";
const NAME = "Theater 8-Bit";

const SHADER = `
uniform float4x4 ViewProj;
uniform texture2d image;

uniform float width;       // the source's size, pixels
uniform float height;
uniform float pixel_size;  // a big pixel's side, in the source's pixels
uniform float palette;     // 0: its own colours, 1: 256, 2: NES, 3: Game Boy
uniform float dither;      // 0-1
uniform float crisp;       // 1: each big pixel is there or not, never half see-through

sampler_state textureSampler {
    Filter    = Linear;
    AddressU  = Clamp;
    AddressV  = Clamp;
};

struct VertData {
    float4 pos : POSITION;
    float2 uv  : TEXCOORD0;
};

VertData VSDefault(VertData v_in) {
    VertData vert_out;
    vert_out.pos = mul(float4(v_in.pos.xyz, 1.0), ViewProj);
    vert_out.uv  = v_in.uv;
    return vert_out;
}

// The closer to c of best (its colour, and its distance in w) and p
// (0-255). Green counts most, as the eye sees it
float4 nearer(float4 best, float3 c, float3 p) {
    float3 q = p / 255.0;
    float3 d = (c - q) * float3(0.55, 0.77, 0.33);
    float dist = dot(d, d);
    return dist < best.w ? float4(q, dist) : best;
}

// The NES's colours
float3 nes(float3 c) {
    float4 b = float4(0.0, 0.0, 0.0, 10.0);
    b = nearer(b, c, float3(124.0, 124.0, 124.0));
    b = nearer(b, c, float3(0.0, 0.0, 252.0));
    b = nearer(b, c, float3(0.0, 0.0, 188.0));
    b = nearer(b, c, float3(68.0, 40.0, 188.0));
    b = nearer(b, c, float3(148.0, 0.0, 132.0));
    b = nearer(b, c, float3(168.0, 0.0, 32.0));
    b = nearer(b, c, float3(168.0, 16.0, 0.0));
    b = nearer(b, c, float3(136.0, 20.0, 0.0));
    b = nearer(b, c, float3(80.0, 48.0, 0.0));
    b = nearer(b, c, float3(0.0, 120.0, 0.0));
    b = nearer(b, c, float3(0.0, 104.0, 0.0));
    b = nearer(b, c, float3(0.0, 88.0, 0.0));
    b = nearer(b, c, float3(0.0, 64.0, 88.0));
    b = nearer(b, c, float3(188.0, 188.0, 188.0));
    b = nearer(b, c, float3(0.0, 120.0, 248.0));
    b = nearer(b, c, float3(0.0, 88.0, 248.0));
    b = nearer(b, c, float3(104.0, 68.0, 252.0));
    b = nearer(b, c, float3(216.0, 0.0, 204.0));
    b = nearer(b, c, float3(228.0, 0.0, 88.0));
    b = nearer(b, c, float3(248.0, 56.0, 0.0));
    b = nearer(b, c, float3(228.0, 92.0, 16.0));
    b = nearer(b, c, float3(172.0, 124.0, 0.0));
    b = nearer(b, c, float3(0.0, 184.0, 0.0));
    b = nearer(b, c, float3(0.0, 168.0, 0.0));
    b = nearer(b, c, float3(0.0, 168.0, 68.0));
    b = nearer(b, c, float3(0.0, 136.0, 136.0));
    b = nearer(b, c, float3(248.0, 248.0, 248.0));
    b = nearer(b, c, float3(60.0, 188.0, 252.0));
    b = nearer(b, c, float3(104.0, 136.0, 252.0));
    b = nearer(b, c, float3(152.0, 120.0, 248.0));
    b = nearer(b, c, float3(248.0, 120.0, 248.0));
    b = nearer(b, c, float3(248.0, 88.0, 152.0));
    b = nearer(b, c, float3(248.0, 120.0, 88.0));
    b = nearer(b, c, float3(252.0, 160.0, 68.0));
    b = nearer(b, c, float3(248.0, 184.0, 0.0));
    b = nearer(b, c, float3(184.0, 248.0, 24.0));
    b = nearer(b, c, float3(88.0, 216.0, 84.0));
    b = nearer(b, c, float3(88.0, 248.0, 152.0));
    b = nearer(b, c, float3(0.0, 232.0, 216.0));
    b = nearer(b, c, float3(120.0, 120.0, 120.0));
    b = nearer(b, c, float3(252.0, 252.0, 252.0));
    b = nearer(b, c, float3(164.0, 228.0, 252.0));
    b = nearer(b, c, float3(184.0, 184.0, 248.0));
    b = nearer(b, c, float3(216.0, 184.0, 248.0));
    b = nearer(b, c, float3(248.0, 184.0, 248.0));
    b = nearer(b, c, float3(248.0, 164.0, 192.0));
    b = nearer(b, c, float3(240.0, 208.0, 176.0));
    b = nearer(b, c, float3(252.0, 224.0, 168.0));
    b = nearer(b, c, float3(248.0, 216.0, 120.0));
    b = nearer(b, c, float3(216.0, 248.0, 120.0));
    b = nearer(b, c, float3(184.0, 248.0, 184.0));
    b = nearer(b, c, float3(184.0, 248.0, 216.0));
    b = nearer(b, c, float3(0.0, 252.0, 252.0));
    b = nearer(b, c, float3(248.0, 216.0, 248.0));
    b = nearer(b, c, float3(0.0, 0.0, 0.0));
    return b.rgb;
}

float bayer2(float2 a) {
    a = floor(a);
    return frac(a.x * 0.5 + a.y * a.y * 0.75);
}

// The dither pattern at a big pixel: -0.5 to 0.5, over 4 x 4 of them
float bayer4(float2 a) {
    return bayer2(a * 0.5) * 0.25 + bayer2(a) - 0.46875;
}

// c in the palette (1: 256 colours, 2: NES, 3: Game Boy), d: its dither
float3 to_palette(float3 c, float d, float which) {
    c = saturate(c);
    if (which > 2.5) {
        float l = floor(saturate(dot(c, float3(0.299, 0.587, 0.114))) * 3.0 + 0.5 + d);
        if (l < 0.5) return float3(15.0, 56.0, 15.0) / 255.0;
        if (l < 1.5) return float3(48.0, 98.0, 48.0) / 255.0;
        if (l < 2.5) return float3(139.0, 172.0, 15.0) / 255.0;
        return float3(155.0, 188.0, 15.0) / 255.0;
    }
    if (which > 1.5)
        return nes(saturate(c + d * 0.2));
    // 8 bits a pixel: 3 red, 3 green, 2 blue
    float3 steps = float3(7.0, 7.0, 3.0);
    return saturate(floor(c * steps + 0.5 + d) / steps);
}

float4 PSDefault(VertData v_in) : TARGET {
    float2 size = float2(max(width, 1.0), max(height, 1.0));
    float side = max(pixel_size, 1.0);
    float2 cell = floor(v_in.uv * size / side);
    // The big pixel's colour: the average of what it covers, the
    // see-through parts left out
    float3 sum = float3(0.0, 0.0, 0.0);
    float a = 0.0;
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            float2 at = (cell + (float2(float(x), float(y)) + 0.5) / 4.0) * side / size;
            float4 s = image.Sample(textureSampler, at);
            sum += s.rgb * s.a;
            a += s.a;
        }
    }
    float3 c = sum / max(a, 0.0001);
    a = a / 16.0;
    if (palette > 0.5)
        c = to_palette(c, bayer4(cell) * saturate(dither), palette);
    if (crisp > 0.5)
        a = a >= 0.5 ? 1.0 : 0.0;
    return float4(c, a);
}

technique Draw {
    pass {
        vertex_shader = VSDefault(v_in);
        pixel_shader  = PSDefault(v_in);
    }
}
`;

fn defaults() {
    #{ pixel_size: 8, palette: 1, dither: 0.5, crisp: true }
}

fn properties() {
    [
        int_slider("pixel_size", "Pixel size", 1, 64, 1),
        choice("palette", "Colours", [
            ["256 colours (8-bit)", 1],
            ["NES", 2],
            ["Game Boy (4 greens)", 3],
            ["Its own colours (big pixels only)", 0],
        ]),
        slider("dither", "Dither (mixes colours in a pattern)", 0.0, 1.0, 0.01),
        toggle("crisp", "Hard edges (off: keeps see-through parts see-through)"),
    ]
}

fn tick(dt) {
    let s = this.settings;
    #{
        width: this.width,
        height: this.height,
        pixel_size: s.pixel_size,
        palette: s.palette,
        dither: s.dither,
        crisp: if s.crisp { 1.0 } else { 0.0 },
    }
}
