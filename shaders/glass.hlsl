// One pane of liquid glass. A group is up to 16 rounded shapes: kind 0 shapes flow together into a
// single body; kind 1 shapes are raised lenses riding on that body (selection droplets, thumbs).
cbuffer Glass : register(b1) {
    float4 gShape[16];  // centre.xy, half size.xy (px)
    float4 gParam[16];  // radius, kind, strength, unused
    float4 gTint;
    float gCount, gSmooth, gBevel, gDepth;
    float gFrost, gDisperse, gAlpha, gWobble;
    float2 gLight; float gShadow, gGloss;
};
// tA sharp backdrop, tB lightly blurred, tC heavily blurred

float sdPane(float2 p, float2 hs, float r) {
    r = min(r, min(hs.x, hs.y));
    // Panels get continuous-curvature corners; capsules stay perfectly round.
    float n = lerp(2.7, 2., smoothstep(.55, .95, r / max(min(hs.x, hs.y), 1e-3)));
    float2 q = abs(p) - hs + r, m = max(q, 0);
    float c = pow(pow(m.x, n) + pow(m.y, n) + 1e-6, 1 / n);
    return c + min(max(q.x, q.y), 0) - r;
}
float smin(float a, float b, float k) {
    float h = max(k - abs(a - b), 0) / max(k, 1e-3);
    return min(a, b) - h * h * k * .25;
}
float body(float2 p) {
    float d = 1e5;
    [loop] for (int i = 0; i < (int)gCount; i++)
        if (gParam[i].y < .5) d = smin(d, sdPane(p - gShape[i].xy, gShape[i].zw, gParam[i].x), gSmooth);
    return d + gWobble * (sin(p.x * .021 / uScale + uTime * 3.1) + sin(p.x * .037 / uScale - uTime * 4.3 + p.y * .02)) * .5;
}
float3 back(float2 p, float f) {
    float2 uv = p / uRes;
    float3 a = tA.SampleLevel(sLin, uv, 0).rgb, b = tB.SampleLevel(sLin, uv, 0).rgb, c = tC.SampleLevel(sLin, uv, 0).rgb;
    return f < .5 ? lerp(a, b, f * 2) : lerp(b, c, f * 2 - 1);
}
// Where a ray straight down through a surface tilted by |t| (0..1) lands, per unit of thickness.
float2 bend(float2 dir, float t) {
    t = min(t, .985);
    float3 N = float3(dir * t, sqrt(1 - t * t));
    float3 T = refract(float3(0, 0, -1), N, 1 / 1.5);
    return T.xy / max(-T.z, .2);
}

float4 main(VSOut i) : SV_Target {
    float2 p = i.pos.xy;
    float d = body(p);
    float drop = gShadow * exp(-pow(max(body(p - float2(0, 9 * uScale)) + 4 * uScale, 0) / (30 * uScale), 2) * 1.6) * .8
               + gShadow * .24 * exp(-pow(max(d, 0) / (5 * uScale), 2));
    if (d > 1) return float4(0, 0, 0, saturate(drop) * gAlpha);

    float2 g = float2(body(p + float2(1, 0)) - body(p - float2(1, 0)), body(p + float2(0, 1)) - body(p - float2(0, 1)));
    g /= max(length(g), 1e-3);
    float s = saturate(1 + d / gBevel);
    float tilt = pow(s, 2.4);
    float2 off = bend(g, tilt) * gDepth;

    float lensIn = 0, lensRim = 0, lensLit = 0;
    [loop] for (int k = 0; k < (int)gCount; k++) {
        if (gParam[k].y < .5) continue;
        float2 c = gShape[k].xy, hs = gShape[k].zw;
        float r = gParam[k].x, a = gParam[k].z;
        float l = sdPane(p - c, hs, r);
        if (l > 1) continue;
        float2 lg = float2(sdPane(p + float2(1, 0) - c, hs, r) - sdPane(p - float2(1, 0) - c, hs, r),
                           sdPane(p + float2(0, 1) - c, hs, r) - sdPane(p - float2(0, 1) - c, hs, r));
        lg /= max(length(lg), 1e-3);
        float lb = min(gBevel * .8, min(hs.x, hs.y) * .8);
        float ls = saturate(1 + l / lb);
        off += bend(lg, pow(ls, 2.)) * gDepth * .7 * a;
        float m = saturate(.5 - l) * a, la = dot(lg, gLight);
        lensIn = max(lensIn, m);
        lensRim = max(lensRim, m * smoothstep(1.7 * uScale, .3 * uScale, abs(l + uScale)) * (.18 + .8 * pow(saturate(la), 2.5) + .45 * pow(saturate(-la), 4)));
        lensLit = max(lensLit, m * pow(ls, 3) * (.5 + .5 * la));
    }

    float f = saturate(gFrost * (1 - .5 * s) * (1 - .55 * lensIn));
    float split = gDisperse * saturate(length(off) / (gDepth + 1e-3));
    float3 c;
    c.r = back(p + off * (1 - split), f).r;
    c.g = back(p + off, f).g;
    c.b = back(p + off * (1 + split), f).b;

    float3 wide = tC.SampleLevel(sLin, (p + off * .5) / uRes, 0).rgb;
    float l0 = luma(wide);
    c = max(lerp(luma(c).xxx, c, 1.3), 0);
    // Bright backdrops darken the pane, dark ones lift it, so white type keeps its contrast.
    c *= lerp(1.06, .6, smoothstep(.12, .75, l0));
    c = lerp(c, gTint.rgb + wide * .25, gTint.a);
    c += .022;
    c += lensIn * (.055 + wide * .16) + lensLit * .10;

    // The rim mirrors the light just outside the pane.
    float ang = dot(g, gLight);
    float3 around = tC.SampleLevel(sLin, (p + g * 70 * uScale) / uRes, 0).rgb;
    c += around * pow(s, 3.5) * .42 * gGloss;
    float edge = smoothstep(1.8 * uScale, .25 * uScale, abs(d + 1.05 * uScale));
    float hi = .13 + .75 * pow(saturate(ang), 2.2) + .42 * pow(saturate(-ang), 3.5);
    c += edge * hi * gGloss * lerp(1, around * 1.4 + .3, .5);
    c += pow(s, 5) * saturate(ang) * .10 * gGloss;
    c += lensRim * .8;

    float a = saturate(.5 - d);
    float sh = saturate(drop) * (1 - a);
    return float4(saturate(c) * a, a + sh) * gAlpha;
}
