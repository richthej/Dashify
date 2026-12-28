// Dual-filter downsample: tA at half its size.
float4 main(VSOut i) : SV_Target {
    float2 sz; tA.GetDimensions(sz.x, sz.y);
    float2 h = 1 / sz;
    float4 c = tA.SampleLevel(sLin, i.uv, 0) * 4;
    c += tA.SampleLevel(sLin, i.uv + h * float2(-1, -1), 0) + tA.SampleLevel(sLin, i.uv + h * float2(1, -1), 0);
    c += tA.SampleLevel(sLin, i.uv + h * float2(-1, 1), 0) + tA.SampleLevel(sLin, i.uv + h * float2(1, 1), 0);
    return c / 8;
}
