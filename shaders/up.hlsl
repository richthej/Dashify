// Dual-filter upsample: an 8-tap tent that hides the lower resolution completely.
float4 main(VSOut i) : SV_Target {
    float2 sz; tA.GetDimensions(sz.x, sz.y);
    float2 h = .5 / sz;
    float4 c = tA.SampleLevel(sLin, i.uv + h * float2(-2, 0), 0) + tA.SampleLevel(sLin, i.uv + h * float2(2, 0), 0)
             + tA.SampleLevel(sLin, i.uv + h * float2(0, -2), 0) + tA.SampleLevel(sLin, i.uv + h * float2(0, 2), 0);
    c += 2 * (tA.SampleLevel(sLin, i.uv + h * float2(-1, 1), 0) + tA.SampleLevel(sLin, i.uv + h * float2(1, 1), 0)
            + tA.SampleLevel(sLin, i.uv + h * float2(-1, -1), 0) + tA.SampleLevel(sLin, i.uv + h * float2(1, -1), 0));
    return c / 12;
}
