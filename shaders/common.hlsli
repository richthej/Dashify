// Shared by every shader. Scene shaders work in linear light; glass and UI work in display space.
cbuffer Frame : register(b0) {
    float2 uRes; float uTime; float uDt;
    float4 uPal[5];
    float uBass, uMid, uTreble, uLevel;
    float uBeat, uEnergy, uTravel, uArt;
    float2 uPointer; float uPointerForce; float uScale;
    float4 uDrops[8];
    float uFrost, uDim, uBloom, uSeed;
};
Texture2D<float> tAudio : register(t0); // row 0 spectrum, row 1 waveform, row 2 liquid surface
Texture2D tArt : register(t1);
Texture2D tA : register(t2);
Texture2D tB : register(t3);
Texture2D tC : register(t4);
SamplerState sLin : register(s0);
SamplerState sMir : register(s1);
SamplerState sWrap : register(s2);

static const float PI = 3.14159265;

struct VSOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };

float hash11(float p) { p = frac(p * .1031); p *= p + 33.33; p *= p + p; return frac(p); }
float hash21(float2 p) { float3 q = frac(p.xyx * .1031); q += dot(q, q.yzx + 33.33); return frac((q.x + q.y) * q.z); }
float2 hash22(float2 p) { float3 q = frac(p.xyx * float3(.1031, .1030, .0973)); q += dot(q, q.yzx + 33.33); return frac((q.xx + q.yz) * q.zy); }
float2x2 rot(float a) { float s = sin(a), c = cos(a); return float2x2(c, -s, s, c); }

float vnoise(float2 p) {
    float2 i = floor(p), f = frac(p);
    f = f * f * f * (f * (f * 6 - 15) + 10);
    return lerp(lerp(hash21(i), hash21(i + float2(1, 0)), f.x),
                lerp(hash21(i + float2(0, 1)), hash21(i + 1), f.x), f.y);
}

float spec(float x) { return tAudio.SampleLevel(sLin, float2(saturate(x), .5 / 3.), 0); }
float wave(float x) { return tAudio.SampleLevel(sLin, float2(saturate(x), 1.5 / 3.), 0); }
float liquid(float x) { return tAudio.SampleLevel(sLin, float2(saturate(x), 2.5 / 3.), 0); }

// Smooth walk through the five album colours.
float3 pal(float t) {
    t = frac(t) * 5;
    uint i = (uint)t;
    float f = t - i; f = f * f * (3 - 2 * f);
    return lerp(uPal[i % 5u].rgb, uPal[(i + 1u) % 5u].rgb, f);
}

// Bicubic B-spline lookup of a low mip: turns the cover into a perfectly smooth colour field.
float3 artSoft(float2 uv, float lod) {
    float size = 512. / exp2(lod);
    float2 st = uv * size - .5, i = floor(st), f = st - i;
    float2 w0 = (1 - f) * (1 - f) * (1 - f) / 6, w1 = (4 - 6 * f * f + 3 * f * f * f) / 6;
    float2 w3 = f * f * f / 6, w2 = 1 - w0 - w1 - w3;
    float2 g0 = w0 + w1, g1 = w2 + w3;
    float2 a = (i - .5 + w1 / g0) / size, b = (i + 1.5 + w3 / g1) / size;
    return tArt.SampleLevel(sMir, float2(a.x, a.y), lod).rgb * g0.x * g0.y
         + tArt.SampleLevel(sMir, float2(b.x, a.y), lod).rgb * g1.x * g0.y
         + tArt.SampleLevel(sMir, float2(a.x, b.y), lod).rgb * g0.x * g1.y
         + tArt.SampleLevel(sMir, float2(b.x, b.y), lod).rgb * g1.x * g1.y;
}

// The light behind the glass: the cover's own colours, slowly folding over themselves.
float3 backdrop(float2 uv) {
    float t = uTravel * .35 + uTime * .05;
    float2 q = uv;
    q += .11 * float2(sin(q.y * 3.1 + t * 1.3) + .5 * sin(q.y * 5.7 - t + 1.3), cos(q.x * 2.7 - t * 1.1) + .5 * cos(q.x * 6.1 + t * .8));
    q += .06 * float2(sin(q.y * 7.3 - t * 1.7), cos(q.x * 6.7 + t * 1.5));
    float n = .5 + .5 * sin(q.x * 2.3 + 1.7 * sin(q.y * 1.9 + t) + t * .6);
    float3 p = pal(n * .55 + q.y * .22 + uSeed);
    float3 a = artSoft(q, 6);
    return lerp(p, a * 1.15 + p * .12, .6 * uArt);
}

float3 filmic(float3 x) { x *= .85; return saturate(x * (2.51 * x + .03) / (x * (2.43 * x + .59) + .14)); }
float3 toDisplay(float3 c) { return pow(max(c, 0), 1 / 2.2); }
float luma(float3 c) { return dot(c, float3(.2126, .7152, .0722)); }

// A photo studio: soft boxes and strip lights tinted by the album, for glossy surfaces to reflect.
float3 studio(float3 d) {
    float3 c = backdrop(d.xy * .38 + .5) * (.35 + .35 * d.y * d.y);
    float top = smoothstep(.45, .8, d.y) * smoothstep(.75, .35, abs(d.x + .1));
    float left = smoothstep(.12, .02, abs(d.x + .74)) * smoothstep(.8, .2, abs(d.y - .1));
    float right = smoothstep(.07, .01, abs(d.x - .82)) * smoothstep(.7, .1, abs(d.y + .15));
    float floorG = smoothstep(-.35, -1, d.y);
    c += top * lerp(1, uPal[0].rgb * 1.6, .25) * 2.6;
    c += left * lerp(1, uPal[1].rgb * 2, .45) * 2.2;
    c += right * lerp(1, uPal[2].rgb * 2, .55) * 2.8;
    c += floorG * uPal[3].rgb * .7;
    return c;
}

float3 underlay(VSOut i) {
    float3 sharp = tA.SampleLevel(sLin, i.uv, 0).rgb;
    float3 soft = tB.SampleLevel(sLin, i.uv, 0).rgb;
    float3 c = lerp(sharp, soft, uFrost) + soft * uBloom * (1 - uFrost);
    float2 v = i.uv - .5;
    c *= 1 - dot(v, v) * .55;
    c = filmic(c * uDim);
    c = toDisplay(c);
    // Behind content, compress towards deep tones so text always reads.
    float l = luma(c);
    c = lerp(c, c * .78 / (1 + .95 * l * l) + .010, uFrost);
    float n = hash21(i.pos.xy + frac(uTime) * 61.7) - .5;
    return c + n / 170;
}
