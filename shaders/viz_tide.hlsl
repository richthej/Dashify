// TIDE: the window is a tank. Sound moves a simulated liquid surface; light falls through it.
float surfaceY(float x, float k) {
    float amp = 1 - .28 * k;
    float swell = .013 * sin(x * 5.2 + uTime * .7 + k * 2.1) + .007 * sin(x * 11.3 - uTime * .95 + k);
    return .47 + .06 * k * .6 - .045 * k - (liquid(frac(x * .5 + .04 * k) * 1.) * amp + swell);
}
float3 bubble(float2 p, float2 c, float r, float3 under, inout float cover) {
    float2 q = (p - c) / r; float l = length(q);
    if (l > 1) return under;
    float2 uvo = c + q * r * (1 - 1.9 * pow(l, 3.));
    float3 b = backdrop(uvo * float2(uRes.y / uRes.x, 1)) * .9;
    float rim = pow(l, 7.);
    b += rim * .5 * (.35 + .65 * saturate(dot(q, normalize(float2(-.5, -.85)))));
    b += smoothstep(.24, .0, length(q - float2(-.38, -.46))) * 1.4;
    cover = smoothstep(1, 1 - 2.5 / (r * uRes.y), l);
    return lerp(under, b, cover);
}
float4 main(VSOut i) : SV_Target {
    float2 uv = i.uv; float asp = uRes.x / uRes.y;
    float2 sp = float2(uv.x * asp, uv.y);
    float px = 1 / uRes.y;
    float3 col = backdrop(uv * float2(1, .7) + float2(0, .1)) * lerp(.10, .42, smoothstep(-.1, .6, uv.y));
    col += backdrop(float2(uv.x, .4)) * exp(-abs(uv.y - .47) * 7) * .35 * (.4 + uEnergy);

    for (int k = 2; k >= 0; k--) {
        float e = .004;
        float h = surfaceY(uv.x, k);
        float slope = (surfaceY(uv.x + e, k) - surfaceY(uv.x - e, k)) / (2 * e * asp);
        float inv = 1 / sqrt(1 + slope * slope);
        float dist = (uv.y - h) * inv;
        float inside = smoothstep(-px, px, dist);
        // Light bleeding up out of the surface
        col += pal(uv.x * .5 + k * .2 + uSeed) * exp(-max(-dist, 0) * 26) * .22 * (.35 + uLevel) * (1 - inside);
        if (inside <= 0) continue;
        float2 n = float2(-slope, 1) * inv; // points down into the water
        float s = saturate(1 - dist / (.055 + .02 * uBass));
        float2 ruv = uv + float2(n.x / asp, n.y) * pow(s, 2.2) * .22;
        ruv += .012 * float2(sin(uv.y * 38 + uTime * 1.7 + k), cos(uv.x * 31 - uTime * 1.3));
        float deep = saturate(dist / .6);
        float3 w = backdrop(ruv) * lerp(1.25, .22, pow(deep, .6));
        // Shafts of light, swayed by the surface above them
        float sx = uv.x * asp - (uv.y - h) * .38 + slope * .10;
        float shaft = vnoise(float2(sx * 7 + uTime * .12, uTime * .22 + k)) * vnoise(float2(sx * 17 - uTime * .2, 3 + uTime * .3));
        w += pow(shaft, 1.6) * exp(-dist * 3.2) * (1.1 + 2.6 * uTreble) * lerp(1, pal(sx * .2 + uSeed), .65);
        // Caustic web near the top
        float2 cq = float2(uv.x * asp, uv.y - h) * 9;
        cq += float2(sin(cq.y * 1.3 + uTime), cos(cq.x * 1.1 - uTime * .8)) * .7;
        float web = 1 - abs(sin(cq.x + sin(cq.y + uTime * .6)) * cos(cq.y * 1.2 - sin(cq.x * .9 - uTime * .5)));
        w += pow(web, 9) * exp(-dist * 6) * .35 * (.4 + uMid * 1.6);
        // The meniscus: a thick bright lip
        w += pow(s, 6) * .55 * lerp(1, pal(uv.x + uSeed), .5);
        w += smoothstep(3.2 * px, 0, abs(dist - 2 * px)) * (1.1 + slope * -.8) * 1.3;
        w += smoothstep(.0035, 0, abs(dist - .021 - .006 * uBass)) * .28;
        float op = k == 0 ? .94 : .62;
        col = lerp(col, w, inside * op);
    }
    float cover = 0;
    for (int b = 0; b < 13; b++) {
        float id = b + 1, r = .008 + .032 * pow(hash11(id * 7.1), 2.5);
        float life = frac(hash11(id * 3.7) + uTravel * (.05 + .05 * hash11(id)) + uTime * .008);
        float bx = hash11(id * 1.9 + floor(hash11(id * 3.7) + uTravel * (.05 + .05 * hash11(id)) + uTime * .008)) ;
        float by = 1.08 - life * .66;
        float2 c = float2((bx + .012 * sin(life * 30 + id)) * asp, by);
        float topY = surfaceY(saturate(c.x / asp), 0) + r * 1.1;
        if (c.y < topY) continue;
        col = bubble(sp, c, r, col, cover);
    }
    return float4(max(col, 0), 1);
}
