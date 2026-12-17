-- eight_bit_hit.lua
-- Theater Scene Impact Reaction: 8-Bit Hit
--
-- The target breaks down into an old game's picture: its pixels double in
-- size step by step, its colours drop to the palette, it stays so, then
-- comes back by the end of the reaction's Duration.
--
-- Pick "eight_bit_hit" as a redeem's Impact Reaction. The defaults at the
-- bottom are its settings in the Studio. On a Puppet, its pixels follow a
-- bone (bone: the Studio lists them), moving and turning with it. For a source that's always 8-bit:
-- the "Theater 8-Bit" filter (eight_bit.rhai, the same colours: a change to
-- them here goes there too).

obs = obslua

local shader_code = [[
uniform float4x4 ViewProj;
uniform texture2d image;

// Theater Scene sets these
uniform float time;         // seconds since the hit
uniform float duration;     // seconds
uniform float view_width;   // canvas pixels across uv 0..1
uniform float view_height;

uniform float bone_x;       // the Puppet bone it follows, uv (the middle without one)
uniform float bone_y;
uniform float bone_angle;   // how it's turned, radians

uniform float pixel_size;   // a big pixel's side, canvas pixels
uniform float palette;      // 1: 256 colours, 2: NES, 3: Game Boy, 0: its own
uniform float dither;       // 0-1
uniform float fade_share;   // share of the duration spent going in, and again coming back

sampler_state textureSampler {
    Filter    = Linear;
    AddressU  = Border;
    AddressV  = Border;
    BorderColor = 00000000;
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
    float4 own = image.Sample(textureSampler, v_in.uv);
    float2 view = float2(max(view_width, 1.0), max(view_height, 1.0));

    // How far into the look: 0 to 1, 1 in the middle, 0 again at the end
    float along = saturate(time / max(duration, 0.001));
    float amount = saturate(min(along, 1.0 - along) / clamp(fade_share, 0.001, 0.5));
    // Its pixels double in size, a step at a time
    float full = max(pixel_size, 1.0);
    float side = max(min(pow(2.0, ceil(log2(full) * amount)), full), 1.0);

    // The big pixels sit on the bone and turn with it: they stay on the
    // avatar as it moves, rather than crawling over it
    float2 bone = float2(bone_x, bone_y);
    float co = cos(bone_angle);
    float si = sin(bone_angle);
    float2 off = (v_in.uv - bone) * view;
    float2 cell = floor(float2(co * off.x + si * off.y, co * off.y - si * off.x) / side);
    // (The capture's colours are already multiplied by their alpha)
    float4 sum = float4(0.0, 0.0, 0.0, 0.0);
    for (int y = 0; y < 4; y++) {
        for (int x = 0; x < 4; x++) {
            float2 p = (cell + (float2(float(x), float(y)) + 0.5) / 4.0) * side;
            float2 at = float2(co * p.x - si * p.y, si * p.x + co * p.y) / view + bone;
            sum += image.Sample(textureSampler, at);
        }
    }
    float a = sum.a / 16.0 >= 0.5 ? 1.0 : 0.0;
    float3 c = saturate(sum.rgb / max(sum.a, 0.0001));
    if (palette > 0.5)
        c = lerp(c, to_palette(c, bayer4(cell) * saturate(dither), palette), saturate(amount * 2.0));
    // As it is when the look is gone
    return lerp(own, float4(c * a, a), saturate(amount * 8.0));
}

technique Draw {
    pass {
        vertex_shader = VSDefault(v_in);
        pixel_shader  = PSDefault(v_in);
    }
}
]]

-- Theater reads these defaults as the reaction's settings
function get_defaults(settings)
    obs.obs_data_set_default_double(settings, "bone", 1.0)
    obs.obs_data_set_default_double(settings, "pixel_size", 12.0)
    obs.obs_data_set_default_double(settings, "palette", 1.0)
    obs.obs_data_set_default_double(settings, "dither", 0.5)
    obs.obs_data_set_default_double(settings, "fade_share", 0.2)
end

function script_description()
    return [[<h2>8-Bit Hit</h2>
<p>A Theater Scene Impact Reaction, not an OBS filter: the target turns into an old game's picture for the reaction's Duration. palette: 1 = 256 colours, 2 = NES, 3 = Game Boy, 0 = its own colours. For an always-on look, add the "Theater 8-Bit" filter.</p>]]
end
