// Height of every ferrofluid spike, baked to a lat-long map so the ray march stays cheap.
float4 main(VSOut i) : SV_Target {
    float th = i.uv.y * PI, ph = i.uv.x * 2 * PI;
    float3 d = float3(sin(th) * cos(ph), cos(th), sin(th) * sin(ph));
    float h = 0; const int N = 110;
    [loop] for (int k = 0; k < N; k++) {
        float y = 1 - 2 * (k + .5) / N, r = sqrt(1 - y * y), a = k * 2.39996323;
        float3 c = float3(cos(a) * r, y, sin(a) * r);
        float band = frac(k * .75487767);
        float e = pow(spec(band * .82 + .01), 1.25);
        float q = 1 - dot(d, c); // ~ angle^2 / 2
        float w = lerp(26, 60, e);
        h += e * (.40 * exp(-q * w * 2.2) + .16 * exp(-q * w * .7));
    }
    return h;
}
