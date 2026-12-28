// Two-buffer wave equation. r = height now, g = height a step ago.
float4 main(VSOut i) : SV_Target {
    float2 sz; tA.GetDimensions(sz.x, sz.y); float2 h = 1 / sz;
    float2 c = tA.SampleLevel(sLin, i.uv, 0).rg;
    float n = tA.SampleLevel(sLin, i.uv + float2(h.x, 0), 0).r + tA.SampleLevel(sLin, i.uv - float2(h.x, 0), 0).r
            + tA.SampleLevel(sLin, i.uv + float2(0, h.y), 0).r + tA.SampleLevel(sLin, i.uv - float2(0, h.y), 0).r;
    float v = c.r - c.g;
    float next = c.r + v * .9945 + (n - 4 * c.r) * .235;
    float asp = sz.x / sz.y;
    [unroll] for (int k = 0; k < 8; k++) {
        float2 d = (i.uv - uDrops[k].xy) * float2(asp, 1);
        float q = dot(d, d) / max(uDrops[k].w * uDrops[k].w, 1e-6);
        next -= uDrops[k].z * (1 - q) * exp(-q * 1.4);
    }
    float2 m = (i.uv - uPointer) * float2(asp, 1);
    next -= uPointerForce * exp(-dot(m, m) * 1800);
    return float4(next * .9992, c.r, 0, 0);
}
