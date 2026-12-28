// FERRO: a bead of magnetic liquid glass. Every spike is a slice of the spectrum.
static float2x2 gYaw, gPitch;
float3 toLocal(float3 p) { p.yz = mul(gPitch, p.yz); p.xz = mul(gYaw, p.xz); return p; }
float spike(float3 n) {
    float2 uv = float2(atan2(n.z, n.x) / (2 * PI), acos(clamp(n.y, -1, 1)) / PI);
    return tA.SampleLevel(sWrap, uv, 0).r;
}
// Smooth (B-spline) lookup for normals, so no texel edges show in reflections.
float spikeSoft(float3 n) {
    float2 sz; tA.GetDimensions(sz.x, sz.y);
    float2 uv = float2(atan2(n.z, n.x) / (2 * PI), acos(clamp(n.y, -1, 1)) / PI) * sz - .5;
    float2 i = floor(uv), f = uv - i, f2 = f * f, f3 = f2 * f;
    float2 w0 = (1 - f) * (1 - f) * (1 - f) / 6, w1 = (4 - 6 * f2 + 3 * f3) / 6, w3 = f3 / 6, w2 = 1 - w0 - w1 - w3;
    float2 g0 = w0 + w1, g1 = w2 + w3, a = (i - .5 + w1 / g0) / sz, b = (i + 1.5 + w3 / g1) / sz;
    return g0.y * (g0.x * tA.SampleLevel(sWrap, a, 0).r + g1.x * tA.SampleLevel(sWrap, float2(b.x, a.y), 0).r)
         + g1.y * (g0.x * tA.SampleLevel(sWrap, float2(a.x, b.y), 0).r + g1.x * tA.SampleLevel(sWrap, b, 0).r);
}
float map(float3 p, bool soft = false) {
    float l = length(p);
    float3 n = toLocal(p / max(l, 1e-4));
    float R = .80 + .07 * uBass;
    float sway = .025 * sin(p.x * 3 + uTime * 1.1) * sin(p.y * 2.6 - uTime * .9) * sin(p.z * 3.2 + uTime);
    return l - R - (soft ? spikeSoft(n) : spike(n)) - sway;
}
float4 main(VSOut i) : SV_Target {
    gYaw = rot(uTravel * .22 + uTime * .06); gPitch = rot(.35 + .2 * sin(uTime * .11));
    float2 q = (i.pos.xy - .5 * uRes) / uRes.y * 2; q.y = -q.y;
    float3 bg = backdrop(i.uv) * .16;
    bg += pal(uSeed + .15) * exp(-dot(q, q) * 1.1) * (.10 + .30 * uBass);
    float3 ro = float3(0, 0, 4.2), rd = normalize(float3(q, -2.75));
    // Reflection on the dark pool beneath
    float b = dot(ro, rd), disc = b * b - (dot(ro, ro) - 1.75 * 1.75);
    float glow = 1e3; bool hit = false; float t = 0;
    if (disc > 0) {
        t = -b - sqrt(disc); float tEnd = -b + sqrt(disc);
        [loop] for (int s = 0; s < 72; s++) {
            float d = map(ro + rd * t);
            glow = min(glow, d);
            if (d < .0012 * t) { hit = true; break; }
            t += d * .5;
            if (t > tEnd) break;
        }
    }
    float3 col = bg;
    if (hit) {
        float3 p = ro + rd * t; float2 e = float2(.006, 0);
        float3 n = normalize(float3(map(p + e.xyy, true) - map(p - e.xyy, true), map(p + e.yxy, true) - map(p - e.yxy, true), map(p + e.yyx, true) - map(p - e.yyx, true)));
        float ndv = saturate(dot(n, -rd));
        float fr = .05 + .95 * pow(1 - ndv, 4.2);
        float3 refl = studio(reflect(rd, n));
        float3 T = refract(rd, n, 1 / 1.35);
        float3 through;
        through.r = backdrop(i.uv + T.xy * .50).r; through.g = backdrop(i.uv + T.xy * .56).g; through.b = backdrop(i.uv + T.xy * .62).b;
        float occ = saturate(.52 + (length(p) - .8) * 2.2);
        float film = ndv * 1.35 + length(p) * .8;
        float3 iri = .5 + .5 * cos(6.2832 * (film + float3(0, .33, .67)));
        col = through * .30 * (1 - fr) * occ * occ;
        col += refl * refl / (refl + .55) * lerp(.26, 1.25, fr) * lerp(.3, 1, occ);
        col += iri * lerp(1, pal(film), .5) * pow(1 - ndv, 2.) * .38;
        float tip = saturate((length(p) - 1.0) * 2.4);
        col += pal(tip * .4 + uSeed) * tip * tip * .55;
    } else {
        col += pal(uSeed + .3) * exp(-glow * 15) * .22 * (.5 + uLevel);
    }
    return float4(max(col, 0), 1);
}
