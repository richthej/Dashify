// HALO: a ring of solid glass. The spectrum thickens it, and it splits the light it bends.
static float2x2 gA, gB;
float3 L2(float3 p) { p.yz = mul(gA, p.yz); p.xz = mul(gB, p.xz); return p; }
float3 L2inv(float3 p) { p.xz = mul(p.xz, gB); p.yz = mul(p.yz, gA); return p; }
float map(float3 p) {
    float a = abs(atan2(p.x, -p.y)) / PI; // bass at the bottom, treble at the top
    float x = a * .82 + .01;
    float e = (spec(x - .024) + spec(x - .008) + spec(x + .008) + spec(x + .024)) * .25;
    float R = .98 + .05 * uBass;
    float rr = .115 + .20 * e + .010 * sin(a * 19 - uTime * 3) * e;
    float2 q = float2(length(p.xy) - R, p.z);
    float tw = atan2(p.y, p.x) * 1.5 + uTime * .25;
    q = mul(rot(tw), q); q.x *= .80;
    return (length(q) - rr) * .8;
}
float3 nrm(float3 p) {
    float2 e = float2(.006, 0);
    return normalize(float3(map(p + e.xyy) - map(p - e.xyy), map(p + e.yxy) - map(p - e.yxy), map(p + e.yyx) - map(p - e.yyx)));
}
// What stands behind the ring: album light crossed by fine bright bars, so bending shows.
float3 scene(float3 d) {
    float2 q = d.xy / max(abs(d.z), .25);
    float3 c = backdrop(q * .28 + .5) * .75;
    float bars = pow(.5 + .5 * sin(q.x * 9 + q.y * 3.5 + uTime * .3), 10);
    c += bars * lerp(1, pal(q.x * .3 + uSeed), .35) * 1.05;
    return c + studio(d) * .25;
}
float4 main(VSOut i) : SV_Target {
    gA = rot(.42 * sin(uTime * .23) + .15); gB = rot(.55 * sin(uTime * .17 + 1));
    float2 q = (i.pos.xy - .5 * uRes) / uRes.y * 2; q.y = -q.y;
    float3 bg = backdrop(i.uv) * .15 + pal(uSeed + .2) * exp(-pow(abs(length(q) - .74), 2) * 14) * (.05 + .28 * uBass);
    float wv = wave(i.uv.x) * smoothstep(.62, .3, abs(q.x));
    bg += pal(i.uv.x + uSeed) * smoothstep(.014, 0, abs(q.y - wv * .42)) * smoothstep(.62, .45, abs(q.x)) * 1.1;
    bg += pal(i.uv.x + uSeed) * exp(-abs(q.y - wv * .42) * 24) * smoothstep(.66, .3, abs(q.x)) * .28;
    float3 ro = L2(float3(0, 0, 4.6)), rd = L2(normalize(float3(q, -3.35)));
    float b = dot(ro, rd), disc = b * b - (dot(ro, ro) - 1.46 * 1.46);
    float3 col = bg;
    if (disc > 0) {
        float t = -b - sqrt(disc), tEnd = -b + sqrt(disc), near = 1e3; bool hit = false;
        [loop] for (int s = 0; s < 72; s++) {
            float d = map(ro + rd * t); near = min(near, d);
            if (d < .001) { hit = true; break; }
            t += d * .9; if (t > tEnd) break;
        }
        if (hit) {
            float3 p = ro + rd * t, n = nrm(p);
            float ndv = saturate(dot(n, -rd)), fr = .04 + .96 * pow(1 - ndv, 5);
            float3 r1 = refract(rd, n, 1 / 1.48);
            float3 pi = p - n * .012; float ti = .01;
            [loop] for (int s2 = 0; s2 < 36; s2++) { float d = -map(pi + r1 * ti); if (d < .001) break; ti += max(d, .003); }
            float3 pe = pi + r1 * ti, ne = -nrm(pe);
            float3 thr = 0;
            [unroll] for (int ch = 0; ch < 6; ch++) {
                float f = ch / 5.;
                float3 o = refract(r1, ne, lerp(1.42, 1.56, f));
                if (dot(o, o) < .01) o = reflect(r1, ne);
                float3 w = saturate(float3(1.6 - abs(f - .08) * 4, 1.5 - abs(f - .5) * 3.6, 1.6 - abs(f - .92) * 4));
                thr += scene(L2inv(o)) * w;
            }
            thr /= float3(2.1, 2.1, 2.1);
            thr *= exp(-ti * (1.15 - uPal[1].rgb) * .7);
            col = thr * (1 - fr) + studio(L2inv(reflect(rd, n))) * lerp(.35, 1.2, fr);
            col += pow(1 - ndv, 3) * pal(ndv + uSeed) * .25;
            col = lerp(bg, col, smoothstep(0, .16, ndv + .05));
        } else col += pal(uSeed + .35) * exp(-near * 16) * .20 * (.4 + uLevel);
    }
    return float4(max(col, 0), 1);
}
