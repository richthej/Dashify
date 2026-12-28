// POOL: the cover lies at the bottom of still water. Beats fall in as drops. So does your cursor.
float H(float2 uv) { return tA.SampleLevel(sMir, uv, 0).r; }
// Caustic net: the bright creases where three drifting, mutually warped sine sheets fold.
float web(float2 p, float t) {
    float fold = 1e3, soft = 0;
    [unroll] for (int k = 0; k < 3; k++) {
        float2 q = mul(rot(k * 2.09 + .4), p) * (1 + .17 * k);
        q += .85 * float2(sin(q.y * .9 + t * (1.0 + .2 * k)), sin(q.x * 1.1 - t * (.8 + .15 * k)));
        q += .40 * float2(sin(q.y * 2.1 - t * .7), sin(q.x * 1.9 + t * .9));
        float s = abs(sin(q.x) + sin(q.y * .8)) * .5;
        fold = min(fold, s); soft += 1 - s;
    }
    return pow(1 - fold, 14) * .85 + pow(soft / 3, 6) * .35;
}
float4 main(VSOut i) : SV_Target {
    float asp = uRes.x / uRes.y; float2 sz; tA.GetDimensions(sz.x, sz.y);
    float2 h = 1.5 / sz;
    float c0 = H(i.uv), l = H(i.uv - float2(h.x, 0)), r = H(i.uv + float2(h.x, 0)), u = H(i.uv - float2(0, h.y)), d = H(i.uv + float2(0, h.y));
    float2 g = float2(r - l, d - u);
    float lap = l + r + u + d - 4 * c0;
    float2 off = -g * .55 / float2(asp, 1);
    float2 q = (i.uv - .5) * float2(asp, 1);
    float2 fuv = i.uv + off;
    float3 col = 0;
    float2 cover = (fuv - .5) * float2(asp, 1) / max(asp, 1) + .5;
    float3 art; float ds = .16;
    art.r = tArt.SampleLevel(sMir, cover - off * ds, 1.6).r; art.g = tArt.SampleLevel(sMir, cover, 1.6).g; art.b = tArt.SampleLevel(sMir, cover + off * ds, 1.6).b;
    float3 soft = backdrop(fuv);
    col = lerp(soft, lerp(soft, art, .72), uArt);
    float2 cp = (fuv - .5) * float2(asp, 1) * 5.2 + 40;
    float ca = saturate(web(cp, uTime * .55));
    col *= .42 + .55 * ca * (.6 + .8 * uMid);
    col += ca * ca * .20 * lerp(1, pal(i.uv.x * .5 + uSeed), .6);
    // Focused light where the surface curves like a lens
    col *= 1 + clamp(-lap * 9, -.65, 3.2);
    col += max(-lap, 0) * 2.4 * lerp(1, pal(c0 * 2 + uSeed), .5);
    float3 N = normalize(float3(-g * 5.5, 1));
    float3 L = normalize(float3(-.42, -.62, .66));
    col += pow(saturate(dot(N, normalize(L + float3(0, 0, 1)))), 120) * smoothstep(.0, .05, length(g)) * 1.9;
    float fr = pow(1 - N.z, 1.5);
    col += backdrop(.5 + N.xy * .9) * fr * 1.3;
    return float4(max(col, 0), 1);
}
