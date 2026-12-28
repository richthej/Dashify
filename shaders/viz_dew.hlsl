// DEW: beads of water on a pane. Each large bead is a band of the spectrum; every one holds a
// tiny upside-down picture of the cover.
#define BEADS 18
float cap(float2 d, float r) { float q = 1 - dot(d, d) / (r * r); return q > 0 ? r * (sqrt(q * .92 + .08) - .283) : 0; }
static float3 gBead[BEADS];
void setup(float asp) {
    for (int k = 0; k < BEADS; k++) {
        float f = (k + .5) / BEADS, h1 = hash11(k * 5.3 + 1), h2 = hash11(k * 9.1 + 4);
        float a = k * 2.39996 + uTime * .035 * (h1 > .5 ? 1 : -1), rad = .10 + .44 * sqrt(f);
        float2 c = float2(cos(a) * rad * asp * .92, sin(a) * rad);
        c += .025 * float2(sin(uTime * .5 + k * 1.7), cos(uTime * .43 + k * 2.3));
        float e = spec(f * .85);
        gBead[k] = float3(c, lerp(.055, .032, f) * (.75 + .7 * h2) + .085 * e);
    }
}
float height(float2 p) {
    // Smooth union of the big beads (polynomial metaballs), then fine mist.
    float acc = 0;
    [loop] for (int k = 0; k < BEADS; k++) {
        float2 d = p - gBead[k].xy; float r = gBead[k].z * 1.55;
        float q = saturate(1 - dot(d, d) / (r * r)); acc += q * q * q * 1.25;
    }
    float v = max(acc - .22, 0);
    float big = .085 * sqrt(v / (v + .28));
    float mist = 0;
    [unroll] for (int s = 0; s < 2; s++) {
        float g = s == 0 ? 17 : 41; float2 id = floor(p * g), f = frac(p * g) - .5;
        float2 h = hash22(id + s * 37.);
        float r = (s == 0 ? .34 : .30) * pow(hash21(id * 1.7 + s), 1.5);
        r *= 1 + .35 * uTreble * hash21(id + 9);
        mist = max(mist, cap(f - (h - .5) * (1 - 2 * r), r) / g);
    }
    return max(big, mist * .85 * saturate(1 - big * 60));
}
float4 main(VSOut i) : SV_Target {
    float asp = uRes.x / uRes.y;
    float2 p = (i.uv - .5) * float2(asp, 1);
    setup(asp);
    float2 e = float2(1.2 / uRes.y, 0);
    float h = height(p);
    float2 g = float2(height(p + e.xy) - height(p - e.xy), height(p + e.yx) - height(p - e.yx)) / (2 * e.x);
    float3 pane = backdrop(i.uv) * .42;
    pane += pal(i.uv.x * .4 + uSeed) * exp(-abs(p.y - .1) * 3) * .12 * uEnergy;
    float sh = height(p - float2(.006, .012));
    pane *= 1 - .5 * smoothstep(0, .02, sh);
    float3 col = pane;
    if (h > .0006) {
        float3 n = normalize(float3(-g, 1));
        float2 o = -n.xy;
        float2 uvR = .5 + (p / float2(asp, 1)) * .25 + o * .62;
        float3 img;
        img.r = tArt.SampleLevel(sMir, uvR + o * .012, 2.2).r;
        img.g = tArt.SampleLevel(sMir, uvR, 2.2).g;
        img.b = tArt.SampleLevel(sMir, uvR - o * .012, 2.2).b;
        float3 grad = backdrop(.5 + o * .8);
        float3 w = lerp(grad, img, .62 * uArt) * 1.35;
        float tilt = 1 - n.z;
        w *= lerp(1.12, .30, smoothstep(.30, .72, tilt));
        float3 L = normalize(float3(-.45, .75, .62)), H = normalize(L + float3(0, 0, 1));
        float3 nn = float3(n.x, -n.y, n.z);
        w += pow(saturate(dot(nn, H)), 190) * 5;
        w += pow(saturate(dot(nn, normalize(float3(.5, -.72, .55)))), 26) * .55 * lerp(1, pal(p.x + uSeed), .4);
        w += pow(tilt, 3) * .35;
        col = lerp(pane, w, smoothstep(.0006, .0028, h));
    }
    return float4(max(col, 0), 1);
}
