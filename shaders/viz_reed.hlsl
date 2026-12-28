// REED: the cover behind a wall of fluted glass. Each flute is a band, and swells as it sounds.
float3 behind(float2 uv, float asp) {
    float2 p = (uv - .5) * float2(asp, 1);
    float3 c = backdrop(uv) * .30;
    float r = .335 + .03 * uBass;
    float2 a = abs(p) - r + .04; float d = length(max(a, 0)) + min(max(a.x, a.y), 0) - .04;
    float3 art = lerp(pal(uv.y + uSeed), tArt.SampleLevel(sMir, p / (2 * r) + .5, 1).rgb, uArt);
    c = lerp(c, art * 1.08, smoothstep(.004, -.004, d));
    c += pal(uSeed + .1) * exp(-max(d, 0) * 6) * .30 * (.3 + uBass);
    // Columns of light standing behind the glass, one per band
    float x = abs(uv.x - .5) * 2, e = spec(x * .8);
    float top = .98 - e * .72;
    float col = smoothstep(top - .10, top + .22, uv.y);
    c += pal(x * .5 + uSeed + .2) * col * (.25 + 1.1 * e) * smoothstep(-.02, .10, d);
    return c;
}
float4 main(VSOut i) : SV_Target {
    float asp = uRes.x / uRes.y;
    float n = floor(clamp(asp * 24, 20, 72) / 2) * 2;
    float fx = i.uv.x * n, id = floor(fx), u = frac(fx) * 2 - 1;
    float bx = abs((id + .5) / n - .5) * 2;
    float e = spec(bx * .8);
    float sag = .012 * sin(i.uv.y * 5 + uTime * .8 + id * .55) * (1 + 3 * e);
    float curve = u * u * u * .55 + u * .45;
    float power = 1.5 + 5.5 * e;
    float2 uv = i.uv; uv.x = (id + .5) / n + curve * power / n + sag;
    float fringe = .10 * power / n * abs(u) * u;
    float3 c = float3(behind(uv - float2(fringe, 0), asp).r, behind(uv, asp).g, behind(uv + float2(fringe, 0), asp).b);
    float3 N = normalize(float3(u * .95, 0, sqrt(max(1 - u * u * .9, .02))));
    float seam = smoothstep(1, .82, abs(u));
    c *= lerp(.32, 1, seam);
    float3 refl = backdrop(float2(.5 + N.x * .5, i.uv.y * .5));
    c += refl * pow(abs(u), 5) * .30;
    c += pow(saturate(dot(N, normalize(float3(-.55, .15, .8)))), 60) * (.10 + .55 * e) * (.55 + .45 * sin(i.uv.y * 3.1 + 1));
    c += pow(saturate(dot(N, normalize(float3(.72, 0, .6)))), 90) * .07;
    return float4(max(c, 0), 1);
}
