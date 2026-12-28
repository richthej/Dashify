// Lays the underlay back over the top and bottom of the page, so content dissolves before it reaches the window edge.
float4 main(VSOut i) : SV_Target {
    float y = i.pos.y / uScale, b = uRes.y / uScale - y;
    float a = max(smoothstep(66, 22, y), smoothstep(62, 18, b));
    clip(a - .004);
    return float4(underlay(i) * a, a);
}
